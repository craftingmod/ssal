package dev.ssal.notification;

import android.app.Notification;
import android.content.ComponentName;
import android.content.Context;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.drawable.BitmapDrawable;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.Icon;
import android.net.LocalSocket;
import android.net.LocalSocketAddress;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Looper;
import android.service.notification.NotificationListenerService;
import android.service.notification.StatusBarNotification;
import android.util.Base64;

import org.json.JSONException;
import org.json.JSONObject;

import java.io.BufferedWriter;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;

/**
 * Runs in the Guest OS as system UID (1000), registers a system NotificationListenerService,
 * and streams posted/removed notifications as newline-delimited JSON to /run/ssal/notification.sock.
 */
public final class NotificationAgent {
    private static final String SOCKET_PATH = "/run/ssal/notification.sock";
    private static final int USER_ALL = -1;
    private static final int MAX_SERVICE_WAIT_ATTEMPTS = 240;
    private static final long SERVICE_WAIT_MS = 500L;
    private static final long RECONNECT_DELAY_MS = 1000L;
    private static final int MAX_ACTIVE_CACHE = 128;
    private static final int MAX_ICON_CACHE = 64;
    private static final int SMALL_ICON_MAX_PX = 96;
    private static final int LARGE_ICON_MAX_PX = 192;
    private static final int MAX_ICON_BYTES = 32 * 1024;

    private final Context context;
    private final Map<String, String> appLabels = new HashMap<>();
    private final Map<String, String> iconCache = new LinkedHashMap<String, String>(16, 0.75f, true) {
        @Override
        protected boolean removeEldestEntry(Map.Entry<String, String> eldest) {
            return size() > MAX_ICON_CACHE;
        }
    };
    private final Map<String, String> activePosts = new LinkedHashMap<>();
    private final BlockingQueue<String> queue = new LinkedBlockingQueue<>();

    private NotificationAgent(Context context) {
        this.context = context;
    }

    public static void main(String[] args) {
        Looper.prepareMainLooper();
        try {
            waitForNotificationService();
            Context systemContext = createSystemContext();
            NotificationAgent agent = new NotificationAgent(systemContext);
            agent.startWriterThread();
            agent.registerListener();
            System.out.println("GUEST_NOTIFICATION_AGENT=READY");
            Looper.loop();
        } catch (Throwable t) {
            System.err.println("GUEST_NOTIFICATION_AGENT_ERR=" + t);
            t.printStackTrace(System.err);
            System.exit(1);
        }
    }

    private static void waitForNotificationService() throws Exception {
        Class<?> smClass = Class.forName("android.os.ServiceManager");
        Method getService = smClass.getMethod("getService", String.class);
        for (int i = 0; i < MAX_SERVICE_WAIT_ATTEMPTS; i++) {
            IBinder binder = (IBinder) getService.invoke(null, Context.NOTIFICATION_SERVICE);
            if (binder != null) {
                return;
            }
            Thread.sleep(SERVICE_WAIT_MS);
        }
        throw new IllegalStateException("Timed out waiting for notification binder service");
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

    private void registerListener() throws Exception {
        GuestNotificationListener listener = new GuestNotificationListener(this);
        Method register = NotificationListenerService.class.getMethod(
                "registerAsSystemService",
                Context.class,
                ComponentName.class,
                int.class
        );
        ComponentName component = new ComponentName("android", GuestNotificationListener.class.getName());
        Exception lastError = null;
        for (int i = 0; i < 20; i++) {
            try {
                register.invoke(listener, context, component, USER_ALL);
                return;
            } catch (Exception e) {
                lastError = e;
                Thread.sleep(500L);
            }
        }
        throw lastError != null ? lastError : new IllegalStateException("Failed to register listener");
    }

    private void startWriterThread() {
        Thread writer = new Thread(this::runWriterLoop, "ssal-notif-writer");
        writer.setDaemon(true);
        writer.start();
    }

    private void runWriterLoop() {
        while (true) {
            try (LocalSocket socket = new LocalSocket()) {
                socket.connect(new LocalSocketAddress(SOCKET_PATH, LocalSocketAddress.Namespace.FILESYSTEM));
                System.out.println("GUEST_NOTIFICATION_SOCKET=CONNECTED");
                BufferedWriter out = new BufferedWriter(
                        new OutputStreamWriter(socket.getOutputStream(), StandardCharsets.UTF_8)
                );
                queue.clear();
                Set<String> sentIcons = new HashSet<>();
                List<String> snapshot;
                synchronized (activePosts) {
                    snapshot = new ArrayList<>(activePosts.values());
                }
                for (String line : snapshot) {
                    writeEventWithIcons(out, line, sentIcons);
                }
                out.flush();
                while (true) {
                    String next = queue.take();
                    writeEventWithIcons(out, next, sentIcons);
                    while ((next = queue.poll()) != null) {
                        writeEventWithIcons(out, next, sentIcons);
                    }
                    out.flush();
                }
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                return;
            } catch (IOException e) {
                try {
                    Thread.sleep(RECONNECT_DELAY_MS);
                } catch (InterruptedException ie) {
                    Thread.currentThread().interrupt();
                    return;
                }
            }
        }
    }

    void handlePosted(StatusBarNotification sbn) {
        if (sbn == null) return;
        String key = sbn.getKey();
        if (key == null || key.isEmpty()) return;

        String line = buildPostJson(sbn, key);
        if (line == null) {
            Notification notification = sbn.getNotification();
            System.out.println("GUEST_NOTIFICATION=FILTERED flags="
                    + (notification == null ? -1 : notification.flags)
                    + " ongoing=" + sbn.isOngoing());
            handleRemoved(sbn);
            return;
        }
        synchronized (activePosts) {
            if (activePosts.size() >= MAX_ACTIVE_CACHE && !activePosts.containsKey(key)) {
                String oldestKey = activePosts.keySet().iterator().next();
                activePosts.remove(oldestKey);
            }
            activePosts.put(key, line);
        }
        queue.offer(line);
        System.out.println("GUEST_NOTIFICATION=QUEUED");
    }

    void handleRemoved(StatusBarNotification sbn) {
        if (sbn == null) return;
        String key = sbn.getKey();
        if (key == null || key.isEmpty()) return;

        synchronized (activePosts) {
            activePosts.remove(key);
        }
        try {
            JSONObject obj = new JSONObject();
            obj.put("type", "remove");
            obj.put("key", key);
            queue.offer(obj.toString());
        } catch (JSONException ignored) {
        }
    }

    private String buildPostJson(StatusBarNotification sbn, String key) {
        Notification notification = sbn.getNotification();
        if (notification == null) return null;

        int flags = notification.flags;
        if (sbn.isOngoing()
                || (flags & Notification.FLAG_ONGOING_EVENT) != 0
                || (flags & Notification.FLAG_FOREGROUND_SERVICE) != 0
                || (flags & Notification.FLAG_GROUP_SUMMARY) != 0) {
            return null;
        }

        Bundle extras = notification.extras;
        String title = firstNonBlank(
                charSeq(extras, Notification.EXTRA_TITLE),
                charSeq(extras, Notification.EXTRA_TITLE_BIG)
        );
        String text = firstNonBlank(
                charSeq(extras, Notification.EXTRA_BIG_TEXT),
                charSeq(extras, Notification.EXTRA_TEXT)
        );
        if (title.isEmpty() && text.isEmpty()) {
            return null;
        }
        String subText = firstNonBlank(
                charSeq(extras, Notification.EXTRA_SUB_TEXT),
                charSeq(extras, Notification.EXTRA_SUMMARY_TEXT)
        );
        String pkg = sbn.getPackageName() != null ? sbn.getPackageName() : "";
        String appName = resolveAppName(pkg);
        String smallIconHash = cacheIcon(loadIconDrawable(notification.getSmallIcon()), SMALL_ICON_MAX_PX, 85);
        Drawable largeDrawable = loadIconDrawable(notification.getLargeIcon());
        if (largeDrawable == null && !pkg.isEmpty()) {
            largeDrawable = loadAppIconDrawable(pkg);
        }
        String largeIconHash = cacheIcon(largeDrawable, LARGE_ICON_MAX_PX, 80);

        try {
            JSONObject obj = new JSONObject();
            obj.put("type", "post");
            obj.put("key", key);
            obj.put("package", pkg);
            obj.put("appName", appName);
            obj.put("title", title);
            obj.put("text", text);
            obj.put("subText", subText);
            obj.put("postTime", sbn.getPostTime());
            if (!smallIconHash.isEmpty()) obj.put("smallIconHash", smallIconHash);
            if (!largeIconHash.isEmpty()) obj.put("largeIconHash", largeIconHash);
            return obj.toString();
        } catch (JSONException e) {
            return null;
        }
    }

    private Drawable loadIconDrawable(Icon icon) {
        if (icon == null) return null;
        try {
            return icon.loadDrawable(context);
        } catch (Throwable ignored) {
            return null;
        }
    }

    private Drawable loadAppIconDrawable(String pkg) {
        try {
            return context.getPackageManager().getApplicationIcon(pkg);
        } catch (Throwable ignored) {
            return null;
        }
    }

    private String cacheIcon(Drawable drawable, int maxPx, int quality) {
        if (drawable == null) return "";
        Bitmap bitmap = null;
        boolean created = false;
        try {
            int width = drawable.getIntrinsicWidth();
            int height = drawable.getIntrinsicHeight();
            if (width <= 0 || height <= 0) {
                width = maxPx;
                height = maxPx;
            }
            float scale = Math.min(1.0f, (float) maxPx / Math.max(width, height));
            int outW = Math.max(1, Math.round(width * scale));
            int outH = Math.max(1, Math.round(height * scale));
            if (drawable instanceof BitmapDrawable) {
                Bitmap src = ((BitmapDrawable) drawable).getBitmap();
                if (src != null && src.getWidth() == outW && src.getHeight() == outH && src.getConfig() == Bitmap.Config.ARGB_8888) {
                    bitmap = src;
                }
            }
            if (bitmap == null) {
                bitmap = Bitmap.createBitmap(outW, outH, Bitmap.Config.ARGB_8888);
                created = true;
                Canvas canvas = new Canvas(bitmap);
                drawable.setBounds(0, 0, outW, outH);
                drawable.draw(canvas);
            }
            ByteArrayOutputStream baos = new ByteArrayOutputStream();
            if (!bitmap.compress(Bitmap.CompressFormat.WEBP_LOSSY, quality, baos)) {
                return "";
            }
            byte[] bytes = baos.toByteArray();
            if (bytes.length == 0 || bytes.length > MAX_ICON_BYTES) {
                return "";
            }
            String hash = shortSha256(bytes);
            String b64 = Base64.encodeToString(bytes, Base64.NO_WRAP);
            synchronized (iconCache) {
                iconCache.put(hash, b64);
            }
            return hash;
        } catch (Throwable ignored) {
            return "";
        } finally {
            if (created && bitmap != null) {
                bitmap.recycle();
            }
        }
    }

    private static String shortSha256(byte[] bytes) {
        try {
            byte[] digest = MessageDigest.getInstance("SHA-256").digest(bytes);
            StringBuilder sb = new StringBuilder(16);
            for (int i = 0; i < 8; i++) {
                sb.append(String.format("%02x", digest[i] & 0xff));
            }
            return sb.toString();
        } catch (Exception e) {
            return Integer.toHexString(java.util.Arrays.hashCode(bytes));
        }
    }

    private void writeEventWithIcons(BufferedWriter out, String line, Set<String> sentIcons) throws IOException {
        try {
            JSONObject obj = new JSONObject(line);
            if ("post".equals(obj.optString("type"))) {
                maybeSendIcon(out, obj.optString("smallIconHash", ""), sentIcons);
                maybeSendIcon(out, obj.optString("largeIconHash", ""), sentIcons);
            }
        } catch (JSONException ignored) {
        }
        out.write(line);
        out.write('\n');
    }

    private void maybeSendIcon(BufferedWriter out, String hash, Set<String> sentIcons) throws IOException {
        if (hash.isEmpty() || sentIcons.contains(hash)) return;
        String base64;
        synchronized (iconCache) {
            base64 = iconCache.get(hash);
        }
        if (base64 == null) return;
        try {
            JSONObject iconObj = new JSONObject();
            iconObj.put("type", "icon");
            iconObj.put("hash", hash);
            iconObj.put("data", base64);
            out.write(iconObj.toString());
            out.write('\n');
            sentIcons.add(hash);
        } catch (JSONException ignored) {
        }
    }

    private String resolveAppName(String pkg) {
        if (pkg.isEmpty()) return "";
        synchronized (appLabels) {
            String cached = appLabels.get(pkg);
            if (cached != null) return cached;
        }
        String label = pkg;
        try {
            PackageManager pm = context.getPackageManager();
            ApplicationInfo info = pm.getApplicationInfo(pkg, 0);
            CharSequence seq = pm.getApplicationLabel(info);
            if (seq != null && seq.length() > 0) {
                label = seq.toString().trim();
            }
        } catch (Throwable ignored) {
        }
        synchronized (appLabels) {
            appLabels.put(pkg, label);
        }
        return label;
    }

    private static String charSeq(Bundle extras, String key) {
        if (extras == null) return "";
        CharSequence seq = extras.getCharSequence(key);
        return seq == null ? "" : seq.toString().trim();
    }

    private static String firstNonBlank(String a, String b) {
        return !a.isEmpty() ? a : b;
    }

    public static final class GuestNotificationListener extends NotificationListenerService {
        private final NotificationAgent agent;

        public GuestNotificationListener(NotificationAgent agent) {
            this.agent = agent;
        }

        @Override
        public void onListenerConnected() {
            try {
                StatusBarNotification[] active = getActiveNotifications();
                System.out.println("GUEST_NOTIFICATION_LISTENER=CONNECTED active="
                        + (active == null ? 0 : active.length));
                if (active != null) {
                    for (StatusBarNotification sbn : active) {
                        agent.handlePosted(sbn);
                    }
                }
            } catch (Throwable t) {
                System.err.println("GUEST_NOTIFICATION_ACTIVE_ERR=" + t);
            }
        }

        @Override
        public void onNotificationPosted(StatusBarNotification sbn) {
            agent.handlePosted(sbn);
        }

        @Override
        public void onNotificationRemoved(StatusBarNotification sbn) {
            agent.handleRemoved(sbn);
        }
    }
}
