package dev.ssal.input;

import android.graphics.Matrix;
import android.net.LocalSocket;
import android.net.LocalSocketAddress;
import android.os.IBinder;
import android.os.SystemClock;
import android.util.Log;
import android.view.Display;
import android.view.InputDevice;
import android.view.InputEvent;
import android.view.KeyEvent;
import android.view.MotionEvent;

import java.io.DataInputStream;
import java.io.IOException;
import java.lang.reflect.Method;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;

/**
 * Persistent Guest input injector reading touch packets from stdin (SOCK_SEQPACKET fd 0)
 * and forwarding them to Guest InputManagerService via IInputManager.injectInputEvent.
 */
public final class InputInjector {
    private static final int TOUCH_MAGIC = 0x53544348; // 'STCH'
    private static final int KEY_MAGIC = 0x534B4559; // 'SKEY'
    private static final int TOUCH_VERSION = 1;
    private static final int HEADER_BYTES = 32;
    private static final int POINTER_BYTES = 16;
    private static final int MAX_POINTERS = 10;
    private static final int INJECT_INPUT_EVENT_MODE_ASYNC = 0;
    private static final String TOUCH_LATENCY_TAG = "SsalTouchLatency";

    private static boolean readPacket(DataInputStream in, byte[] buf, ByteBuffer bb) {
        try {
            in.readFully(buf, 0, HEADER_BYTES);
        } catch (IOException e) {
            System.err.println("GUEST_INPUT_INJECTOR_READ_ERR=" + e.getMessage());
            return false;
        }
        bb.position(0);
        int magic = bb.getInt();
        int version = bb.getInt();
        bb.getInt(); // action
        int arg3 = bb.getInt();
        if (magic == KEY_MAGIC && version == TOUCH_VERSION) {
            return true;
        }
        if (magic != TOUCH_MAGIC || version != TOUCH_VERSION || arg3 <= 0 || arg3 > MAX_POINTERS) {
            System.err.println("GUEST_INPUT_INJECTOR_BAD_HDR magic=" + magic + " count=" + arg3);
            return false;
        }
        try {
            in.readFully(buf, HEADER_BYTES, arg3 * POINTER_BYTES);
        } catch (IOException e) {
            System.err.println("GUEST_INPUT_INJECTOR_READ_ERR=" + e.getMessage());
            return false;
        }
        return true;
    }

    public static void main(String[] args) throws Exception {
        Method getService = Class.forName("android.os.ServiceManager")
                .getMethod("getService", String.class);
        Method asInterface = Class.forName("android.hardware.input.IInputManager$Stub")
                .getMethod("asInterface", IBinder.class);

        Object inputManager = null;
        while (inputManager == null) {
            IBinder binder = (IBinder) getService.invoke(null, "input");
            if (binder != null) {
                inputManager = asInterface.invoke(null, binder);
                if (inputManager != null) {
                    break;
                }
            }
            Thread.sleep(200);
        }

        Method injectInputEvent = inputManager.getClass()
                .getMethod("injectInputEvent", InputEvent.class, int.class);
        Method powerAsInterface = Class.forName("android.os.IPowerManager$Stub")
                .getMethod("asInterface", IBinder.class);
        Object[] powerState = new Object[2]; // [0]: IPowerManager, [1]: isInteractive Method
        Class<?> displayManager = Class.forName("android.hardware.display.DisplayManagerGlobal");
        Method getDisplayManager = displayManager.getMethod("getInstance");
        Method getRealDisplay = displayManager.getMethod("getRealDisplay", int.class);
        Method physicalToLogical = Class.forName("android.util.RotationUtils").getMethod(
                "transformPhysicalToLogicalCoordinates", int.class, int.class, int.class, Matrix.class);

        System.out.println("GUEST_INPUT_INJECTOR_READY=PASS");
        System.out.flush();

        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[MAX_POINTERS];
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[MAX_POINTERS];
        Matrix touchTransform = new Matrix();
        float[] touchPoints = new float[2 * MAX_POINTERS];
        for (int i = 0; i < MAX_POINTERS; i++) {
            props[i] = new MotionEvent.PointerProperties();
            props[i].toolType = MotionEvent.TOOL_TYPE_FINGER;
            coords[i] = new MotionEvent.PointerCoords();
            coords[i].size = 1.0f;
        }

        byte[] buf = new byte[HEADER_BYTES + MAX_POINTERS * POINTER_BYTES];
        ByteBuffer bb = ByteBuffer.wrap(buf).order(ByteOrder.LITTLE_ENDIAN);
        long touchTimeOffsetMs = 0L;
        boolean hasTouchTimeOffset = false;
        long lastTouchEventTime = 0L;
        boolean measureTouch = false;

        try (LocalSocket sock = new LocalSocket(LocalSocket.SOCKET_STREAM)) {
            sock.connect(new LocalSocketAddress(
                    "/dev/socket/ssal-input.sock",
                    LocalSocketAddress.Namespace.FILESYSTEM));
            System.out.println("GUEST_INPUT_INJECTOR_CONNECTED=PASS");
            System.out.flush();
            DataInputStream in = new DataInputStream(sock.getInputStream());
            while (true) {
                if (!readPacket(in, buf, bb)) {
                    break;
                }

                bb.position(0);
                int magic = bb.getInt();
                int version = bb.getInt();
                int action = bb.getInt();
                int arg3 = bb.getInt();
                long downTime = bb.getLong();
                long eventTime = bb.getLong();

                if (magic == KEY_MAGIC && version == TOUCH_VERSION) {
                    KeyEvent keyEv = new KeyEvent(
                            downTime,
                            eventTime,
                            action,
                            arg3,
                            0,
                            0,
                            -1,
                            0,
                            0,
                            InputDevice.SOURCE_KEYBOARD
                    );
                    injectInputEvent.invoke(inputManager, keyEv, INJECT_INPUT_EVENT_MODE_ASYNC);
                    continue;
                }

                int pointerCount = arg3;
                for (int i = 0; i < pointerCount; i++) {
                    props[i].id = bb.getInt();
                    props[i].toolType = MotionEvent.TOOL_TYPE_FINGER;
                    touchPoints[2 * i] = bb.getFloat();
                    touchPoints[2 * i + 1] = bb.getFloat();
                    coords[i].pressure = bb.getFloat();
                }

                int masked = action & MotionEvent.ACTION_MASK;
                if (masked == MotionEvent.ACTION_DOWN) {
                    measureTouch = Log.isLoggable(TOUCH_LATENCY_TAG, Log.DEBUG);
                    if (!isGuestInteractive(getService, powerAsInterface, powerState)) {
                        injectWakeupKey(inputManager, injectInputEvent);
                    }
                }
                if (masked == MotionEvent.ACTION_DOWN || !hasTouchTimeOffset) {
                    // The presenter sends framebuffer pixels. InputManager expects logical coordinates.
                    Object manager = getDisplayManager.invoke(null);
                    Display display = manager == null ? null
                            : (Display) getRealDisplay.invoke(manager, Display.DEFAULT_DISPLAY);
                    if (display != null) {
                        Display.Mode mode = display.getMode();
                        physicalToLogical.invoke(null, display.getRotation(),
                                mode.getPhysicalWidth(), mode.getPhysicalHeight(), touchTransform);
                    } else {
                        touchTransform.reset();
                    }
                    touchTimeOffsetMs = SystemClock.uptimeMillis() - eventTime;
                    hasTouchTimeOffset = true;
                    lastTouchEventTime = downTime + touchTimeOffsetMs;
                }
                touchTransform.mapPoints(touchPoints, 0, touchPoints, 0, pointerCount);
                for (int i = 0; i < pointerCount; i++) {
                    coords[i].x = touchPoints[2 * i];
                    coords[i].y = touchPoints[2 * i + 1];
                }

                long guestDownTime = downTime + touchTimeOffsetMs;
                long guestEventTime = Math.max(eventTime + touchTimeOffsetMs, lastTouchEventTime);
                if (guestDownTime > guestEventTime) {
                    guestDownTime = guestEventTime;
                }
                lastTouchEventTime = guestEventTime;

                if (masked == MotionEvent.ACTION_UP || masked == MotionEvent.ACTION_CANCEL) {
                    hasTouchTimeOffset = false;
                }

                MotionEvent ev = MotionEvent.obtain(
                        guestDownTime,
                        guestEventTime,
                        action,
                        pointerCount,
                        props,
                        coords,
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
                    if (measureTouch && masked == MotionEvent.ACTION_MOVE) {
                        long startNs = SystemClock.elapsedRealtimeNanos();
                        boolean accepted = (boolean) injectInputEvent.invoke(
                                inputManager, ev, INJECT_INPUT_EVENT_MODE_ASYNC);
                        long endNs = SystemClock.elapsedRealtimeNanos();
                        System.err.println("SsalTouchLatency: inject " + downTime + " " + eventTime + " "
                                + guestDownTime + " " + guestEventTime + " " + startNs + " "
                                + endNs + " " + (accepted ? 1 : 0));
                    } else {
                        injectInputEvent.invoke(inputManager, ev, INJECT_INPUT_EVENT_MODE_ASYNC);
                    }
                } finally {
                    ev.recycle();
                }
            }
        }
    }

    private static boolean isGuestInteractive(
            Method getService,
            Method powerAsInterface,
            Object[] powerState
    ) {
        try {
            if (powerState[0] == null) {
                IBinder binder = (IBinder) getService.invoke(null, "power");
                if (binder == null) {
                    return true;
                }
                Object powerManager = powerAsInterface.invoke(null, binder);
                if (powerManager == null) {
                    return true;
                }
                powerState[1] = powerManager.getClass().getMethod("isInteractive");
                powerState[0] = powerManager;
            }
            return Boolean.TRUE.equals(((Method) powerState[1]).invoke(powerState[0]));
        } catch (Exception e) {
            powerState[0] = null;
            powerState[1] = null;
            System.err.println("GUEST_INPUT_INJECTOR_POWER_ERR=" + e.getMessage());
            return true;
        }
    }

    private static void injectWakeupKey(Object inputManager, Method injectInputEvent) {
        try {
            long now = SystemClock.uptimeMillis();
            KeyEvent down = new KeyEvent(
                    now,
                    now,
                    KeyEvent.ACTION_DOWN,
                    KeyEvent.KEYCODE_WAKEUP,
                    0,
                    0,
                    -1,
                    0,
                    0,
                    InputDevice.SOURCE_KEYBOARD
            );
            KeyEvent up = new KeyEvent(
                    now,
                    now,
                    KeyEvent.ACTION_UP,
                    KeyEvent.KEYCODE_WAKEUP,
                    0,
                    0,
                    -1,
                    0,
                    0,
                    InputDevice.SOURCE_KEYBOARD
            );
            injectInputEvent.invoke(inputManager, down, INJECT_INPUT_EVENT_MODE_ASYNC);
            injectInputEvent.invoke(inputManager, up, INJECT_INPUT_EVENT_MODE_ASYNC);
        } catch (Exception e) {
            System.err.println("GUEST_INPUT_INJECTOR_WAKE_ERR=" + e.getMessage());
        }
    }
}
