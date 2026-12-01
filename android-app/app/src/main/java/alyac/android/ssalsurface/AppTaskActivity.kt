package alyac.android.ssalsurface

import android.app.ActivityManager
import android.content.Intent
import android.graphics.drawable.Icon
import android.os.Build
import android.os.Bundle
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.widget.Button
import android.widget.TextView
import androidx.activity.OnBackPressedCallback
import androidx.activity.enableEdgeToEdge
import androidx.appcompat.app.AppCompatActivity
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.isVisible
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch

class AppTaskActivity : AppCompatActivity(), SurfaceHolder.Callback {
    private lateinit var surfaceView: SurfaceView
    private lateinit var overlayView: View
    private lateinit var statusLabel: TextView
    private lateinit var actionsRow: View
    private lateinit var workspaceButton: Button
    private lateinit var closeButton: Button

    private var windowId: String = ""
    private var expectedSessionId: String = ""
    private var appLabel: String = ""
    private var hasWindowFocus = false
    private var surfaceWidth = 0
    private var surfaceHeight = 0

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContentView(R.layout.activity_app_task)
        showSystemBars()

        windowId = intent.getStringExtra(EXTRA_WINDOW_ID).orEmpty()
        expectedSessionId = intent.getStringExtra(EXTRA_SESSION_ID).orEmpty()
        appLabel = intent.getStringExtra(EXTRA_APP_LABEL).orEmpty().ifEmpty {
            intent.getStringExtra(EXTRA_PACKAGE_NAME).orEmpty()
        }

        if (windowId.isEmpty() || expectedSessionId.isEmpty()) {
            finishAndRemoveTask()
            return
        }

        val packageName = intent.getStringExtra(EXTRA_PACKAGE_NAME).orEmpty()
        val className = intent.getStringExtra(EXTRA_CLASS_NAME).orEmpty()
        val userId = intent.getIntExtra(EXTRA_USER_ID, 0)
        val versionCode = intent.getLongExtra(EXTRA_VERSION_CODE, 0L)

        title = appLabel
        updateTaskDescription(packageName, className, userId, versionCode)

        surfaceView = findViewById(R.id.app_task_surface)
        overlayView = findViewById(R.id.app_task_overlay)
        statusLabel = findViewById(R.id.app_task_status_label)
        actionsRow = findViewById(R.id.app_task_actions)
        workspaceButton = findViewById(R.id.app_task_workspace_button)
        closeButton = findViewById(R.id.app_task_close_button)

        workspaceButton.setOnClickListener {
            startActivity(Intent(this, SurfaceActivity::class.java))
        }
        closeButton.setOnClickListener {
            AppTaskRegistry.closeWindow(windowId)
            finishAndRemoveTask()
        }

        surfaceView.holder.addCallback(this)
        surfaceView.setOnTouchListener { view, event ->
            if (!hasWindowFocus) {
                if (event.actionMasked == MotionEvent.ACTION_DOWN) {
                    AppTaskRegistry.cancelTouch(windowId)
                }
                return@setOnTouchListener false
            }
            AppTaskRegistry.sendTouch(windowId, event, view.width, view.height)
            true
        }

        onBackPressedDispatcher.addCallback(
            this,
            object : OnBackPressedCallback(true) {
                override fun handleOnBackPressed() {
                    val state = AppTaskRegistry.openWindows.value[windowId]
                    if (state != null && state.status == AppWindowStatus.OPEN) {
                        AppTaskRegistry.sendBackKey(windowId)
                    } else {
                        AppTaskRegistry.closeWindow(windowId)
                        finishAndRemoveTask()
                    }
                }
            },
        )

        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                launch {
                    AppTaskRegistry.iconsVersion.collect {
                        updateTaskDescription(packageName, className, userId, versionCode)
                    }
                }
                combine(AppTaskRegistry.sessionId, AppTaskRegistry.openWindows) { sessionId, windows ->
                    sessionId to windows[windowId]
                }.collect { (sessionId, state) ->
                    if (sessionId == null || sessionId != expectedSessionId) {
                        finishAndRemoveTask()
                        return@collect
                    }
                    if (state == null) {
                        finishAndRemoveTask()
                        return@collect
                    }
                    when (state.status) {
                        AppWindowStatus.OPENING -> {
                            overlayView.isVisible = true
                            statusLabel.text = getString(R.string.app_task_opening)
                            actionsRow.isVisible = false
                        }
                        AppWindowStatus.OPEN -> {
                            overlayView.isVisible = false
                        }
                        AppWindowStatus.LOCKED -> {
                            overlayView.isVisible = true
                            statusLabel.text = getString(R.string.app_task_guest_locked)
                            workspaceButton.text = getString(R.string.app_task_unlock_in_workspace)
                            actionsRow.isVisible = true
                        }
                        AppWindowStatus.CDM_PENDING -> {
                            overlayView.isVisible = true
                            statusLabel.text = getString(R.string.app_task_cdm_pending)
                            workspaceButton.text = getString(R.string.app_task_open_workspace)
                            actionsRow.isVisible = true
                        }
                        AppWindowStatus.ERROR -> {
                            overlayView.isVisible = true
                            statusLabel.text = state.error ?: getString(R.string.app_task_error_generic)
                            workspaceButton.text = getString(R.string.app_task_open_workspace)
                            actionsRow.isVisible = true
                        }
                        AppWindowStatus.CLOSED -> {
                            finishAndRemoveTask()
                        }
                    }
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        val state = if (windowId.isNotEmpty()) AppTaskRegistry.openWindows.value[windowId] else null
        if ((state?.status == AppWindowStatus.LOCKED || state?.status == AppWindowStatus.CDM_PENDING) &&
            surfaceWidth > 0 && surfaceHeight > 0
        ) {
            AppTaskRegistry.retryOpenWindow(windowId, resources.displayMetrics.densityDpi)
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        hasWindowFocus = hasFocus
        if (!hasFocus && windowId.isNotEmpty()) {
            AppTaskRegistry.cancelTouch(windowId)
        }
    }

    override fun surfaceCreated(holder: SurfaceHolder) {
        // Wait for surfaceChanged to get concrete dimensions
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        surfaceWidth = width
        surfaceHeight = height
        if (width > 0 && height > 0 && windowId.isNotEmpty()) {
            AppTaskRegistry.attachSurface(
                windowId = windowId,
                holder = holder,
                width = width,
                height = height,
                densityDpi = resources.displayMetrics.densityDpi,
            )
        }
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        if (windowId.isNotEmpty()) {
            AppTaskRegistry.detachSurface(windowId, holder)
        }
    }

    override fun onDestroy() {
        if (isFinishing && windowId.isNotEmpty()) {
            AppTaskRegistry.closeWindow(windowId)
        }
        super.onDestroy()
    }

    private fun showSystemBars() {
        val root = findViewById<View>(R.id.app_task_root)
        val systemBars = WindowInsetsCompat.Type.systemBars()
        ViewCompat.setOnApplyWindowInsetsListener(root) { view, insets ->
            val safeArea = insets.getInsetsIgnoringVisibility(systemBars or WindowInsetsCompat.Type.displayCutout())
            val gestureArea = insets.getInsets(WindowInsetsCompat.Type.mandatorySystemGestures())
            view.setPadding(safeArea.left, safeArea.top, safeArea.right, maxOf(safeArea.bottom, gestureArea.bottom))
            insets
        }
        window.isNavigationBarContrastEnforced = false
        val controller = WindowCompat.getInsetsController(window, window.decorView)
        controller.isAppearanceLightStatusBars = false
        controller.isAppearanceLightNavigationBars = false
        controller.show(systemBars)
        ViewCompat.requestApplyInsets(root)
    }

    @Suppress("DEPRECATION")
    private fun updateTaskDescription(packageName: String, className: String, userId: Int, versionCode: Long) {
        val iconBitmap = GuestAppIconCache.getBitmap(this, packageName, className, userId, versionCode)
        val description = if (iconBitmap == null) {
            ActivityManager.TaskDescription.Builder().setLabel(appLabel).build()
        } else if (Build.VERSION.SDK_INT >= 37) {
            ActivityManager.TaskDescription.Builder()
                .setLabel(appLabel)
                .setIcon(Icon.createWithBitmap(iconBitmap))
                .build()
        } else {
            ActivityManager.TaskDescription(appLabel, iconBitmap)
        }
        setTaskDescription(description)
    }

    companion object {
        const val EXTRA_WINDOW_ID = "ssal_window_id"
        const val EXTRA_SESSION_ID = "ssal_session_id"
        const val EXTRA_PACKAGE_NAME = "ssal_package_name"
        const val EXTRA_CLASS_NAME = "ssal_class_name"
        const val EXTRA_APP_LABEL = "ssal_app_label"
        const val EXTRA_USER_ID = "ssal_user_id"
        const val EXTRA_VERSION_CODE = "ssal_version_code"
    }
}
