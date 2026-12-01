package dev.ssal.notification;

import android.app.Notification;
import android.content.ComponentName;
import android.content.Context;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageManager;
import android.net.LocalSocket;
import android.net.LocalSocketAddress;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Looper;
import android.service.notification.NotificationListenerService;
import android.service.notification.StatusBarNotification;

import org.json.JSONException;
import org.json.JSONObject;

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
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

    private final Context context;
    private final Map<String, String> appLabels = new HashMap<>();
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
                BufferedWriter out = new BufferedWriter(
                        new OutputStreamWriter(socket.getOutputStream(), StandardCharsets.UTF_8)
                );
                queue.clear();
                List<String> snapshot;
                synchronized (activePosts) {
                    snapshot = new ArrayList<>(activePosts.values());
                }
                for (String line : snapshot) {
                    out.write(line);
                    out.write('\n');
                }
                out.flush();
                while (true) {
                    String next = queue.take();
                    out.write(next);
                    out.write('\n');
                    while ((next = queue.poll()) != null) {
                        out.write(next);
                        out.write('\n');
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
            return obj.toString();
        } catch (JSONException e) {
            return null;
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
