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
import alyac.android.ssalsurface.ui.theme.AppThemeConfig
import alyac.android.ssalsurface.ui.theme.ThemeAppearance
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
    val hasMic = context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
    val hasCamera = context.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED
    val hasLocalNet = GuestSessionService.hasLocalNetworkPermission(context)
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
