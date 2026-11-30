package alyac.android.ssalsurface.ui.sections

import android.Manifest
import android.content.pm.PackageManager
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import alyac.android.ssalsurface.GuestSessionService
import alyac.android.ssalsurface.R
import alyac.android.ssalsurface.ui.components.ManagerScaffold
import top.yukonga.miuix.kmp.basic.BasicComponent
import top.yukonga.miuix.kmp.basic.Card
import top.yukonga.miuix.kmp.basic.SmallTitle

@Composable
internal fun SettingsScreen(
    openDrawer: (() -> Unit)?,
    relayConnected: Boolean,
) {
    val context = LocalContext.current
    val hasMic = context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
    val hasCamera = context.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED
    val hasLocalNet = GuestSessionService.hasLocalNetworkPermission(context)

    ManagerScaffold(
        title = stringResource(R.string.nav_settings),
        openDrawer = openDrawer,
    ) { innerPadding, _ ->
        LazyColumn(
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(
                start = 12.dp,
                end = 12.dp,
                top = innerPadding.calculateTopPadding() + 8.dp,
                bottom = innerPadding.calculateBottomPadding() + 24.dp,
            ),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item {
                SmallTitle(text = stringResource(R.string.manager_setup_section))
                Card(modifier = Modifier.fillMaxWidth()) {
                    BasicComponent(
                        title = stringResource(R.string.manager_bootstrap_title),
                        summary = if (relayConnected) {
                            stringResource(R.string.manager_relay_connected)
                        } else {
                            stringResource(R.string.manager_relay_waiting)
                        },
                    )
                    BasicComponent(
                        title = stringResource(R.string.settings_permissions_title),
                        summary = stringResource(
                            R.string.settings_permissions_summary,
                            if (hasMic) "ON" else "OFF",
                            if (hasCamera) "ON" else "OFF",
                            if (hasLocalNet) "ON" else "OFF",
                        ),
                    )
                }
            }
        }
    }
}
