package dev.ssal.app;

import android.app.ActivityManager;
import android.app.ActivityOptions;
import android.app.TaskStackListener;
import android.app.KeyguardManager;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.graphics.drawable.AdaptiveIconDrawable;
import android.graphics.drawable.Drawable;
import android.hardware.HardwareBuffer;
import android.hardware.SyncFence;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.media.Image;
import android.media.ImageReader;
import android.net.LocalSocket;
import android.net.LocalSocketAddress;
import android.os.Binder;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import android.os.PowerManager;
import android.os.ResultReceiver;
import android.os.ParcelFileDescriptor;
import android.system.ErrnoException;
import android.system.Os;
import android.system.OsConstants;
import android.os.SystemClock;
import android.os.UserManager;
import android.util.Base64;
import android.view.Display;
import android.view.InputDevice;
import android.view.InputEvent;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.Surface;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.BufferedInputStream;
import java.io.BufferedOutputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.EOFException;
import java.io.FileDescriptor;
import java.io.IOException;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.time.Duration;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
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
    private static final byte TYPE_GRAPHICS_OFFER = 3;
    private static final byte TYPE_HARDWARE_FRAME = 4;
    private static final int MAX_PAYLOAD_BYTES = 16 * 1024 * 1024;
    private static final int FRAME_HEADER_BYTES = 18;
    private static final int MAX_WINDOW_ID_BYTES = 0xFFFF;
    private static final int MAX_FRAME_PIXELS = (MAX_PAYLOAD_BYTES - FRAME_HEADER_BYTES - MAX_WINDOW_ID_BYTES) / 4;
    private static final int MAX_WINDOWS = 4;
    private static final int MIN_DIM = 240;
    private static final int MAX_DIM = 4096;
    private static final int MIN_DPI = 120;
    private static final int MAX_DPI = 640;
    private static final int ICON_SIZE_PX = 192;
    private static final int INJECT_INPUT_EVENT_MODE_ASYNC = 0;

    private static final int VIRTUAL_DISPLAY_FLAG_CAN_SHOW_WITH_INSECURE_KEYGUARD = 1 << 5;
    private static final int VIRTUAL_DISPLAY_FLAG_SUPPORTS_TOUCH = 1 << 6;
    private static final int VIRTUAL_DISPLAY_FLAG_DESTROY_CONTENT_ON_REMOVAL = 1 << 8;
    private static final int VIRTUAL_DISPLAY_FLAG_TRUSTED = 1 << 10;
    private static final int VIRTUAL_DISPLAY_FLAG_OWN_DISPLAY_GROUP = 1 << 11;
    private static final int VIRTUAL_DISPLAY_FLAG_ALWAYS_UNLOCKED = 1 << 12;

    private final Context context;
    private final DisplayManager displayManager;
    private final KeyguardManager keyguardManager;
    private final Object inputManager;
    private final Method injectInputEventMethod;
    private final Method setDisplayIdMethod;
    private final Object activityTaskManager;
    private final Method startActivityAsUserMethod;
    private final Method removeTaskMethod;
    private final HandlerThread imageThread;
    private final Handler imageHandler;

    private final ConcurrentHashMap<String, AppWindow> windows = new ConcurrentHashMap<>();
    private static final String GUEST_APP_PACKAGE = "alyac.android.ssalguest";
    private static final String DISPLAY_AUTHORITY = GUEST_APP_PACKAGE + ".display";
    private final IBinder providerToken = new Binder();
    private Object guestDisplayProvider;
    private final AtomicBoolean cdmApprovalPending = new AtomicBoolean(false);
    private final Object frameWakeLock = new Object();
    private volatile ParcelFileDescriptor graphicsSocket;
    private volatile boolean graphicsReady;
    private boolean graphicsLibraryLoaded;

    private static native boolean sendHardwareFrame(int socket, HardwareBuffer buffer);
    private final Object writeLock = new Object();
    private final ExecutorService iconExecutor = Executors.newSingleThreadExecutor(r -> {
        Thread t = new Thread(r, "ssal-app-icons");
        t.setDaemon(true);
        return t;
    });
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
        final long versionCode;

        AppInfo(String packageName, String className, String label, int userId, long versionCode) {
            this.packageName = packageName;
            this.className = className;
            this.label = label;
            this.userId = userId;
            this.versionCode = versionCode;
        }
    }

    private final class TaskEvents extends TaskStackListener {
        private final Handler handler;

        TaskEvents(Handler handler) {
            this.handler = handler;
        }

        @Override
        public void onTaskRemoved(int taskId) {
            handler.post(() -> closeRemovedTask(taskId));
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
        int missingTaskChecks;
        VirtualDisplay virtualDisplay;
        volatile boolean guestAppDisplay;
        boolean hardwareFrames = true;
        boolean reportedReadFailure;
        Image leasedImage;
        ImageReader leasedReader;
        long leasedSequence;
        volatile ImageReader imageReader;
        PowerManager.WakeLock screenWakeLock;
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
            KeyguardManager keyguardManager,
            Object inputManager,
            Method injectInputEventMethod,
            Method setDisplayIdMethod,
            Object activityTaskManager,
            Method startActivityAsUserMethod,
            Method removeTaskMethod
    ) {
        this.context = context;
        this.displayManager = displayManager;
        this.keyguardManager = keyguardManager;
        this.inputManager = inputManager;
        this.injectInputEventMethod = injectInputEventMethod;
        this.setDisplayIdMethod = setDisplayIdMethod;
        this.activityTaskManager = activityTaskManager;
        this.startActivityAsUserMethod = startActivityAsUserMethod;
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
            waitForService("trust");
            IBinder inputBinder = waitForService("input");

            Context systemContext = createSystemContext();
            DisplayManager dm = systemContext.getSystemService(DisplayManager.class);
            if (dm == null) {
                throw new IllegalStateException("DisplayManager unavailable");
            }
            KeyguardManager km = systemContext.getSystemService(KeyguardManager.class);
            if (km == null) {
                throw new IllegalStateException("KeyguardManager unavailable");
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

            IBinder atmBinder = waitForService("activity_task");
            Class<?> atmInterface = Class.forName("android.app.IActivityTaskManager");
            Class<?> atmStub = Class.forName("android.app.IActivityTaskManager$Stub");
            Object atm = atmStub.getMethod("asInterface", IBinder.class).invoke(null, atmBinder);
            Method startActivityAsUser = atmInterface.getMethod("startActivityAsUser",
                    Class.forName("android.app.IApplicationThread"), String.class, String.class,
                    Intent.class, String.class, IBinder.class, String.class, int.class, int.class,
                    Class.forName("android.app.ProfilerInfo"), Bundle.class, int.class);
            Method removeTask = null;
            try {
                removeTask = atmInterface.getMethod("removeTask", int.class);
            } catch (NoSuchMethodException ignored) {
                // Optional task cleanup
            }

            AppAgent agent = new AppAgent(systemContext, dm, km, inputManager, injectMethod,
                    setDisplayIdMethod, atm, startActivityAsUser, removeTask);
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

    private boolean isSecurelyLocked() {
        return keyguardManager.isKeyguardSecure()
                && (keyguardManager.isKeyguardLocked() || keyguardManager.isDeviceLocked());
    }

    private int resolveAdjacentFlagIfSupported() {
        if (Build.VERSION.SDK_INT < 37) {
            return 0;
        }
        try {
            return DisplayManager.class.getField("VIRTUAL_DISPLAY_FLAG_DEFAULT_GROUP_ADJACENT").getInt(null);
        } catch (Throwable ignored) {
            return 0;
        }
    }

    private Bundle guestDisplayCall(String method, String windowId, Bundle request) throws Exception {
        if (guestDisplayProvider == null) {
            Class<?> amClass = Class.forName("android.app.IActivityManager");
            Object am = ActivityManager.class.getMethod("getService").invoke(null);
            Object holder = amClass.getMethod("getContentProviderExternal",
                    String.class, int.class, IBinder.class, String.class)
                    .invoke(am, DISPLAY_AUTHORITY, 0, providerToken, "ssal-app-agent");
            if (holder == null) return Bundle.EMPTY;
            guestDisplayProvider = holder.getClass().getField("provider").get(holder);
        }
        try {
            Class<?> providerClass = Class.forName("android.content.IContentProvider");
            Class<?> attributionClass = Class.forName("android.content.AttributionSource");
            Object attribution = Context.class.getMethod("getAttributionSource").invoke(context);
            Bundle response = (Bundle) providerClass.getMethod("call", attributionClass,
                    String.class, String.class, String.class, Bundle.class)
                    .invoke(guestDisplayProvider, attribution, DISPLAY_AUTHORITY, method, windowId, request);
            return response != null ? response : Bundle.EMPTY;
        } catch (InvocationTargetException error) {
            if (error.getCause() instanceof android.os.DeadObjectException) {
                guestDisplayProvider = null;
            }
            throw error;
        }
    }

    private static Bundle displayRequest(int width, int height, int dpi, Surface surface) {
        Bundle request = new Bundle();
        request.putInt("width", width);
        request.putInt("height", height);
        request.putInt("dpi", dpi);
        request.putParcelable("surface", surface);
        return request;
    }

    private void requestCdmApproval(String windowId) {
        if (!cdmApprovalPending.compareAndSet(false, true)) return;
        try {
            Intent intent = new Intent(Intent.ACTION_MAIN)
                    .setClassName(GUEST_APP_PACKAGE, GUEST_APP_PACKAGE + ".MainActivity")
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            ResultReceiver callback = new ResultReceiver(new Handler(Looper.getMainLooper())) {
                @Override
                protected void onReceiveResult(int associationId, Bundle result) {
                    cdmApprovalPending.set(false);
                    try {
                        JSONObject response = new JSONObject();
                        response.put("op", associationId > 0 ? "cdm_approved" : "cdm_failed");
                        sendJson(response);
                    } catch (Exception error) {
                        System.err.println("GUEST_APP_CDM_NOTIFY_ERR=" + error);
                    }
                }
            };
            Parcel parcel = Parcel.obtain();
            try {
                // The Guest APK can unmarshal the framework receiver, not this JAR's subclass.
                callback.writeToParcel(parcel, 0);
                parcel.setDataPosition(0);
                intent.putExtra("approval", ResultReceiver.CREATOR.createFromParcel(parcel));
            } finally {
                parcel.recycle();
            }
            int result = (Integer) startActivityAsUserMethod.invoke(activityTaskManager,
                    null, context.getPackageName(), null, intent, null, null, null,
                    0, 0, null, ActivityOptions.makeBasic().toBundle(), 0);
            if (!(Boolean) ActivityManager.class.getMethod("isStartResultSuccessful", int.class)
                    .invoke(null, result)) {
                throw new IllegalStateException("CDM Activity start failed: " + result);
            }
        } catch (Exception error) {
            cdmApprovalPending.set(false);
            sendError("window_error", "", windowId, "Unable to open the Guest CDM approval screen");
            System.err.println("GUEST_APP_CDM_ACTIVITY_ERR=" + error);
        }
    }

    private void releaseGuestDisplay(AppWindow win) {
        if (!win.guestAppDisplay) return;
        try {
            guestDisplayCall("release", win.windowId, null);
        } catch (Exception error) {
            System.err.println("GUEST_APP_VDM_RELEASE_ERR=" + error);
        } finally {
            win.guestAppDisplay = false;
        }
    }

    private static int displayGroupId(Display display) {
        if (display == null) return -1;
        try {
            Class<?> infoClass = Class.forName("android.view.DisplayInfo");
            Object info = infoClass.getConstructor().newInstance();
            if ((Boolean) Display.class.getMethod("getDisplayInfo", infoClass).invoke(display, info)) {
                return infoClass.getField("displayGroupId").getInt(info);
            }
        } catch (ReflectiveOperationException e) {
            System.err.println("GUEST_APP_DISPLAY_GROUP_ERR=" + e);
        }
        return -1;
    }

    private void wakeDisplayGroupOnly(Display display) {
        if (displayGroupId(display) <= 0 || isSecurelyLocked()) return;
        try {
            Class<?> smClass = Class.forName("android.os.ServiceManager");
            IBinder binder = (IBinder) smClass.getMethod("getService", String.class).invoke(null, Context.POWER_SERVICE);
            if (binder == null) return;
            Class<?> pmStub = Class.forName("android.os.IPowerManager$Stub");
            Object pm = pmStub.getMethod("asInterface", IBinder.class).invoke(null, binder);
            if (pm == null) return;
            Method wake = Class.forName("android.os.IPowerManager").getMethod("wakeUpWithDisplayId",
                    long.class, int.class, String.class, String.class, int.class);
            wake.invoke(pm, SystemClock.uptimeMillis(), 0, "ssal-app-task",
                    context.getPackageName(), display.getDisplayId());
        } catch (NoSuchMethodException ignored) {
            // Older releases start new independent groups awake.
        } catch (ReflectiveOperationException e) {
            System.err.println("GUEST_APP_DISPLAY_WAKE_ERR=" + e);
        }
    }

    private void startIoThread() {
        Thread ioThread = new Thread(this::runConnectionLoop, "ssal-app-io");
        ioThread.setDaemon(true);
        ioThread.start();

        Thread frameWriter = new Thread(this::runFrameWriterLoop, "ssal-app-frames");
        frameWriter.setDaemon(true);
        frameWriter.start();

        Handler taskHandler = new Handler(Looper.getMainLooper());
        try {
            Class<?> listenerType = Class.forName("android.app.ITaskStackListener");
            activityTaskManager.getClass().getMethod("registerTaskStackListener", listenerType)
                    .invoke(activityTaskManager, new TaskEvents(taskHandler));
            System.out.println("GUEST_APP_TASK_LISTENER=REGISTERED");
        } catch (ReflectiveOperationException | LinkageError | RuntimeException e) {
            System.err.println("GUEST_APP_TASK_LISTENER_UNAVAILABLE=" + e);
        }
        taskHandler.postDelayed(new Runnable() {
            private boolean userUnlocked;

            @Override
            public void run() {
                if (!userUnlocked) {
                    UserManager userManager = context.getSystemService(UserManager.class);
                    if (userManager != null && userManager.isUserUnlocked()) {
                        userUnlocked = true;
                        sendJson(new JSONObject(Collections.singletonMap("op", "apps_changed")));
                    }
                }
                checkWindowTasks();
                taskHandler.postDelayed(this, 750L);
            }
        }, 750L);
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
                    if (type == TYPE_GRAPHICS_OFFER && len == 0 && graphicsSocket == null) {
                        offerGraphicsSocket(socket);
                    } else if (type == TYPE_JSON) {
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
                closeGraphicsSocket();
            }

            try {
                Thread.sleep(RECONNECT_DELAY_MS);
            } catch (InterruptedException ie) {
                Thread.currentThread().interrupt();
                return;
            }
        }
    }

    private void offerGraphicsSocket(LocalSocket control) throws IOException {
        if (Build.VERSION.SDK_INT < 33) return;
        FileDescriptor local = new FileDescriptor();
        FileDescriptor remote = new FileDescriptor();
        try {
            if (!graphicsLibraryLoaded) {
                System.load("/run/ssal/libssal_app_frames.so");
                graphicsLibraryLoaded = true;
            }
            Os.socketpair(OsConstants.AF_UNIX, OsConstants.SOCK_SEQPACKET | OsConstants.SOCK_CLOEXEC,
                    0, local, remote);
            Os.shutdown(remote, OsConstants.SHUT_WR);
            Os.shutdown(local, OsConstants.SHUT_RD);
            control.setFileDescriptorsForSend(new FileDescriptor[]{remote});
            control.getOutputStream().write(new byte[]{TYPE_GRAPHICS_OFFER, 0, 0, 0, 0});
            graphicsSocket = ParcelFileDescriptor.dup(local);
        } catch (ErrnoException | LinkageError | SecurityException e) {
            System.err.println("GUEST_APP_GRAPHICS_UNAVAILABLE=" + e);
        } finally {
            control.setFileDescriptorsForSend(null);
            closeFd(remote);
            closeFd(local);
        }
    }

    private void closeGraphicsSocket() {
        graphicsReady = false;
        ParcelFileDescriptor socket = graphicsSocket;
        graphicsSocket = null;
        if (socket != null) {
            try { socket.close(); } catch (IOException ignored) {}
        }
    }

    private static void closeFd(FileDescriptor fd) {
        if (fd == null || !fd.valid()) return;
        try { Os.close(fd); } catch (ErrnoException ignored) {}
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
        sendPacket(TYPE_JSON, obj.toString().getBytes(StandardCharsets.UTF_8));
    }

    private void sendPacket(byte type, byte[] bytes) {
        DataOutputStream out = activeOut;
        if (out == null || !connectionAlive) return;
        synchronized (writeLock) {
            try {
                out.writeByte(type);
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
        int payloadLen = FRAME_HEADER_BYTES + idBytes.length + frame.rgba.length;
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

    private synchronized void handleJsonMessage(String raw) {
        try {
            JSONObject obj = new JSONObject(raw);
            String op = obj.optString("op", "");
            switch (op) {
                case "hardware_ready":
                    graphicsReady = graphicsSocket != null;
                    break;
                case "hardware_release":
                    releaseHardwareFrame(obj);
                    break;
                case "list_apps":
                    handleListApps(obj);
                    break;
                case "get_app_icons":
                    handleGetAppIcons(obj);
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
        Map<String, Long> versionCache = new HashMap<>();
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
                Long versionCode = versionCache.get(pkg);
                if (versionCode == null) {
                    long vc = 0L;
                    try {
                        PackageInfo pi = pm.getPackageInfo(pkg, 0);
                        if (pi != null) {
                            vc = pi.getLongVersionCode();
                        }
                    } catch (Throwable ignored) {
                    }
                    versionCode = vc;
                    versionCache.put(pkg, versionCode);
                }
                dedup.put(key, new AppInfo(pkg, cls, label, 0, versionCode));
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
                item.put("versionCode", app.versionCode);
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

    private void handleGetAppIcons(JSONObject req) {
        final String reqId = req.optString("reqId", "");
        final JSONArray requested = req.optJSONArray("apps");
        if (requested == null || requested.length() == 0) {
            return;
        }
        iconExecutor.execute(() -> {
            try {
                PackageManager pm = context.getPackageManager();
                Intent intent = new Intent(Intent.ACTION_MAIN);
                intent.addCategory(Intent.CATEGORY_LAUNCHER);
                List<ResolveInfo> resolved;
                try {
                    resolved = pm.queryIntentActivities(intent, PackageManager.MATCH_ALL);
                } catch (Throwable t) {
                    resolved = pm.queryIntentActivities(intent, 0);
                }
                Map<String, ResolveInfo> resolveMap = new HashMap<>();
                if (resolved != null) {
                    for (ResolveInfo ri : resolved) {
                        if (ri == null || ri.activityInfo == null) continue;
                        String pkg = ri.activityInfo.packageName;
                        String cls = ri.activityInfo.name;
                        if (pkg != null && cls != null) {
                            resolveMap.putIfAbsent(pkg + "/" + cls, ri);
                        }
                    }
                }

                JSONArray icons = new JSONArray();
                for (int i = 0; i < requested.length(); i++) {
                    JSONObject item = requested.optJSONObject(i);
                    if (item == null) continue;
                    String pkg = item.optString("packageName", "");
                    String cls = item.optString("className", "");
                    int userId = item.optInt("userId", 0);
                    if (pkg.isEmpty() || cls.isEmpty()) continue;

                    ResolveInfo ri = resolveMap.get(pkg + "/" + cls);
                    Drawable drawable = ri != null ? ri.loadIcon(pm) : null;
                    if (drawable == null) {
                        try {
                            drawable = pm.getApplicationIcon(pkg);
                        } catch (Throwable ignored) {
                        }
                    }
                    if (drawable == null) continue;

                    boolean[] isAdaptive = new boolean[1];
                    byte[] webp = renderIconWebp(drawable, isAdaptive);
                    if (webp == null || webp.length == 0) continue;

                    JSONObject iconObj = new JSONObject();
                    iconObj.put("packageName", pkg);
                    iconObj.put("className", cls);
                    iconObj.put("userId", userId);
                    iconObj.put("adaptive", isAdaptive[0]);
                    iconObj.put("webpBase64", Base64.encodeToString(webp, Base64.NO_WRAP));
                    icons.put(iconObj);
                }

                JSONObject resp = new JSONObject();
                resp.put("op", "app_icons");
                resp.put("reqId", reqId);
                resp.put("icons", icons);
                sendJson(resp);
            } catch (Throwable t) {
                System.err.println("GUEST_APP_ICONS_ERR=" + t);
            }
        });
    }

    @SuppressWarnings("deprecation")
    private static byte[] renderIconWebp(Drawable drawable, boolean[] isAdaptiveOut) {
        Bitmap bitmap = Bitmap.createBitmap(ICON_SIZE_PX, ICON_SIZE_PX, Bitmap.Config.ARGB_8888);
        try {
            Canvas canvas = new Canvas(bitmap);
            if (drawable instanceof AdaptiveIconDrawable) {
                AdaptiveIconDrawable adaptive = (AdaptiveIconDrawable) drawable;
                adaptive.setBounds(0, 0, ICON_SIZE_PX, ICON_SIZE_PX);
                Drawable bg = adaptive.getBackground();
                if (bg != null) {
                    bg.draw(canvas);
                }
                Drawable fg = adaptive.getForeground();
                if (fg != null) {
                    fg.draw(canvas);
                }
                isAdaptiveOut[0] = true;
            } else {
                drawable.setBounds(0, 0, ICON_SIZE_PX, ICON_SIZE_PX);
                drawable.draw(canvas);
                isAdaptiveOut[0] = false;
            }
            ByteArrayOutputStream out = new ByteArrayOutputStream(4096);
            Bitmap.CompressFormat fmt = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R
                    ? Bitmap.CompressFormat.WEBP_LOSSY
                    : Bitmap.CompressFormat.WEBP;
            if (!bitmap.compress(fmt, 88, out)) {
                return null;
            }
            return out.toByteArray();
        } finally {
            bitmap.recycle();
        }
    }

    private static int[] fitDisplay(int width, int height, int dpi,
                                    int defaultWidth, int defaultHeight, int defaultDpi) {
        width = Math.max(MIN_DIM, width > 0 ? width : defaultWidth);
        height = Math.max(MIN_DIM, height > 0 ? height : defaultHeight);
        double scale = Math.min(1.0, (double) MAX_DIM / Math.max(width, height));
        scale = Math.min(scale, Math.sqrt(MAX_FRAME_PIXELS / ((double) width * height)));
        return new int[] {
                Math.max(1, (int) (width * scale)),
                Math.max(1, (int) (height * scale)),
                dpi > 0 ? Math.max(MIN_DPI, (int) Math.round(clampDpi(dpi) * scale)) : defaultDpi
        };
    }

    private static int clampDpi(int val) {
        int v = val > 0 ? val : 320;
        return Math.max(MIN_DPI, Math.min(MAX_DPI, v));
    }

    private void handleOpenWindow(JSONObject req) {
        String reqId = req.optString("reqId", "");
        String windowId = req.optString("windowId", "");
        String pkg = req.optString("packageName", "");
        String cls = req.optString("className", "");
        int userId = req.optInt("userId", 0);
        int[] metrics = fitDisplay(req.optInt("width"), req.optInt("height"),
                clampDpi(req.optInt("densityDpi", 320)), 720, 1280, 320);
        int width = metrics[0];
        int height = metrics[1];
        int dpi = metrics[2];

        if (windowId.isEmpty() || windowId.getBytes(StandardCharsets.UTF_8).length > MAX_WINDOW_ID_BYTES
                || pkg.isEmpty() || cls.isEmpty()) {
            sendError("window_error", reqId, windowId, "Invalid windowId or component");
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
            resizeWindowInternal(existingById, width, height, dpi, false);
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

        if (isSecurelyLocked()) {
            try {
                JSONObject resp = new JSONObject();
                resp.put("op", "window_locked");
                resp.put("reqId", reqId);
                resp.put("windowId", windowId);
                sendJson(resp);
            } catch (Throwable ignored) {
            }
            return;
        }

        final AppWindow win = new AppWindow(windowId, pkg, cls, userId, width, height, dpi);
        ImageReader reader = null;
        VirtualDisplay vd = null;
        try {
            reader = createReaderForWindow(win, width, height);
            win.imageReader = reader;
            boolean alwaysUnlocked = !keyguardManager.isKeyguardSecure();
            int basicFlags = DisplayManager.VIRTUAL_DISPLAY_FLAG_OWN_CONTENT_ONLY
                    | (alwaysUnlocked ? VIRTUAL_DISPLAY_FLAG_CAN_SHOW_WITH_INSECURE_KEYGUARD : 0);
            int trustedFlags = basicFlags
                    | VIRTUAL_DISPLAY_FLAG_SUPPORTS_TOUCH
                    | VIRTUAL_DISPLAY_FLAG_DESTROY_CONTENT_ON_REMOVAL
                    | VIRTUAL_DISPLAY_FLAG_TRUSTED;
            int adjacentFlag = resolveAdjacentFlagIfSupported();
            int preferredFlags;
            if (Build.VERSION.SDK_INT >= 37 && adjacentFlag != 0) {
                preferredFlags = trustedFlags | adjacentFlag | (alwaysUnlocked ? VIRTUAL_DISPLAY_FLAG_ALWAYS_UNLOCKED : 0);
            } else {
                preferredFlags = trustedFlags
                        | VIRTUAL_DISPLAY_FLAG_OWN_DISPLAY_GROUP
                        | (alwaysUnlocked ? VIRTUAL_DISPLAY_FLAG_ALWAYS_UNLOCKED : 0);
            }
            int usedFlags = trustedFlags;
            int preferredGroupId = -1;
            String via = "vdm";
            Display display = null;
            if (Build.VERSION.SDK_INT >= 34) {
                Bundle request = displayRequest(width, height, dpi, reader.getSurface());
                request.putInt("flags", usedFlags);
                request.putBoolean("alwaysUnlocked", alwaysUnlocked);
                request.putBinder("agent", providerToken);
                Bundle response = Bundle.EMPTY;
                try {
                    response = guestDisplayCall("create", windowId, request);
                } catch (Exception error) {
                    Throwable cause = error instanceof InvocationTargetException ? error.getCause() : error;
                    System.err.println("GUEST_APP_VDM_DISPLAY_ERR=" + cause);
                }
                if (response.getBoolean("needsApproval")) {
                    reader.close();
                    JSONObject pending = new JSONObject();
                    pending.put("op", "window_cdm_pending");
                    pending.put("reqId", reqId);
                    pending.put("windowId", windowId);
                    sendJson(pending);
                    requestCdmApproval(windowId);
                    return;
                }
                int displayId = response.getInt("displayId", -1);
                if (displayId > 0) {
                    win.guestAppDisplay = true;
                    display = displayManager.getDisplay(displayId);
                    preferredGroupId = displayGroupId(display);
                    if (preferredGroupId <= 0) {
                        releaseGuestDisplay(win);
                        display = null;
                    }
                }
            }
            if (display == null) {
                via = "dm";
                usedFlags = preferredFlags;
                try {
                    vd = displayManager.createVirtualDisplay(
                            "ssal-app-" + windowId,
                            width,
                            height,
                            dpi,
                            reader.getSurface(),
                            preferredFlags
                    );
                    if (vd != null) {
                        preferredGroupId = displayGroupId(vd.getDisplay());
                        if (preferredGroupId <= 0) {
                            // Some builds put OWN_DISPLAY_GROUP in group 0 anyway, where it loses never-blank behavior.
                            vd.release();
                            vd = null;
                        }
                    }
                } catch (SecurityException | IllegalArgumentException fallbackEx) {
                    System.err.println("GUEST_APP_DISPLAY_FLAGS_ERR=" + fallbackEx);
                }
            }
            boolean usedFallback = display == null && vd == null;
            if (usedFallback) {
                try {
                    usedFlags = trustedFlags;
                    vd = displayManager.createVirtualDisplay(
                            "ssal-app-" + windowId,
                            width,
                            height,
                            dpi,
                            reader.getSurface(),
                            trustedFlags
                    );
                } catch (SecurityException | IllegalArgumentException basicFallbackEx) {
                    usedFlags = basicFlags;
                    vd = displayManager.createVirtualDisplay(
                            "ssal-app-" + windowId,
                            width,
                            height,
                            dpi,
                            reader.getSurface(),
                            basicFlags
                    );
                }
            }

            if (display == null && vd != null) display = vd.getDisplay();
            if (display == null) {
                reader.close();
                sendError("window_error", reqId, windowId, "createVirtualDisplay returned null");
                return;
            }

            win.virtualDisplay = vd;

            win.displayId = display.getDisplayId();
            if (usedFallback) {
                PowerManager power = context.getSystemService(PowerManager.class);
                win.screenWakeLock = power.newWakeLock(PowerManager.SCREEN_BRIGHT_WAKE_LOCK, "ssal:app-task");
                win.screenWakeLock.acquire();
                if (!power.isInteractive()) {
                    PowerManager.class.getMethod("wakeUp", long.class, String.class)
                            .invoke(power, SystemClock.uptimeMillis(), "ssal:app-task");
                }
            } else if (display.getState() != Display.STATE_ON) {
                wakeDisplayGroupOnly(display);
            }
            System.out.println("GUEST_APP_VD_CREATED windowId=" + windowId
                    + " displayId=" + win.displayId
                    + " via=" + via
                    + " sdk=" + Build.VERSION.SDK_INT
                    + " flags=0x" + Integer.toHexString(usedFlags)
                    + " fallback=" + usedFallback
                    + " preferredGroupId=" + preferredGroupId
                    + " state=" + display.getState());
            System.out.flush();
            windows.put(windowId, win);

            Intent launchIntent = new Intent(Intent.ACTION_MAIN);
            launchIntent.addCategory(Intent.CATEGORY_LAUNCHER);
            launchIntent.setComponent(new ComponentName(pkg, cls));
            launchIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);

            ActivityOptions opts = ActivityOptions.makeBasic();
            opts.setLaunchDisplayId(win.displayId);
            // The standalone agent has no registered application thread. ATMS checks its Binder UID.
            int result = (Integer) startActivityAsUserMethod.invoke(activityTaskManager,
                    null, context.getPackageName(), null, launchIntent, null, null, null,
                    0, 0, null, opts.toBundle(), userId);
            if (!(Boolean) ActivityManager.class.getMethod("isStartResultSuccessful", int.class)
                    .invoke(null, result)) {
                throw new IllegalStateException("Guest activity start failed (result " + result + ")");
            }

            rememberWindowTask(win);
            sendWindowOpened(reqId, win);
        } catch (Throwable t) {
            windows.remove(windowId);
            releaseGuestDisplay(win);
            if (win.screenWakeLock != null && win.screenWakeLock.isHeld()) {
                win.screenWakeLock.release();
            }
            if (vd != null) {
                try { vd.release(); } catch (Throwable ignored) {}
            }
            if (reader != null) {
                try { reader.close(); } catch (Throwable ignored) {}
            }
            Throwable cause = t instanceof InvocationTargetException ? t.getCause() : t;
            sendError("window_error", reqId, windowId,
                    cause.getMessage() != null ? cause.getMessage() : cause.toString());
        }
    }

    private ImageReader createReaderForWindow(final AppWindow win, int width, int height) {
        final ImageReader reader = graphicsReady
                ? ImageReader.newInstance(width, height, PixelFormat.RGBA_8888, 3,
                        HardwareBuffer.USAGE_CPU_READ_OFTEN | HardwareBuffer.USAGE_GPU_SAMPLED_IMAGE)
                : ImageReader.newInstance(width, height, PixelFormat.RGBA_8888, 3);
        reader.setOnImageAvailableListener(r -> captureFrame(win, r), imageHandler);
        return reader;
    }

    private void captureFrame(AppWindow win, ImageReader r) {
        if (r == null || win.closed.get() || win.imageReader != r) return;
        Image image = null;
        try {
            synchronized (win) {
                if (win.leasedImage != null) return;
            }
            image = r.acquireLatestImage();
            if (image == null) return;
            if (graphicsReady && win.guestAppDisplay) {
                synchronized (win) {
                    if (win.imageReader != r || win.closed.get()) return;
                    if (win.hardwareFrames && sendHardwareImage(win, r, image)) {
                        image = null;
                        return;
                    }
                    win.hardwareFrames = false;
                }
            }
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
            if (seq == 1) {
                System.out.println("GUEST_APP_FIRST_FRAME windowId=" + win.windowId
                        + " size=" + cropW + "x" + cropH);
            }
            win.pendingFrame.set(new FrameData(win.windowId, cropW, cropH, seq, rgba));
            synchronized (frameWakeLock) {
                frameWakeLock.notifyAll();
            }
        } catch (IOException | RuntimeException e) {
            if (!win.reportedReadFailure && !win.closed.get() && win.imageReader == r) {
                win.reportedReadFailure = true;
                System.err.println("GUEST_APP_FRAME_READ_ERR windowId=" + win.windowId + ": " + e);
            }
        } finally {
            if (image != null) {
                try { image.close(); } catch (Throwable ignored) {}
            }
        }
    }

    private boolean sendHardwareImage(AppWindow win, ImageReader reader, Image image) throws IOException {
        ParcelFileDescriptor socket = graphicsSocket;
        byte[] id = win.windowId.getBytes(StandardCharsets.UTF_8);
        if (win.closed.get() || socket == null || id.length > 110) return false;
        Rect crop = image.getCropRect();
        if (!crop.equals(new Rect(0, 0, image.getWidth(), image.getHeight()))) return false;
        try (HardwareBuffer buffer = image.getHardwareBuffer(); SyncFence fence = image.getFence()) {
            if (buffer == null || (fence.isValid() && !fence.await(Duration.ofMillis(50)))) return false;
            long seq = ++win.frameSeq;
            ByteBuffer metadata = ByteBuffer.allocate(FRAME_HEADER_BYTES + id.length);
            metadata.putShort((short) id.length).put(id).putInt(image.getWidth()).putInt(image.getHeight()).putLong(seq);
            if (!sendHardwareFrame(socket.getFd(), buffer)) return false;
            win.leasedImage = image;
            win.leasedReader = reader;
            win.leasedSequence = seq;
            sendPacket(TYPE_HARDWARE_FRAME, metadata.array());
            if (seq == 1) {
                System.out.println("GUEST_APP_FIRST_FRAME windowId=" + win.windowId
                        + " size=" + image.getWidth() + "x" + image.getHeight() + " transport=hardware");
            }
            return true;
        }
    }

    private void releaseHardwareFrame(JSONObject request) {
        AppWindow win = windows.get(request.optString("windowId"));
        if (win == null) return;
        synchronized (win) {
            if (win.leasedImage == null || win.leasedSequence != request.optLong("seq")) return;
            closeHardwareLease(win);
            win.hardwareFrames = !request.optBoolean("failed");
        }
        if (request.optBoolean("failed")) {
            resizeWindowInternal(win, win.width, win.height, win.densityDpi, true);
        } else {
            imageHandler.post(() -> captureFrame(win, win.imageReader));
        }
    }

    private void closeHardwareLease(AppWindow win) {
        if (win.leasedImage == null) return;
        win.leasedImage.close();
        win.leasedImage = null;
        if (win.leasedReader != win.imageReader) win.leasedReader.close();
        win.leasedReader = null;
    }

    private void handleResizeWindow(JSONObject req) {
        String windowId = req.optString("windowId", "");
        AppWindow win = windows.get(windowId);
        if (win == null || win.closed.get()) return;
        int[] metrics = fitDisplay(req.optInt("width"), req.optInt("height"), req.optInt("densityDpi"),
                win.width, win.height, win.densityDpi);
        resizeWindowInternal(win, metrics[0], metrics[1], metrics[2], req.optBoolean("refresh"));
    }

    private void resizeWindowInternal(AppWindow win, int width, int height, int dpi, boolean refresh) {
        if (!refresh && win.width == width && win.height == height && win.densityDpi == dpi) {
            return;
        }
        ImageReader oldReader = win.imageReader;
        ImageReader newReader = createReaderForWindow(win, width, height);
        try {
            win.width = width;
            win.height = height;
            win.densityDpi = dpi;
            win.imageReader = newReader;
            if (win.guestAppDisplay) {
                guestDisplayCall("resize", win.windowId,
                        displayRequest(width, height, dpi, newReader.getSurface()));
            } else {
                win.virtualDisplay.setSurface(newReader.getSurface());
                win.virtualDisplay.resize(width, height, dpi);
            }
            if (oldReader != null) {
                synchronized (win) {
                    if (oldReader != win.leasedReader) oldReader.close();
                }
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

    private int queryWindowTask(AppWindow win) throws ReflectiveOperationException {
        List<?> tasks;
        try {
            Method getTasks = activityTaskManager.getClass().getMethod("getTasks",
                    int.class, boolean.class, boolean.class, int.class);
            tasks = (List<?>) getTasks.invoke(activityTaskManager, Integer.MAX_VALUE, false, false, win.displayId);
        } catch (NoSuchMethodException unsupported) {
            tasks = context.getSystemService(ActivityManager.class).getRunningTasks(Integer.MAX_VALUE);
        }
        for (Object info : tasks) {
            int displayId = info.getClass().getField("displayId").getInt(info);
            int taskId = info.getClass().getField("taskId").getInt(info);
            if (displayId == win.displayId && taskId > 0 && (win.taskId <= 0 || win.taskId == taskId)) {
                return taskId;
            }
        }
        return -1;
    }

    private void rememberWindowTask(AppWindow win) {
        try {
            win.taskId = queryWindowTask(win);
        } catch (ReflectiveOperationException | RuntimeException e) {
            System.err.println("GUEST_APP_TASK_QUERY_ERR=" + e);
        }
    }

    private synchronized void checkWindowTasks() {
        for (AppWindow win : windows.values()) {
            try {
                int taskId = queryWindowTask(win);
                if (taskId > 0) {
                    win.taskId = taskId;
                    win.missingTaskChecks = 0;
                } else if (++win.missingTaskChecks >= 3) {
                    handleCloseWindow(win.windowId, true);
                }
            } catch (ReflectiveOperationException | RuntimeException e) {
                // A failed lookup gives no evidence that the task closed.
                win.missingTaskChecks = 0;
            }
        }
    }

    private synchronized void closeRemovedTask(int taskId) {
        if (taskId <= 0) return;
        for (AppWindow win : windows.values()) {
            if (win.taskId == taskId) {
                System.out.println("GUEST_APP_TASK_REMOVED taskId=" + taskId + " windowId=" + win.windowId);
                handleCloseWindow(win.windowId, true);
                return;
            }
        }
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
        if (notifyHost) {
            try {
                JSONObject resp = new JSONObject();
                resp.put("op", "window_closed");
                resp.put("windowId", windowId);
                sendJson(resp);
            } catch (JSONException ignored) {
            }
        }
        cancelTouchForWindow(win);

        if (activityTaskManager != null && removeTaskMethod != null) {
            try {
                int taskId = queryWindowTask(win);
                if (taskId > 0) {
                    removeTaskMethod.invoke(activityTaskManager, taskId);
                }
            } catch (ReflectiveOperationException | RuntimeException e) {
                System.err.println("GUEST_APP_TASK_REMOVE_ERR=" + e);
            }
        }
        releaseGuestDisplay(win);
        if (win.virtualDisplay != null) {
            try { win.virtualDisplay.release(); } catch (Throwable ignored) {}
        }
        if (win.imageReader != null) {
            synchronized (win) {
                closeHardwareLease(win);
                try { win.imageReader.close(); } catch (Throwable ignored) {}
            }
        }
        if (win.screenWakeLock != null && win.screenWakeLock.isHeld()) {
            win.screenWakeLock.release();
        }

    }

    private synchronized void cleanupAllWindows() {
        List<String> ids = new ArrayList<>(windows.keySet());
        for (String id : ids) {
            handleCloseWindow(id, false);
        }
    }
}
