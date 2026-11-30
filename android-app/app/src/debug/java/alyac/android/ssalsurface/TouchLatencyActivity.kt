package alyac.android.ssalsurface

import android.app.Activity
import android.os.Bundle
import android.os.SystemClock
import android.graphics.Color
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.WindowManager
import android.widget.TextView
import java.io.BufferedWriter

class TouchLatencyActivity : Activity() {
    private lateinit var output: BufferedWriter
    private var colorProbe: View? = null
    private var red = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        output = openFileOutput("touch-latency.txt", MODE_PRIVATE).bufferedWriter()
        if (intent.getBooleanExtra("present_latency", false)) {
            window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            colorProbe = View(this).apply { setBackgroundColor(Color.BLUE) }
            setContentView(colorProbe)
            return
        }
        setContentView(TextView(this).apply {
            text = getString(R.string.touch_latency_instructions)
            gravity = Gravity.CENTER
        })
    }

    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> colorProbe?.let { probe ->
                val receivedNs = System.nanoTime()
                red = !red
                probe.setBackgroundColor(if (red) Color.RED else Color.BLUE)
                output.appendLine("guestTap $receivedNs ${if (red) "red" else "blue"}")
            }
            MotionEvent.ACTION_MOVE -> {
                val receivedNs = SystemClock.elapsedRealtimeNanos()
                for (i in 0 until event.historySize) {
                    output.appendLine("guest ${event.downTime} ${event.getHistoricalEventTime(i)} $receivedNs")
                }
                output.appendLine("guest ${event.downTime} ${event.eventTime} $receivedNs")
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> output.flush()
        }
        return true
    }

    override fun onPause() {
        output.flush()
        super.onPause()
    }

    override fun onDestroy() {
        output.close()
        super.onDestroy()
    }
}
