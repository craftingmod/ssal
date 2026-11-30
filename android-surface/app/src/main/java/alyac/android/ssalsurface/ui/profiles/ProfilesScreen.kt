package alyac.android.ssalsurface.ui.profiles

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
internal fun ProfilesScreen(
    openDrawer: (() -> Unit)?,
    relayConnected: Boolean,
    status: SsalStatus?,
    statusError: String?,
    serviceState: GuestServiceState,
    session: GuestSession?,
    onRefresh: () -> Unit,
    onOpenDetail: (String) -> Unit,
    onStartProfile: (String) -> Unit,
    onOpenSurface: () -> Unit,
    onStopGuest: () -> Unit,
    onOpenCreateProfile: () -> Unit,
) {
    val activeProfile = serviceState.profile ?: status?.runningProfile
    val anyGuestActive = serviceState.isActive || session != null || status?.runningProfile != null
    val profiles = status?.profiles.orEmpty()

    ManagerScaffold(
        title = stringResource(R.string.nav_profiles),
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
                SmallTitle(text = stringResource(R.string.profiles_installed_section))
            }

            if (!relayConnected) {
                item {
                    Card(modifier = Modifier.fillMaxWidth()) {
                        BasicComponent(
                            title = stringResource(R.string.manager_relay_waiting),
                            summary = stringResource(R.string.manager_bootstrap_summary),
                        )
                    }
                }
            } else if (statusError != null && profiles.isEmpty()) {
                item {
                    Card(modifier = Modifier.fillMaxWidth()) {
                        BasicComponent(
                            title = stringResource(R.string.home_engine_error),
                            summary = statusError,
                            onClick = onRefresh,
                        )
                    }
                }
            } else if (profiles.isEmpty()) {
                item {
                    Card(modifier = Modifier.fillMaxWidth()) {
                        BasicComponent(
                            title = stringResource(R.string.profiles_empty),
                            summary = stringResource(R.string.manager_select_profile_summary),
                        )
                    }
                }
            } else {
                items(profiles, key = { it }) { profile ->
                    val isThisActive = activeProfile == profile && anyGuestActive
                    val summary = when {
                        isThisActive && (serviceState.phase == GuestLifecyclePhase.STARTING || serviceState.phase == GuestLifecyclePhase.BOOTING) ->
                            stringResource(R.string.profiles_booting_here)
                        isThisActive -> stringResource(R.string.profiles_running_here)
                        anyGuestActive -> stringResource(R.string.profiles_other_running)
                        else -> stringResource(R.string.workspace_stopped)
                    }
                    Card(modifier = Modifier.fillMaxWidth()) {
                        Column(
                            modifier = Modifier.padding(bottom = 12.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            BasicComponent(
                                title = profile,
                                summary = summary,
                                onClick = { onOpenDetail(profile) },
                            )
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 16.dp),
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                TextButton(
                                    text = stringResource(R.string.workspace_configure),
                                    onClick = { onOpenDetail(profile) },
                                    modifier = Modifier.weight(1f),
                                )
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
                                        text = stringResource(R.string.workspace_start),
                                        onClick = { onStartProfile(profile) },
                                        enabled = !anyGuestActive,
                                        colors = ButtonDefaults.textButtonColorsPrimary(),
                                        modifier = Modifier.weight(1f),
                                    )
                                }
                            }
                        }
                    }
                }
            }

            item {
                SmallTitle(text = stringResource(R.string.profiles_add_section))
                Card(modifier = Modifier.fillMaxWidth()) {
                    Column(
                        modifier = Modifier.padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        val images = status?.images.orEmpty()
                        if (images.isEmpty()) {
                            Text(
                                text = stringResource(R.string.profiles_no_images),
                                color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
                            )
                        }
                        TextButton(
                            text = stringResource(R.string.profiles_add_button),
                            onClick = onOpenCreateProfile,
                            enabled = relayConnected && images.isNotEmpty(),
                            colors = ButtonDefaults.textButtonColorsPrimary(),
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }
            }
        }
    }
}
