package alyac.android.ssalsurface

import android.Manifest
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.ServiceConnection
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.Typeface
import android.hardware.display.DisplayManager
import android.os.Bundle
import android.os.FileObserver
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.PowerManager
import android.os.SystemClock
import android.os.Looper
import android.util.Log
import android.view.Choreographer
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.WindowInsets
import android.view.WindowManager
import android.widget.TextView
import androidx.activity.enableEdgeToEdge
import androidx.appcompat.app.AppCompatActivity
import androidx.core.view.isVisible
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import java.io.File
import java.io.IOException
import kotlin.math.roundToInt

private const val TOUCH_LATENCY_TAG = "SsalTouchLatency"
private const val FRAME_LATENCY_TAG = "SsalFrameLatency"

class MainActivity : AppCompatActivity(), SurfaceHolder.Callback {
    private var microphoneBound = false
    private val microphoneConnection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName, service: IBinder) = Unit
        override fun onServiceDisconnected(name: ComponentName) = Unit
        override fun onBindingDied(name: ComponentName) = disableMicrophone()
        override fun onNullBinding(name: ComponentName) = disableMicrophone()
    }
    private lateinit var surfaceHolder: SurfaceHolder
    private lateinit var displayStatusOverlay: View
    private lateinit var displayStatusLabel: TextView
    private var lastDisplayState: NativePresenter.DisplayState? = null
    private var frame: Bitmap? = null
    private val paint = Paint().apply { isFilterBitmap = false }
    private val bootBgColor = Color.rgb(0x14, 0x14, 0x16)
    private val bootTitlePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(0xB8, 0xBC, 0xC4)
        textSize = 48f
        textAlign = Paint.Align.CENTER
        typeface = Typeface.create(Typeface.SANS_SERIF, Typeface.NORMAL)
    }
    private val bootSubPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(0x74, 0x78, 0x80)
        textSize = 28f
        textAlign = Paint.Align.CENTER
        typeface = Typeface.create(Typeface.SANS_SERIF, Typeface.NORMAL)
    }
    private val destination = Rect()
    private var resumed = false
    private var surfaceReady = false
    private var inbox: File? = null
    private var nativePresenter: NativePresenter? = null
    private var receiver: HandlerThread? = null
    @Volatile private var observer: FileObserver? = null
    @Volatile private var canvasReady = false
    private var canvasWorker: Handler? = null
    private val touchIds = IntArray(10)
    private val touchXs = FloatArray(10)
    private val touchYs = FloatArray(10)
    private val touchPressures = FloatArray(10)
    private var activeTouch = false
    private var lastTouchDownTime = 0L
    private var measureTouch = false
    private var measureTap = false
    private val vsyncHandler = Handler(Looper.getMainLooper())
    private val vsyncCallback: Choreographer.VsyncCallback = Choreographer.VsyncCallback { frame ->
        if (resumed) {
            updateDisplayStatus()
            reportDisplay(frame.preferredFrameTimeline.expectedPresentationTimeNanos)
            vsyncHandler.postDelayed(sampleVsync, 500L)
        }
    }
    private val sampleVsync: Runnable = Runnable {
        Choreographer.getInstance().postVsyncCallback(vsyncCallback)
    }
    private val displayListener = object : DisplayManager.DisplayListener {
        override fun onDisplayAdded(displayId: Int) {}
        override fun onDisplayRemoved(displayId: Int) {}
        override fun onDisplayChanged(displayId: Int) {
            if (display?.displayId == displayId) reportDisplay()
        }
    }

    private fun reportDisplay(expectedPresentNs: Long = 0L) {
        val mode = display?.mode ?: return
        nativePresenter?.setDisplayInfo(
            mode.physicalWidth,
            mode.physicalHeight,
            (mode.refreshRate * 1000).roundToInt(),
            expectedPresentNs,
        )
    }

    private fun updateDisplayStatus() {
        val state = nativePresenter?.displayState() ?: return
        if (state == lastDisplayState) return
        lastDisplayState = state
        updateMicrophone()
        val waking = state == NativePresenter.DisplayState.WAKING
        displayStatusLabel.isVisible = state == NativePresenter.DisplayState.DISCONNECTED
        displayStatusOverlay.foreground = if (waking) getDrawable(R.drawable.ic_presenter_power) else null
        displayStatusOverlay.contentDescription = if (waking) getString(R.string.presenter_waking) else null
        displayStatusOverlay.isClickable = waking
        displayStatusOverlay.isFocusable = waking
        displayStatusOverlay.isVisible = state != NativePresenter.DisplayState.SHOWING
    }

    private fun wakeDisplay() {
        val presenter = nativePresenter ?: return
        presenter.requestFrame()
        presenter.sendKey(KeyEvent.KEYCODE_WAKEUP, SystemClock.uptimeMillis())
        updateDisplayStatus()
        updateMicrophone()
    }

    private val screenReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            when (intent?.action) {
                Intent.ACTION_SCREEN_OFF -> {
                    disableMicrophone()
                    nativePresenter?.sendKey(KeyEvent.KEYCODE_SLEEP, SystemClock.uptimeMillis())
                }
                Intent.ACTION_SCREEN_ON -> {
                    if (resumed) wakeDisplay()
                }
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        measureTap = Log.isLoggable(FRAME_LATENCY_TAG, Log.DEBUG)
        if (measureTap) window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        enableEdgeToEdge()
        setContentView(R.layout.activity_main)
        val content = findViewById<View>(R.id.main)
        content.setOnApplyWindowInsetsListener { view, insets ->
            view.updateBackGestureExclusion(insets)
            view.onApplyWindowInsets(insets)
        }
        content.addOnLayoutChangeListener { view, _, _, _, _, _, _, _, _ ->
            view.updateBackGestureExclusion(view.rootWindowInsets)
        }
        displayStatusOverlay = findViewById(R.id.presenter_status)
        displayStatusOverlay.setOnClickListener { wakeDisplay() }
        displayStatusLabel = findViewById(R.id.presenter_status_label)
        hideSystemBars()
        val surfaceView = findViewById<SurfaceView>(R.id.presenter_surface)
        surfaceView.setOnTouchListener { _, event -> handleTouch(event) }
        surfaceHolder = surfaceView.holder
        surfaceHolder.addCallback(this)
        val screenFilter = IntentFilter().apply {
            addAction(Intent.ACTION_SCREEN_OFF)
            addAction(Intent.ACTION_SCREEN_ON)
        }
        registerReceiver(screenReceiver, screenFilter)
        val session = intent.getStringExtra("presenter_session")
        if (applicationInfo.flags and android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE != 0 &&
            session != null && session.matches(Regex("[0-9a-f]{32}"))
        ) {
            inbox = File(cacheDir, "ssal-frame-$session")
        } else {
            val socketExtra = intent.getStringExtra("presenter_socket")
            if (socketExtra != "none") {
                val address = socketExtra?.takeIf { it.isNotEmpty() }
                    ?: File(cacheDir, "ssal-presenter.sock").absolutePath
                nativePresenter = NativePresenter(address)
                getSystemService(DisplayManager::class.java)
                    .registerDisplayListener(displayListener, Handler(Looper.getMainLooper()))
            }
        }
        if (nativePresenter == null) {
            val thread = HandlerThread("SsalFrameReceiver").also { it.start() }
            receiver = thread
            canvasWorker = Handler(thread.looper)
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) {
            hideSystemBars()
        }
    }

    private fun hideSystemBars() {
        WindowCompat.setDecorFitsSystemWindows(window, false)
        val controller = WindowCompat.getInsetsController(window, window.decorView)
        controller.systemBarsBehavior =
            WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        controller.hide(WindowInsetsCompat.Type.systemBars())
    }

    private fun View.updateBackGestureExclusion(insets: WindowInsets?) {
        val edges = insets?.getInsetsIgnoringVisibility(WindowInsets.Type.systemGestures()) ?: return
        if (width == 0 || height == 0) return
        systemGestureExclusionRects = buildList {
            if (edges.left > 0) add(Rect(0, 0, edges.left.coerceAtMost(width), height))
            if (edges.right > 0) add(Rect((width - edges.right).coerceAtLeast(0), 0, width, height))
        }
    }

    override fun onResume() {
        super.onResume()
        resumed = true
        hideSystemBars()
        inbox?.let(::watchFrames)
        reportDisplay()
        if (nativePresenter != null) sampleVsync.run()
        wakeDisplay()
        updateCanvas()
    }

    override fun onPause() {
        disableMicrophone()
        cancelActiveTouch()
        resumed = false
        vsyncHandler.removeCallbacks(sampleVsync)
        Choreographer.getInstance().removeVsyncCallback(vsyncCallback)
        nativePresenter?.sendKey(KeyEvent.KEYCODE_SLEEP, SystemClock.uptimeMillis())
        canvasReady = false
        observer?.stopWatching()
        observer = null
        Log.i("SsalPresenter", "Activity paused")
        super.onPause()
    }

    private fun updateMicrophone() {
        val shouldBind = resumed && surfaceReady &&
            lastDisplayState == NativePresenter.DisplayState.SHOWING &&
            getSystemService(PowerManager::class.java).isInteractive &&
            checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
        if (!shouldBind) {
            disableMicrophone()
        } else if (!microphoneBound) {
            microphoneBound = bindService(
                Intent(this, MicrophoneService::class.java), microphoneConnection, BIND_AUTO_CREATE,
            )
        }
    }

    private fun disableMicrophone() {
        if (!microphoneBound) return
        microphoneBound = false
        unbindService(microphoneConnection)
    }

    override fun onDestroy() {
        unregisterReceiver(screenReceiver)
        surfaceHolder.removeCallback(this)
        val closing = nativePresenter
        nativePresenter = null
        if (closing != null) {
            getSystemService(DisplayManager::class.java).unregisterDisplayListener(displayListener)
            if (surfaceReady) closing.setSurface(null, 0, 0)
            Thread { closing.close() }.start()
        }
        canvasReady = false
        canvasWorker?.post {
            frame?.recycle()
            frame = null
        }
        receiver?.quitSafely()
        super.onDestroy()
    }

    override fun surfaceCreated(holder: SurfaceHolder) {
        Log.i("SsalPresenter", "Surface created")
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        surfaceReady = width > 0 && height > 0
        Log.i("SsalPresenter", "Surface changed: ${width}x${height}")
        if (surfaceReady) {
            reportDisplay()
            nativePresenter?.setSurface(holder.surface, width, height)
        }
        updateMicrophone()
        updateCanvas()
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        cancelActiveTouch()
        surfaceReady = false
        disableMicrophone()
        canvasReady = false
        nativePresenter?.setSurface(null, 0, 0)
        Log.i("SsalPresenter", "Surface destroyed")
    }

    private fun watchFrames(file: File) {
        val worker = canvasWorker ?: return
        val watcher = object : FileObserver(cacheDir, MOVED_TO) {
            override fun onEvent(event: Int, path: String?) {
                if (path == file.name) worker.post(::readFrame)
            }

            fun readFrame() {
                val record = try {
                    file.inputStream().use { it.readNBytes(73) }
                } catch (_: java.io.FileNotFoundException) {
                    return
                } catch (error: IOException) {
                    Log.w("SsalPresenter", "Frame read failed", error)
                    return
                }
                val pixels = decodeFrame(record)
                if (pixels == null) {
                    Log.w("SsalPresenter", "Rejected SSAL frame, size=${record.size}")
                    return
                }
                if (observer !== this) return
                val bitmap = frame ?: Bitmap.createBitmap(4, 4, Bitmap.Config.ARGB_8888).also {
                    frame = it
                }
                bitmap.setPixels(pixels, 0, 4, 0, 0, 4, 4)
                val red = pixels.count { it == Color.RED }
                Log.i("SsalPresenter", "Received SSAL 72 bytes, 4x4 RGBA8 stride=16 RED=$red/16")
                present()
            }
        }
        observer = watcher
        watcher.startWatching()
        worker.post(watcher::readFrame)
    }

    private fun updateCanvas() {
        val worker = canvasWorker ?: return
        canvasReady = resumed && surfaceReady
        if (canvasReady) worker.post(::present)
    }

    private fun present() {
        if (!canvasReady) return
        val canvas = surfaceHolder.lockCanvas() ?: return
        try {
            destination.set(0, 0, canvas.width, canvas.height)
            val bitmap = frame
            if (bitmap != null) {
                canvas.drawBitmap(bitmap, null, destination, paint)
            } else {
                canvas.drawColor(bootBgColor)
                val cx = canvas.width / 2f
                val cy = canvas.height / 2f
                canvas.drawText("Guest OS 부팅 중...", cx, cy - 12f, bootTitlePaint)
                canvas.drawText("Surface 출력 대기 중", cx, cy + 36f, bootSubPaint)
            }
        } finally {
            surfaceHolder.unlockCanvasAndPost(canvas)
        }
        if (frame != null) {
            val source = if (inbox == null) "local" else "bridge"
            Log.i("SsalPresenter", "Posted $source 4x4 frame")
        }
    }

    private fun handleTouch(event: MotionEvent): Boolean {
        val masked = event.actionMasked
        val tapNs = if (measureTap && masked == MotionEvent.ACTION_DOWN) System.nanoTime() else 0L
        if (masked == MotionEvent.ACTION_DOWN) {
            measureTouch = Log.isLoggable(TOUCH_LATENCY_TAG, Log.DEBUG)
        }
        val receivedNs = if (measureTouch && masked == MotionEvent.ACTION_MOVE) {
            SystemClock.elapsedRealtimeNanos()
        } else {
            0L
        }
        val presenter = nativePresenter ?: return false
        if (!resumed || !surfaceReady) return false
        val count = event.pointerCount.coerceAtMost(touchIds.size)
        if (count <= 0) return false
        for (i in 0 until count) {
            touchIds[i] = event.getPointerId(i)
            touchXs[i] = event.getX(i)
            touchYs[i] = event.getY(i)
            touchPressures[i] = event.getPressure(i)
        }
        activeTouch = masked != MotionEvent.ACTION_UP && masked != MotionEvent.ACTION_CANCEL
        lastTouchDownTime = event.downTime
        presenter.sendTouch(
            event.action,
            count,
            event.downTime,
            event.eventTime,
            touchIds,
            touchXs,
            touchYs,
            touchPressures,
        )
        if (receivedNs != 0L) {
            Log.d(TOUCH_LATENCY_TAG, "host ${event.downTime} ${event.eventTime} $receivedNs")
        }
        if (tapNs != 0L) Log.d(FRAME_LATENCY_TAG, "hostTap $tapNs")
        return true
    }

    private fun cancelActiveTouch() {
        if (!activeTouch) return
        activeTouch = false
        val presenter = nativePresenter ?: return
        val now = SystemClock.uptimeMillis()
        presenter.sendTouch(
            MotionEvent.ACTION_CANCEL,
            1,
            lastTouchDownTime,
            now,
            touchIds,
            touchXs,
            touchYs,
            touchPressures,
        )
    }
}
