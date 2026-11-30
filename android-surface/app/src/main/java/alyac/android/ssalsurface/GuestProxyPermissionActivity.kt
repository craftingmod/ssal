package alyac.android.ssalsurface

import android.Manifest
import android.app.Activity
import android.os.Bundle

class GuestProxyPermissionActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val session = GuestSession.current(this)
        if (session?.ready != true || !session.canConnect(intent.getStringExtra(GuestSession.EXTRA_ID))) {
            finish()
        } else if (GuestHttpsProxyService.hasLocalNetworkPermission(this)) {
            startProxy()
        } else if (savedInstanceState == null) {
            requestPermissions(arrayOf(Manifest.permission.ACCESS_LOCAL_NETWORK), 0)
        }
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        startProxy()
    }

    private fun startProxy() {
        val id = intent.getStringExtra(GuestSession.EXTRA_ID)
        if (id != null && GuestHttpsProxyService.hasLocalNetworkPermission(this)) {
            startForegroundService(GuestHttpsProxyService.startIntent(this, id))
        }
        finish()
    }
}
