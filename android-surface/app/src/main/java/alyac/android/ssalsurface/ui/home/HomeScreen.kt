package alyac.android.ssalsurface.ui.home

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import alyac.android.ssalsurface.GuestHttpsProxy
import alyac.android.ssalsurface.GuestLifecyclePhase
import alyac.android.ssalsurface.GuestServiceState
import alyac.android.ssalsurface.GuestSession
import alyac.android.ssalsurface.R
import alyac.android.ssalsurface.SsalStatus
import alyac.android.ssalsurface.ui.components.ManagerScaffold
import alyac.android.ssalsurface.ui.components.RefreshIconButton
import top.yukonga.miuix.kmp.basic.BasicComponent
import top.yukonga.miuix.kmp.basic.ButtonDefaults
import top.yukonga.miuix.kmp.basic.Card
import top.yukonga.miuix.kmp.basic.SmallTitle
import top.yukonga.miuix.kmp.basic.Text
import top.yukonga.miuix.kmp.basic.TextButton
import top.yukonga.miuix.kmp.theme.MiuixTheme

@Composable
internal fun HomeScreen(
    openDrawer: (() -> Unit)?,
    relayConnected: Boolean,
    status: SsalStatus?,
    statusError: String?,
    serviceState: GuestServiceState,
    session: GuestSession?,
    onRefresh: () -> Unit,
    onOpenSurface: () -> Unit,
    onStartProfile: (String) -> Unit,
    onStopGuest: () -> Unit,
    onOpenProfileDetail: (String) -> Unit,
    onOpenCreateProfile: () -> Unit,
    onOpenImages: () -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    val activeProfile = serviceState.profile ?: status?.runningProfile
    val anyGuestActive = serviceState.isActive || session != null || status?.runningProfile != null

    ManagerScaffold(
        title = stringResource(R.string.app_name),
        openDrawer = openDrawer,
        actions = {
            RefreshIconButton(enabled = relayConnected, onClick = onRefresh)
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
            item {
                SmallTitle(text = stringResource(R.string.home_engine_section))
                Card(modifier = Modifier.fillMaxWidth()) {
                    val engineTitle = when {
                        !relayConnected -> stringResource(R.string.home_engine_waiting)
                        statusError != null -> stringResource(R.string.home_engine_error)
                        else -> stringResource(R.string.home_engine_ready)
                    }
                    val engineSummary = when {
                        !relayConnected -> stringResource(R.string.manager_relay_waiting)
                        statusError != null -> statusError
                        else -> stringResource(
                            R.string.home_engine_summary,
                            status?.profiles?.size ?: 0,
                            status?.images?.size ?: 0,
                        )
                    }
                    BasicComponent(
                        title = engineTitle,
                        summary = engineSummary,
                        onClick = onOpenDiagnostics,
                    )
                    serviceState.lastError?.let { error ->
                        Column(
                            modifier = Modifier.padding(start = 16.dp, end = 16.dp, bottom = 12.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Text(
                                text = error,
                                color = MiuixTheme.colorScheme.error,
                            )
                            TextButton(
                                text = stringResource(R.string.home_open_diagnostics),
                                onClick = onOpenDiagnostics,
                            )
                        }
                    }
                }
            }

            item {
                SmallTitle(text = stringResource(R.string.home_workspaces_section))
            }

            val profiles = status?.profiles.orEmpty()
            if (profiles.isEmpty() && activeProfile == null) {
                item {
                    Card(modifier = Modifier.fillMaxWidth()) {
                        Column(
                            modifier = Modifier.padding(16.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Text(
                                text = stringResource(R.string.profiles_empty),
                                style = MiuixTheme.textStyles.title4,
                            )
                            Text(
                                text = if (status?.images.isNullOrEmpty()) {
                                    stringResource(R.string.home_empty_need_image)
                                } else {
                                    stringResource(R.string.home_empty_create_profile)
                                },
                                color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
                            )
                            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                if (!status?.images.isNullOrEmpty()) {
                                    TextButton(
                                        text = stringResource(R.string.home_new_profile),
                                        onClick = onOpenCreateProfile,
                                        colors = ButtonDefaults.textButtonColorsPrimary(),
                                        modifier = Modifier.weight(1f),
                                    )
                                } else {
                                    TextButton(
                                        text = stringResource(R.string.nav_images),
                                        onClick = onOpenImages,
                                        modifier = Modifier.weight(1f),
                                    )
                                }
                            }
                        }
                    }
                }
            } else {
                val displayProfiles = if (activeProfile != null && activeProfile !in profiles) {
                    listOf(activeProfile) + profiles
                } else {
                    profiles
                }
                items(displayProfiles, key = { it }) { profile ->
                    val isThisActive = activeProfile == profile && anyGuestActive
                    val stateText = when {
                        !isThisActive -> stringResource(R.string.workspace_stopped)
                        serviceState.phase == GuestLifecyclePhase.STARTING -> stringResource(R.string.guest_starting)
                        serviceState.phase == GuestLifecyclePhase.BOOTING -> stringResource(R.string.guest_booting)
                        serviceState.phase == GuestLifecyclePhase.STOPPING -> stringResource(R.string.guest_stopping)
                        else -> buildList {
                            add(stringResource(R.string.guest_running))
                            if (serviceState.proxyRunning) {
                                add(stringResource(R.string.guest_proxy_address, GuestHttpsProxy.ENDPOINT))
                            }
                            if (serviceState.microphoneActive) {
                                add(stringResource(R.string.guest_microphone_active))
                            }
                        }.joinToString(" • ")
                    }

                    Card(modifier = Modifier.fillMaxWidth()) {
                        Column(
                            modifier = Modifier.padding(bottom = 12.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            BasicComponent(
                                title = profile,
                                summary = stateText,
                                onClick = {
                                    if (isThisActive) onOpenSurface() else onOpenProfileDetail(profile)
                                },
                            )
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 16.dp),
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                if (isThisActive) {
                                    TextButton(
                                        text = stringResource(R.string.workspace_open),
                                        onClick = onOpenSurface,
                                        colors = ButtonDefaults.textButtonColorsPrimary(),
                                        modifier = Modifier.weight(1f),
                                    )
                                    TextButton(
                                        text = stringResource(R.string.workspace_stop),
                                        onClick = onStopGuest,
                                        enabled = !serviceState.isBusy,
                                        modifier = Modifier.weight(1f),
                                    )
                                } else {
                                    TextButton(
                                        text = stringResource(R.string.workspace_configure),
                                        onClick = { onOpenProfileDetail(profile) },
                                        modifier = Modifier.weight(1f),
                                    )
                                    TextButton(
                                        text = stringResource(R.string.workspace_start),
                                        onClick = { onStartProfile(profile) },
                                        enabled = relayConnected && !anyGuestActive,
                                        colors = ButtonDefaults.textButtonColorsPrimary(),
                                        modifier = Modifier.weight(1f),
                                    )
                                }
                            }
                        }
                    }
                }
                item {
                    TextButton(
                        text = stringResource(R.string.home_new_profile),
                        onClick = onOpenCreateProfile,
                        enabled = relayConnected && !status?.images.isNullOrEmpty(),
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
        }
    }
}
