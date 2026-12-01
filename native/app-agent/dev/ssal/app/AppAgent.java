package dev.ssal.app;

import android.app.ActivityOptions;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.media.Image;
import android.media.ImageReader;
import android.net.LocalSocket;
import android.net.LocalSocketAddress;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.IBinder;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Display;
import android.view.InputDevice;
import android.view.InputEvent;
import android.view.KeyEvent;
import android.view.MotionEvent;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.BufferedInputStream;
import java.io.BufferedOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.EOFException;
import java.io.IOException;
import java.lang.reflect.Method;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Runs in the Guest OS as system UID (1000), manages VirtualDisplays for
 * individual Guest apps, streams RGBA frames, and injects secondary-display input.
 */
public final class AppAgent {
    private static final String SOCKET_PATH = "/run/ssal/app-launcher.sock";
    private static final int MAX_SERVICE_WAIT_ATTEMPTS = 240;
    private static final long SERVICE_WAIT_MS = 500L;
    private static final long RECONNECT_DELAY_MS = 1000L;

    private static final byte TYPE_JSON = 1;
    private static final byte TYPE_FRAME = 2;
    private static final int MAX_PAYLOAD_BYTES = 16 * 1024 * 1024;
    private static final int MAX_WINDOWS = 4;
    private static final int MIN_DIM = 240;
    private static final int MAX_DIM = 1440;
    private static final int MIN_DPI = 120;
    private static final int MAX_DPI = 640;
    private static final int INJECT_INPUT_EVENT_MODE_ASYNC = 0;

    private static final int VIRTUAL_DISPLAY_FLAG_SUPPORTS_TOUCH = 1 << 6;
    private static final int VIRTUAL_DISPLAY_FLAG_DESTROY_CONTENT_ON_REMOVAL = 1 << 8;
    private static final int VIRTUAL_DISPLAY_FLAG_TRUSTED = 1 << 10;

    private final Context context;
    private final DisplayManager displayManager;
    private final Object inputManager;
    private final Method injectInputEventMethod;
    private final Method setDisplayIdMethod;
    private final Object activityTaskManager;
    private final Method removeTaskMethod;
    private final HandlerThread imageThread;
    private final Handler imageHandler;

    private final ConcurrentHashMap<String, AppWindow> windows = new ConcurrentHashMap<>();
    private final Object frameWakeLock = new Object();
    private final Object writeLock = new Object();
    private volatile DataOutputStream activeOut;
    private volatile boolean connectionAlive = false;

    private static final class FrameData {
        final String windowId;
        final int width;
        final int height;
        final long seq;
        final byte[] rgba;

        FrameData(String windowId, int width, int height, long seq, byte[] rgba) {
            this.windowId = windowId;
            this.width = width;
            this.height = height;
            this.seq = seq;
            this.rgba = rgba;
        }
    }

    private static final class AppInfo {
        final String packageName;
        final String className;
        final String label;
        final int userId;

        AppInfo(String packageName, String className, String label, int userId) {
            this.packageName = packageName;
            this.className = className;
            this.label = label;
            this.userId = userId;
        }
    }

    private final class AppWindow {
        final String windowId;
        final String packageName;
        final String className;
        final int userId;
        volatile int width;
        volatile int height;
        volatile int densityDpi;
        volatile int displayId;
        volatile int taskId = -1;
        VirtualDisplay virtualDisplay;
        ImageReader imageReader;
        long frameSeq = 0L;
        final AtomicReference<FrameData> pendingFrame = new AtomicReference<>();
        final AtomicBoolean closed = new AtomicBoolean(false);

        // Touch tracking for clean cancellation
        boolean touchActive = false;
        long touchTimeOffsetMs = 0L;
        boolean hasTouchTimeOffset = false;
        long lastTouchEventTime = 0L;
        long lastDownTime = 0L;
        int lastPointerCount = 0;
        final MotionEvent.PointerProperties[] pointerProps = new MotionEvent.PointerProperties[10];
        final MotionEvent.PointerCoords[] pointerCoords = new MotionEvent.PointerCoords[10];

        AppWindow(String windowId, String packageName, String className, int userId, int width, int height, int densityDpi) {
            this.windowId = windowId;
            this.packageName = packageName;
            this.className = className;
            this.userId = userId;
            this.width = width;
            this.height = height;
            this.densityDpi = densityDpi;
            for (int i = 0; i < pointerProps.length; i++) {
                pointerProps[i] = new MotionEvent.PointerProperties();
                pointerProps[i].toolType = MotionEvent.TOOL_TYPE_FINGER;
                pointerCoords[i] = new MotionEvent.PointerCoords();
                pointerCoords[i].size = 1.0f;
            }
        }
    }

    private AppAgent(
            Context context,
            DisplayManager displayManager,
            Object inputManager,
            Method injectInputEventMethod,
            Method setDisplayIdMethod,
            Object activityTaskManager,
            Method removeTaskMethod
    ) {
        this.context = context;
        this.displayManager = displayManager;
        this.inputManager = inputManager;
        this.injectInputEventMethod = injectInputEventMethod;
        this.setDisplayIdMethod = setDisplayIdMethod;
        this.activityTaskManager = activityTaskManager;
        this.removeTaskMethod = removeTaskMethod;
        this.imageThread = new HandlerThread("ssal-app-images");
        this.imageThread.start();
        this.imageHandler = new Handler(this.imageThread.getLooper());
    }

    public static void main(String[] args) {
        Looper.prepareMainLooper();
        try {
            waitForService("activity");
            waitForService(Context.DISPLAY_SERVICE);
            IBinder inputBinder = waitForService("input");

            Context systemContext = createSystemContext();
            DisplayManager dm = systemContext.getSystemService(DisplayManager.class);
            if (dm == null) {
                throw new IllegalStateException("DisplayManager unavailable");
            }

            Class<?> inputStub = Class.forName("android.hardware.input.IInputManager$Stub");
            Object inputManager = inputStub.getMethod("asInterface", IBinder.class).invoke(null, inputBinder);
            Method injectMethod = inputManager.getClass().getMethod("injectInputEvent", InputEvent.class, int.class);
            Method setDisplayIdMethod = null;
            try {
                setDisplayIdMethod = InputEvent.class.getMethod("setDisplayId", int.class);
            } catch (NoSuchMethodException ignored) {
                // Best-effort reflection
            }

            Object atm = null;
            Method removeTask = null;
            try {
                Class<?> smClass = Class.forName("android.os.ServiceManager");
                Method getService = smClass.getMethod("getService", String.class);
                IBinder atmBinder = (IBinder) getService.invoke(null, "activity_task");
                if (atmBinder != null) {
                    Class<?> atmStub = Class.forName("android.app.IActivityTaskManager$Stub");
                    atm = atmStub.getMethod("asInterface", IBinder.class).invoke(null, atmBinder);
                    if (atm != null) {
                        removeTask = atm.getClass().getMethod("removeTask", int.class);
                    }
                }
            } catch (Throwable ignored) {
                // Optional task cleanup
            }

            AppAgent agent = new AppAgent(systemContext, dm, inputManager, injectMethod, setDisplayIdMethod, atm, removeTask);
            agent.startIoThread();
            System.out.println("GUEST_APP_AGENT=READY");
            System.out.flush();
            Looper.loop();
        } catch (Throwable t) {
            System.err.println("GUEST_APP_AGENT_ERR=" + t);
            t.printStackTrace(System.err);
            System.exit(1);
        }
    }

    private static IBinder waitForService(String name) throws Exception {
        Class<?> smClass = Class.forName("android.os.ServiceManager");
        Method getService = smClass.getMethod("getService", String.class);
        for (int i = 0; i < MAX_SERVICE_WAIT_ATTEMPTS; i++) {
            IBinder binder = (IBinder) getService.invoke(null, name);
            if (binder != null) {
                return binder;
            }
            Thread.sleep(SERVICE_WAIT_MS);
        }
        throw new IllegalStateException("Timed out waiting for service: " + name);
    }

    private static Context createSystemContext() throws Exception {
        Class<?> atClass = Class.forName("android.app.ActivityThread");
        Object at = atClass.getMethod("systemMain").invoke(null);
        Context ctx = (Context) atClass.getMethod("getSystemContext").invoke(at);
        if (ctx == null) {
            throw new IllegalStateException("ActivityThread.getSystemContext() returned null");
        }
        return ctx;
    }

    private void startIoThread() {
        Thread ioThread = new Thread(this::runConnectionLoop, "ssal-app-io");
        ioThread.setDaemon(true);
        ioThread.start();

        Thread frameWriter = new Thread(this::runFrameWriterLoop, "ssal-app-frames");
        frameWriter.setDaemon(true);
        frameWriter.start();
    }

    private void runConnectionLoop() {
        while (true) {
            try (LocalSocket socket = new LocalSocket()) {
                socket.connect(new LocalSocketAddress(SOCKET_PATH, LocalSocketAddress.Namespace.FILESYSTEM));
                System.out.println("GUEST_APP_SOCKET=CONNECTED");
                System.out.flush();

                DataInputStream in = new DataInputStream(new BufferedInputStream(socket.getInputStream()));
                DataOutputStream out = new DataOutputStream(new BufferedOutputStream(socket.getOutputStream()));
                activeOut = out;
                connectionAlive = true;

                while (true) {
                    byte type = in.readByte();
                    int len = in.readInt();
                    if (len < 0 || len > MAX_PAYLOAD_BYTES) {
                        throw new IOException("Invalid payload length: " + len);
                    }
                    byte[] payload = new byte[len];
                    in.readFully(payload);
                    if (type == TYPE_JSON) {
                        handleJsonMessage(new String(payload, StandardCharsets.UTF_8));
                    }
                }
            } catch (EOFException ignored) {
                // Host disconnected cleanly
            } catch (IOException e) {
                System.err.println("GUEST_APP_SOCKET_ERR=" + e.getMessage());
            } catch (Throwable t) {
                System.err.println("GUEST_APP_LOOP_ERR=" + t);
            } finally {
                connectionAlive = false;
                activeOut = null;
                cleanupAllWindows();
            }

            try {
                Thread.sleep(RECONNECT_DELAY_MS);
            } catch (InterruptedException ie) {
                Thread.currentThread().interrupt();
                return;
            }
        }
    }

    private void runFrameWriterLoop() {
        while (true) {
            List<FrameData> batch = new ArrayList<>();
            for (AppWindow win : windows.values()) {
                FrameData frame = win.pendingFrame.getAndSet(null);
                if (frame != null) {
                    batch.add(frame);
                }
            }
            if (batch.isEmpty()) {
                synchronized (frameWakeLock) {
                    try {
                        frameWakeLock.wait(100L);
                    } catch (InterruptedException ie) {
                        Thread.currentThread().interrupt();
                        return;
                    }
                }
                continue;
            }
            for (FrameData frame : batch) {
                if (!connectionAlive) break;
                sendFrame(frame);
            }
        }
    }

    private void sendJson(JSONObject obj) {
        DataOutputStream out = activeOut;
        if (out == null || !connectionAlive) return;
        byte[] bytes = obj.toString().getBytes(StandardCharsets.UTF_8);
        synchronized (writeLock) {
            try {
                out.writeByte(TYPE_JSON);
                out.writeInt(bytes.length);
                out.write(bytes);
                out.flush();
            } catch (IOException ignored) {
                connectionAlive = false;
            }
        }
    }

    private void sendFrame(FrameData frame) {
        DataOutputStream out = activeOut;
        if (out == null || !connectionAlive) return;
        byte[] idBytes = frame.windowId.getBytes(StandardCharsets.UTF_8);
        int payloadLen = 2 + idBytes.length + 4 + 4 + 8 + frame.rgba.length;
        synchronized (writeLock) {
            try {
                out.writeByte(TYPE_FRAME);
                out.writeInt(payloadLen);
                out.writeShort(idBytes.length);
                out.write(idBytes);
                out.writeInt(frame.width);
                out.writeInt(frame.height);
                out.writeLong(frame.seq);
                out.write(frame.rgba);
                out.flush();
            } catch (IOException ignored) {
                connectionAlive = false;
            }
        }
    }

    private void handleJsonMessage(String raw) {
        try {
            JSONObject obj = new JSONObject(raw);
            String op = obj.optString("op", "");
            switch (op) {
                case "list_apps":
                    handleListApps(obj);
                    break;
                case "open_window":
                    handleOpenWindow(obj);
                    break;
                case "resize_window":
                    handleResizeWindow(obj);
                    break;
                case "touch":
                    handleTouch(obj);
                    break;
                case "cancel_touch":
                    handleCancelTouch(obj.optString("windowId", ""));
                    break;
                case "key":
                    handleKey(obj);
                    break;
                case "close_window":
                    handleCloseWindow(obj.optString("windowId", ""), true);
                    break;
                default:
                    break;
            }
        } catch (Throwable t) {
            System.err.println("GUEST_APP_MSG_ERR=" + t);
        }
    }

    private List<AppInfo> queryLaunchableApps() {
        PackageManager pm = context.getPackageManager();
        Intent intent = new Intent(Intent.ACTION_MAIN);
        intent.addCategory(Intent.CATEGORY_LAUNCHER);

        List<ResolveInfo> resolved;
        try {
            resolved = pm.queryIntentActivities(intent, PackageManager.MATCH_ALL);
        } catch (Throwable t) {
            resolved = pm.queryIntentActivities(intent, 0);
        }

        Map<String, AppInfo> dedup = new LinkedHashMap<>();
        if (resolved != null) {
            for (ResolveInfo ri : resolved) {
                if (ri == null || ri.activityInfo == null) continue;
                String pkg = ri.activityInfo.packageName;
                String cls = ri.activityInfo.name;
                if (pkg == null || cls == null || pkg.isEmpty() || cls.isEmpty()) continue;
                String key = "0:" + pkg + "/" + cls;
                if (dedup.containsKey(key)) continue;
                CharSequence labelCs = ri.loadLabel(pm);
                String label = labelCs != null && labelCs.length() > 0 ? labelCs.toString().trim() : pkg;
                dedup.put(key, new AppInfo(pkg, cls, label, 0));
            }
        }

        List<AppInfo> list = new ArrayList<>(dedup.values());
        Collections.sort(list, new Comparator<AppInfo>() {
            @Override
            public int compare(AppInfo a, AppInfo b) {
                int c = a.label.compareToIgnoreCase(b.label);
                if (c != 0) return c;
                return a.packageName.compareTo(b.packageName);
            }
        });
        return list;
    }

    private void handleListApps(JSONObject req) {
        String reqId = req.optString("reqId", "");
        try {
            List<AppInfo> apps = queryLaunchableApps();
            JSONArray arr = new JSONArray();
            for (AppInfo app : apps) {
                JSONObject item = new JSONObject();
                item.put("packageName", app.packageName);
                item.put("className", app.className);
                item.put("label", app.label);
                item.put("userId", app.userId);
                arr.put(item);
            }
            JSONObject resp = new JSONObject();
            resp.put("op", "apps_list");
            resp.put("reqId", reqId);
            resp.put("apps", arr);
            sendJson(resp);
        } catch (Throwable t) {
            sendError("apps_error", reqId, "", t.getMessage());
        }
    }

    private static int clampDim(int val, int fallback) {
        int v = val > 0 ? val : fallback;
        if (v < MIN_DIM) v = MIN_DIM;
        if (v > MAX_DIM) v = MAX_DIM;
        return v & ~1;
    }

    private static int clampDpi(int val) {
        int v = val > 0 ? val : 320;
        if (v < MIN_DPI) return MIN_DPI;
        if (v > MAX_DPI) return MAX_DPI;
        return v;
    }

    private void handleOpenWindow(JSONObject req) {
        String reqId = req.optString("reqId", "");
        String windowId = req.optString("windowId", "");
        String pkg = req.optString("packageName", "");
        String cls = req.optString("className", "");
        int userId = req.optInt("userId", 0);
        int width = clampDim(req.optInt("width", 720), 720);
        int height = clampDim(req.optInt("height", 1280), 1280);
        int dpi = clampDpi(req.optInt("densityDpi", 320));

        if (windowId.isEmpty() || pkg.isEmpty() || cls.isEmpty()) {
            sendError("window_error", reqId, windowId, "Missing windowId or component");
            return;
        }

        // Verify requested component is a launchable MAIN/LAUNCHER activity
        boolean verified = false;
        for (AppInfo app : queryLaunchableApps()) {
            if (app.userId == userId && app.packageName.equals(pkg) && app.className.equals(cls)) {
                verified = true;
                break;
            }
        }
        if (!verified) {
            sendError("window_error", reqId, windowId, "Component is not a launchable activity: " + pkg + "/" + cls);
            return;
        }

        AppWindow existingById = windows.get(windowId);
        if (existingById != null) {
            resizeWindowInternal(existingById, width, height, dpi);
            sendWindowOpened(reqId, existingById);
            return;
        }

        for (AppWindow win : windows.values()) {
            if (win.userId == userId && win.packageName.equals(pkg) && win.className.equals(cls)) {
                sendWindowOpened(reqId, win);
                return;
            }
        }

        if (windows.size() >= MAX_WINDOWS) {
            sendError("window_error", reqId, windowId, "Maximum open app windows reached (" + MAX_WINDOWS + ")");
            return;
        }

        final AppWindow win = new AppWindow(windowId, pkg, cls, userId, width, height, dpi);
        ImageReader reader = null;
        VirtualDisplay vd = null;
        try {
            reader = createReaderForWindow(win, width, height);
            int preferredFlags = DisplayManager.VIRTUAL_DISPLAY_FLAG_PUBLIC
                    | DisplayManager.VIRTUAL_DISPLAY_FLAG_OWN_CONTENT_ONLY
                    | VIRTUAL_DISPLAY_FLAG_SUPPORTS_TOUCH
                    | VIRTUAL_DISPLAY_FLAG_DESTROY_CONTENT_ON_REMOVAL
                    | VIRTUAL_DISPLAY_FLAG_TRUSTED;
            try {
                vd = displayManager.createVirtualDisplay(
                        "ssal-app-" + windowId,
                        width,
                        height,
                        dpi,
                        reader.getSurface(),
                        preferredFlags
                );
            } catch (SecurityException | IllegalArgumentException fallbackEx) {
                int basicFlags = DisplayManager.VIRTUAL_DISPLAY_FLAG_PUBLIC
                        | DisplayManager.VIRTUAL_DISPLAY_FLAG_OWN_CONTENT_ONLY;
                vd = displayManager.createVirtualDisplay(
                        "ssal-app-" + windowId,
                        width,
                        height,
                        dpi,
                        reader.getSurface(),
                        basicFlags
                );
            }

            if (vd == null || vd.getDisplay() == null) {
                reader.close();
                sendError("window_error", reqId, windowId, "createVirtualDisplay returned null");
                return;
            }

            win.imageReader = reader;
            win.virtualDisplay = vd;
            win.displayId = vd.getDisplay().getDisplayId();
            windows.put(windowId, win);

            Intent launchIntent = new Intent(Intent.ACTION_MAIN);
            launchIntent.addCategory(Intent.CATEGORY_LAUNCHER);
            launchIntent.setComponent(new ComponentName(pkg, cls));
            launchIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);

            ActivityOptions opts = ActivityOptions.makeBasic();
            opts.setLaunchDisplayId(win.displayId);
            context.startActivity(launchIntent, opts.toBundle());

            win.taskId = queryTaskIdForDisplay(win.displayId);
            sendWindowOpened(reqId, win);
        } catch (Throwable t) {
            windows.remove(windowId);
            if (vd != null) {
                try { vd.release(); } catch (Throwable ignored) {}
            }
            if (reader != null) {
                try { reader.close(); } catch (Throwable ignored) {}
            }
            sendError("window_error", reqId, windowId, t.getMessage() != null ? t.getMessage() : t.toString());
        }
    }

    private ImageReader createReaderForWindow(final AppWindow win, int width, int height) {
        final ImageReader reader = ImageReader.newInstance(width, height, PixelFormat.RGBA_8888, 3);
        reader.setOnImageAvailableListener(new ImageReader.OnImageAvailableListener() {
            @Override
            public void onImageAvailable(ImageReader r) {
                if (win.closed.get() || win.imageReader != r) return;
                Image image = null;
                try {
                    image = r.acquireLatestImage();
                    if (image == null) return;
                    Image.Plane[] planes = image.getPlanes();
                    if (planes == null || planes.length == 0) return;

                    Rect crop = image.getCropRect();
                    int cropW = crop != null && crop.width() > 0 ? crop.width() : image.getWidth();
                    int cropH = crop != null && crop.height() > 0 ? crop.height() : image.getHeight();
                    int cropLeft = crop != null ? crop.left : 0;
                    int cropTop = crop != null ? crop.top : 0;

                    Image.Plane plane = planes[0];
                    ByteBuffer buf = plane.getBuffer();
                    int rowStride = plane.getRowStride();
                    int pixelStride = plane.getPixelStride();
                    if (buf == null || cropW <= 0 || cropH <= 0 || pixelStride <= 0) return;

                    byte[] rgba = new byte[cropW * cropH * 4];
                    if (pixelStride == 4 && rowStride == cropW * 4 && cropLeft == 0 && cropTop == 0) {
                        buf.rewind();
                        buf.get(rgba, 0, rgba.length);
                    } else {
                        byte[] rowBuf = new byte[rowStride];
                        for (int y = 0; y < cropH; y++) {
                            int srcOffset = (cropTop + y) * rowStride;
                            buf.position(srcOffset);
                            int toRead = Math.min(rowStride, buf.remaining());
                            buf.get(rowBuf, 0, toRead);
                            int dstRow = y * cropW * 4;
                            if (pixelStride == 4) {
                                System.arraycopy(rowBuf, cropLeft * 4, rgba, dstRow, cropW * 4);
                            } else {
                                for (int x = 0; x < cropW; x++) {
                                    int s = (cropLeft + x) * pixelStride;
                                    int d = dstRow + x * 4;
                                    rgba[d] = rowBuf[s];
                                    rgba[d + 1] = rowBuf[s + 1];
                                    rgba[d + 2] = rowBuf[s + 2];
                                    rgba[d + 3] = rowBuf[s + 3];
                                }
                            }
                        }
                    }

                    long seq = ++win.frameSeq;
                    win.pendingFrame.set(new FrameData(win.windowId, cropW, cropH, seq, rgba));
                    synchronized (frameWakeLock) {
                        frameWakeLock.notifyAll();
                    }
                } catch (Throwable ignored) {
                    // Ignore transient acquire failures during resize/close
                } finally {
                    if (image != null) {
                        try { image.close(); } catch (Throwable ignored) {}
                    }
                }
            }
        }, imageHandler);
        return reader;
    }

    private void handleResizeWindow(JSONObject req) {
        String windowId = req.optString("windowId", "");
        AppWindow win = windows.get(windowId);
        if (win == null || win.closed.get()) return;
        int width = clampDim(req.optInt("width", win.width), win.width);
        int height = clampDim(req.optInt("height", win.height), win.height);
        int dpi = clampDpi(req.optInt("densityDpi", win.densityDpi));
        resizeWindowInternal(win, width, height, dpi);
    }

    private void resizeWindowInternal(AppWindow win, int width, int height, int dpi) {
        if (win.width == width && win.height == height && win.densityDpi == dpi) {
            return;
        }
        ImageReader oldReader = win.imageReader;
        ImageReader newReader = createReaderForWindow(win, width, height);
        try {
            win.width = width;
            win.height = height;
            win.densityDpi = dpi;
            win.imageReader = newReader;
            win.virtualDisplay.setSurface(newReader.getSurface());
            win.virtualDisplay.resize(width, height, dpi);
            if (oldReader != null) {
                try { oldReader.close(); } catch (Throwable ignored) {}
            }
            JSONObject resp = new JSONObject();
            resp.put("op", "window_resized");
            resp.put("windowId", win.windowId);
            resp.put("width", width);
            resp.put("height", height);
            sendJson(resp);
        } catch (Throwable t) {
            win.imageReader = oldReader;
            try { newReader.close(); } catch (Throwable ignored) {}
        }
    }

    private void sendWindowOpened(String reqId, AppWindow win) {
        try {
            JSONObject resp = new JSONObject();
            resp.put("op", "window_opened");
            resp.put("reqId", reqId);
            resp.put("windowId", win.windowId);
            resp.put("displayId", win.displayId);
            resp.put("width", win.width);
            resp.put("height", win.height);
            resp.put("taskId", win.taskId);
            sendJson(resp);
        } catch (Throwable ignored) {
        }
    }

    private void sendError(String op, String reqId, String windowId, String error) {
        try {
            JSONObject resp = new JSONObject();
            resp.put("op", op);
            if (!reqId.isEmpty()) resp.put("reqId", reqId);
            if (!windowId.isEmpty()) resp.put("windowId", windowId);
            resp.put("error", error != null ? error : "unknown error");
            sendJson(resp);
        } catch (Throwable ignored) {
        }
    }

    private int queryTaskIdForDisplay(int displayId) {
        if (activityTaskManager == null) return -1;
        try {
            Method getTasks = activityTaskManager.getClass().getMethod("getTasks", int.class);
            Object listObj = getTasks.invoke(activityTaskManager, 32);
            if (listObj instanceof List<?>) {
                for (Object item : (List<?>) listObj) {
                    if (item == null) continue;
                    try {
                        int dId = (int) item.getClass().getField("displayId").get(item);
                        if (dId == displayId) {
                            return (int) item.getClass().getField("taskId").get(item);
                        }
                    } catch (Throwable ignored) {
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        return -1;
    }

    private void handleTouch(JSONObject req) {
        String windowId = req.optString("windowId", "");
        AppWindow win = windows.get(windowId);
        if (win == null || win.closed.get()) return;

        int action = req.optInt("action", 0);
        long downTime = req.optLong("downTime", 0L);
        long eventTime = req.optLong("eventTime", 0L);
        JSONArray pointers = req.optJSONArray("pointers");
        if (pointers == null || pointers.length() == 0) return;

        int count = Math.min(pointers.length(), win.pointerProps.length);
        for (int i = 0; i < count; i++) {
            JSONObject p = pointers.optJSONObject(i);
            if (p == null) continue;
            win.pointerProps[i].id = p.optInt("id", i);
            win.pointerProps[i].toolType = MotionEvent.TOOL_TYPE_FINGER;
            win.pointerCoords[i].x = (float) p.optDouble("x", 0.0);
            win.pointerCoords[i].y = (float) p.optDouble("y", 0.0);
            win.pointerCoords[i].pressure = (float) p.optDouble("pressure", 1.0);
        }

        int masked = action & MotionEvent.ACTION_MASK;
        if (masked == MotionEvent.ACTION_DOWN || !win.hasTouchTimeOffset) {
            win.touchTimeOffsetMs = SystemClock.uptimeMillis() - eventTime;
            win.hasTouchTimeOffset = true;
            win.lastTouchEventTime = downTime + win.touchTimeOffsetMs;
        }

        long guestDownTime = downTime + win.touchTimeOffsetMs;
        long guestEventTime = Math.max(eventTime + win.touchTimeOffsetMs, win.lastTouchEventTime);
        if (guestDownTime > guestEventTime) {
            guestDownTime = guestEventTime;
        }
        win.lastDownTime = guestDownTime;
        win.lastTouchEventTime = guestEventTime;
        win.lastPointerCount = count;

        if (masked == MotionEvent.ACTION_UP || masked == MotionEvent.ACTION_CANCEL) {
            win.touchActive = false;
            win.hasTouchTimeOffset = false;
        } else {
            win.touchActive = true;
        }

        MotionEvent ev = MotionEvent.obtain(
                guestDownTime,
                guestEventTime,
                action,
                count,
                win.pointerProps,
                win.pointerCoords,
                0,
                0,
                1.0f,
                1.0f,
                0,
                0,
                InputDevice.SOURCE_TOUCHSCREEN,
                0
        );
        try {
            injectWithDisplay(ev, win.displayId);
        } finally {
            ev.recycle();
        }
    }

    private void handleCancelTouch(String windowId) {
        AppWindow win = windows.get(windowId);
        if (win != null) {
            cancelTouchForWindow(win);
        }
    }

    private void cancelTouchForWindow(AppWindow win) {
        if (!win.touchActive || win.lastPointerCount <= 0) {
            win.touchActive = false;
            win.hasTouchTimeOffset = false;
            return;
        }
        long now = Math.max(SystemClock.uptimeMillis(), win.lastTouchEventTime);
        MotionEvent ev = MotionEvent.obtain(
                win.lastDownTime,
                now,
                MotionEvent.ACTION_CANCEL,
                win.lastPointerCount,
                win.pointerProps,
                win.pointerCoords,
                0,
                0,
                1.0f,
                1.0f,
                0,
                0,
                InputDevice.SOURCE_TOUCHSCREEN,
                0
        );
        win.touchActive = false;
        win.hasTouchTimeOffset = false;
        try {
            injectWithDisplay(ev, win.displayId);
        } finally {
            ev.recycle();
        }
    }

    private void handleKey(JSONObject req) {
        String windowId = req.optString("windowId", "");
        AppWindow win = windows.get(windowId);
        if (win == null || win.closed.get()) return;

        int action = req.optInt("action", KeyEvent.ACTION_DOWN);
        int keyCode = req.optInt("keyCode", KeyEvent.KEYCODE_BACK);
        long now = SystemClock.uptimeMillis();
        KeyEvent ev = new KeyEvent(
                now,
                now,
                action,
                keyCode,
                0,
                0,
                -1,
                0,
                0,
                InputDevice.SOURCE_KEYBOARD
        );
        injectWithDisplay(ev, win.displayId);
    }

    private void injectWithDisplay(InputEvent ev, int displayId) {
        try {
            if (setDisplayIdMethod != null && displayId != Display.INVALID_DISPLAY) {
                setDisplayIdMethod.invoke(ev, displayId);
            }
            injectInputEventMethod.invoke(inputManager, ev, INJECT_INPUT_EVENT_MODE_ASYNC);
        } catch (Throwable ignored) {
        }
    }

    private void handleCloseWindow(String windowId, boolean notifyHost) {
        AppWindow win = windows.remove(windowId);
        if (win == null) return;
        win.closed.set(true);
        win.pendingFrame.set(null);
        cancelTouchForWindow(win);

        if (activityTaskManager != null && removeTaskMethod != null) {
            int taskId = win.taskId > 0 ? win.taskId : queryTaskIdForDisplay(win.displayId);
            if (taskId > 0) {
                try {
                    removeTaskMethod.invoke(activityTaskManager, taskId);
                } catch (Throwable ignored) {
                }
            }
        }
        if (win.virtualDisplay != null) {
            try { win.virtualDisplay.release(); } catch (Throwable ignored) {}
        }
        if (win.imageReader != null) {
            try { win.imageReader.close(); } catch (Throwable ignored) {}
        }

        if (notifyHost) {
            try {
                JSONObject resp = new JSONObject();
                resp.put("op", "window_closed");
                resp.put("windowId", windowId);
                sendJson(resp);
            } catch (Throwable ignored) {
            }
        }
    }

    private void cleanupAllWindows() {
        List<String> ids = new ArrayList<>(windows.keySet());
        for (String id : ids) {
            handleCloseWindow(id, false);
        }
    }
}
