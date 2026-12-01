package alyac.android.ssalsurface.ui.sections

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import alyac.android.ssalsurface.GuestNotificationPreferences
import alyac.android.ssalsurface.GuestSessionService
import alyac.android.ssalsurface.R
import alyac.android.ssalsurface.SsalCliBridge
import alyac.android.ssalsurface.ui.components.ManagerScaffold
import alyac.android.ssalsurface.ui.components.exportSsalModuleZip
import alyac.android.ssalsurface.ui.theme.AppThemeConfig
import alyac.android.ssalsurface.ui.theme.ThemeAppearance
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import top.yukonga.miuix.kmp.basic.BasicComponent
import top.yukonga.miuix.kmp.basic.Card
import top.yukonga.miuix.kmp.basic.SmallTitle
import top.yukonga.miuix.kmp.extra.SuperDropdown
import top.yukonga.miuix.kmp.extra.SuperSwitch

@Composable
internal fun SettingsScreen(
    openDrawer: (() -> Unit)?,
    relayConnected: Boolean,
    themeConfig: AppThemeConfig,
    onThemeConfigChange: (AppThemeConfig) -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val hasMic = context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
    val hasCamera = context.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED
    val hasLocalNet = GuestSessionService.hasLocalNetworkPermission(context)
    var ssalVersion by remember { mutableStateOf<String?>(null) }
    var forwardNotifications by remember { mutableStateOf(GuestNotificationPreferences.isEnabled(context)) }
    var exportingModule by remember { mutableStateOf(false) }
    var exportStatus by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(relayConnected) {
        ssalVersion = if (relayConnected) {
            withContext(Dispatchers.IO) { SsalCliBridge.queryVersion() }
        } else {
            null
        }
    }

    val exportModuleLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.CreateDocument("application/zip"),
    ) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        scope.launch {
            exportingModule = true
            exportStatus = null
            val result = withContext(Dispatchers.IO) {
                exportSsalModuleZip(context, uri)
            }
            exportingModule = false
            exportStatus = result.fold(
                onSuccess = { context.getString(R.string.settings_export_module_done) },
                onFailure = { err ->
                    context.getString(
                        R.string.settings_export_module_failed,
                        err.message ?: err.javaClass.simpleName,
                    )
                },
            )
        }
    }
    val themeModeItems = listOf(
        stringResource(R.string.settings_theme_mode_system),
        stringResource(R.string.settings_theme_mode_light),
        stringResource(R.string.settings_theme_mode_dark),
    )
    val themeModeOptions = listOf(
        ThemeAppearance.SYSTEM,
        ThemeAppearance.LIGHT,
        ThemeAppearance.DARK,
    )
    val selectedThemeIndex = themeModeOptions.indexOf(themeConfig.appearance).coerceAtLeast(0)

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
                SmallTitle(text = stringResource(R.string.settings_theme_section))
                Card(modifier = Modifier.fillMaxWidth()) {
                    SuperSwitch(
                        checked = themeConfig.monetEnabled,
                        onCheckedChange = { enabled ->
                            onThemeConfigChange(themeConfig.copy(monetEnabled = enabled))
                        },
                        title = stringResource(R.string.settings_theme_monet_title),
                        summary = stringResource(R.string.settings_theme_monet_summary),
                    )
                    SuperDropdown(
                        items = themeModeItems,
                        selectedIndex = selectedThemeIndex,
                        title = stringResource(R.string.settings_theme_mode_title),
                        onSelectedIndexChange = { index ->
                            themeModeOptions.getOrNull(index)?.let { appearance ->
                                onThemeConfigChange(themeConfig.copy(appearance = appearance))
                            }
                        },
                    )
                }
            }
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
                        title = stringResource(R.string.settings_ssal_version_title),
                        summary = ssalVersion ?: stringResource(R.string.settings_ssal_version_none),
                    )
                    BasicComponent(
                        title = stringResource(R.string.settings_export_module_title),
                        summary = when {
                            exportingModule -> stringResource(R.string.settings_export_module_exporting)
                            exportStatus != null -> exportStatus
                            else -> stringResource(R.string.settings_export_module_summary)
                        },
                        enabled = !exportingModule,
                        onClick = { exportModuleLauncher.launch("ssal-module.zip") },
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
                    SuperSwitch(
                        checked = forwardNotifications,
                        onCheckedChange = { enabled ->
                            forwardNotifications = enabled
                            GuestNotificationPreferences.setEnabled(context, enabled)
                        },
                        title = stringResource(R.string.settings_forward_notifications_title),
                        summary = stringResource(R.string.settings_forward_notifications_summary),
                    )
                }
            }
        }
    }
}
