package alyac.android.ssalsurface.ui.apps

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import alyac.android.ssalsurface.AppTaskRegistry
import alyac.android.ssalsurface.AppWindowStatus
import alyac.android.ssalsurface.GuestAppIconCache
import alyac.android.ssalsurface.GuestAppInfo
import alyac.android.ssalsurface.GuestServiceState
import alyac.android.ssalsurface.GuestSession
import alyac.android.ssalsurface.R
import alyac.android.ssalsurface.SsalStatus
import alyac.android.ssalsurface.ui.components.ManagerScaffold
import alyac.android.ssalsurface.ui.components.ProfileActionIconButton
import alyac.android.ssalsurface.ui.components.RefreshIconButton
import com.composables.icons.lucide.R as LucideR
import top.yukonga.miuix.kmp.basic.BasicComponent
import top.yukonga.miuix.kmp.basic.Button
import top.yukonga.miuix.kmp.basic.ButtonDefaults
import top.yukonga.miuix.kmp.basic.Card
import top.yukonga.miuix.kmp.basic.Icon
import top.yukonga.miuix.kmp.basic.SmallTitle
import top.yukonga.miuix.kmp.basic.Text
import top.yukonga.miuix.kmp.basic.TextButton
import top.yukonga.miuix.kmp.basic.TextField
import top.yukonga.miuix.kmp.theme.MiuixTheme

@Composable
internal fun AppsScreen(
    openDrawer: (() -> Unit)?,
    status: SsalStatus?,
    serviceState: GuestServiceState,
    session: GuestSession?,
    onOpenSurface: () -> Unit,
    onOpenProfiles: () -> Unit,
) {
    val context = LocalContext.current
    val agentConnected by AppTaskRegistry.connected.collectAsState()
    val apps by AppTaskRegistry.apps.collectAsState()
    val appsLoading by AppTaskRegistry.appsLoading.collectAsState()
    val appsError by AppTaskRegistry.appsError.collectAsState()
    val openWindows by AppTaskRegistry.openWindows.collectAsState()
    val iconsVersion by AppTaskRegistry.iconsVersion.collectAsState()
    var query by remember { mutableStateOf("") }

    val anyGuestActive = serviceState.isActive || session != null || status?.runningProfile != null

    LaunchedEffect(agentConnected) {
        if (agentConnected && apps.isEmpty() && !appsLoading) {
            AppTaskRegistry.refreshApps()
        }
    }

    val filteredApps = remember(apps, query) {
        val q = query.trim()
        if (q.isEmpty()) {
            apps
        } else {
            apps.filter {
                it.label.contains(q, ignoreCase = true) ||
                    it.packageName.contains(q, ignoreCase = true)
            }
        }
    }

    ManagerScaffold(
        title = stringResource(R.string.nav_apps),
        openDrawer = openDrawer,
        actions = {
            RefreshIconButton(
                enabled = agentConnected && !appsLoading,
                onClick = { AppTaskRegistry.refreshApps() },
            )
        },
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
            if (!anyGuestActive) {
                item(key = "guest_stopped") {
                    Card(modifier = Modifier.fillMaxWidth()) {
                        Column(
                            modifier = Modifier.padding(16.dp),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Text(
                                text = stringResource(R.string.apps_guest_stopped_title),
                                style = MiuixTheme.textStyles.title4,
                            )
                            Text(
                                text = stringResource(R.string.apps_guest_stopped_summary),
                                color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
                            )
                            Button(
                                onClick = onOpenProfiles,
                                colors = ButtonDefaults.buttonColorsPrimary(),
                            ) {
                                Text(
                                    text = stringResource(R.string.apps_go_to_profiles),
                                    color = MiuixTheme.colorScheme.onPrimary,
                                )
                            }
                        }
                    }
                }
                return@LazyColumn
            }

            if (!agentConnected) {
                item(key = "guest_connecting") {
                    Card(modifier = Modifier.fillMaxWidth()) {
                        Column(
                            modifier = Modifier.padding(16.dp),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Text(
                                text = stringResource(R.string.apps_agent_connecting_title),
                                style = MiuixTheme.textStyles.title4,
                            )
                            Text(
                                text = stringResource(R.string.apps_agent_connecting_summary),
                                color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
                            )
                            Button(
                                onClick = onOpenSurface,
                                colors = ButtonDefaults.buttonColorsPrimary(),
                            ) {
                                Icon(
                                    painter = painterResource(id = LucideR.drawable.lucide_ic_external_link),
                                    contentDescription = null,
                                    tint = MiuixTheme.colorScheme.onPrimary,
                                    modifier = Modifier.size(16.dp),
                                )
                                Spacer(modifier = Modifier.width(6.dp))
                                Text(
                                    text = stringResource(R.string.workspace_open),
                                    color = MiuixTheme.colorScheme.onPrimary,
                                )
                            }
                        }
                    }
                }
                return@LazyColumn
            }

            item(key = "search") {
                TextField(
                    value = query,
                    onValueChange = { query = it },
                    label = stringResource(R.string.apps_search_hint),
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
            }

            if (openWindows.isNotEmpty()) {
                item(key = "open_windows") {
                    SmallTitle(text = stringResource(R.string.apps_open_tasks_title))
                    Card(modifier = Modifier.fillMaxWidth()) {
                        Column {
                            openWindows.values.forEach { win ->
                                val statusText = when (win.status) {
                                    AppWindowStatus.OPENING -> stringResource(R.string.app_task_opening)
                                    AppWindowStatus.OPEN -> "${win.width}×${win.height} · Display ${win.displayId}"
                                    AppWindowStatus.LOCKED -> stringResource(R.string.app_task_guest_locked)
                                    AppWindowStatus.CDM_PENDING -> stringResource(R.string.app_task_cdm_pending)
                                    AppWindowStatus.ERROR -> win.error ?: stringResource(R.string.app_task_error_generic)
                                    AppWindowStatus.CLOSED -> stringResource(R.string.app_task_close)
                                }
                                BasicComponent(
                                    title = win.app.label,
                                    summary = statusText,
                                    startAction = {
                                        GuestAppIcon(
                                            app = win.app,
                                            iconsVersion = iconsVersion,
                                            modifier = Modifier.padding(end = 12.dp),
                                        )
                                    },
                                    onClick = { AppTaskRegistry.launchOrFocusApp(context, win.app) },
                                    endActions = {
                                        Row(
                                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                        ) {
                                            ProfileActionIconButton(
                                                iconRes = LucideR.drawable.lucide_ic_external_link,
                                                contentDescription = stringResource(R.string.apps_focus_task),
                                                tint = MiuixTheme.colorScheme.onSurface,
                                                onClick = { AppTaskRegistry.launchOrFocusApp(context, win.app) },
                                            )
                                            ProfileActionIconButton(
                                                iconRes = LucideR.drawable.lucide_ic_x,
                                                contentDescription = stringResource(R.string.app_task_close),
                                                tint = MiuixTheme.colorScheme.error,
                                                onClick = { AppTaskRegistry.closeWindow(win.windowId) },
                                            )
                                        }
                                    },
                                )
                            }
                        }
                    }
                }
            }

            appsError?.let { err ->
                item(key = "apps_error") {
                    Card(modifier = Modifier.fillMaxWidth()) {
                        Column(
                            modifier = Modifier.padding(16.dp),
                            verticalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Text(
                                text = err,
                                color = MiuixTheme.colorScheme.error,
                            )
                            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                TextButton(
                                    text = stringResource(R.string.apps_retry),
                                    onClick = { AppTaskRegistry.refreshApps() },
                                    colors = ButtonDefaults.textButtonColorsPrimary(),
                                )
                                TextButton(
                                    text = stringResource(R.string.workspace_open),
                                    onClick = onOpenSurface,
                                )
                            }
                        }
                    }
                }
            }

            item(key = "apps_list") {
                SmallTitle(text = stringResource(R.string.apps_installed_title))
                Card(modifier = Modifier.fillMaxWidth()) {
                    if (appsLoading && filteredApps.isEmpty()) {
                        BoxLoadingMessage(stringResource(R.string.apps_loading))
                    } else if (filteredApps.isEmpty()) {
                        BoxLoadingMessage(stringResource(R.string.apps_empty))
                    } else {
                        Column {
                            filteredApps.forEach { app ->
                                BasicComponent(
                                    title = app.label,
                                    summary = app.packageName,
                                    startAction = {
                                        GuestAppIcon(
                                            app = app,
                                            iconsVersion = iconsVersion,
                                            modifier = Modifier.padding(end = 12.dp),
                                        )
                                    },
                                    onClick = { AppTaskRegistry.launchOrFocusApp(context, app) },
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun BoxLoadingMessage(text: String) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(16.dp),
    ) {
        Spacer(modifier = Modifier.height(2.dp))
        Text(
            text = text,
            color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
        )
        Spacer(modifier = Modifier.height(2.dp))
    }
}

@Composable
private fun GuestAppIcon(
    app: GuestAppInfo,
    iconsVersion: Int,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val imageBitmap = remember(app.packageName, app.className, app.userId, app.versionCode, iconsVersion) {
        GuestAppIconCache.getBitmap(context, app)?.asImageBitmap()
    }
    if (imageBitmap != null) {
        Image(
            bitmap = imageBitmap,
            contentDescription = app.label,
            modifier = modifier.size(40.dp),
        )
    } else {
        val initial = app.label.firstOrNull()?.uppercaseChar()?.toString() ?: "?"
        Box(
            modifier = modifier
                .size(40.dp)
                .clip(RoundedCornerShape(10.dp))
                .background(MiuixTheme.colorScheme.secondaryContainer),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = initial,
                style = MiuixTheme.textStyles.title4,
                color = MiuixTheme.colorScheme.onSecondaryContainer,
            )
        }
    }
}
