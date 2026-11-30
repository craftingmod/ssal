package alyac.android.ssalsurface.ui.profiles

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import alyac.android.ssalsurface.GuestLifecyclePhase
import alyac.android.ssalsurface.GuestServiceState
import alyac.android.ssalsurface.GuestSession
import alyac.android.ssalsurface.R
import alyac.android.ssalsurface.SsalStatus
import alyac.android.ssalsurface.ui.components.ManagerScaffold
import alyac.android.ssalsurface.ui.components.ProfileListCard
import alyac.android.ssalsurface.ui.components.RefreshIconButton
import com.composables.icons.lucide.R as LucideR
import top.yukonga.miuix.kmp.basic.BasicComponent
import top.yukonga.miuix.kmp.basic.Button
import top.yukonga.miuix.kmp.basic.ButtonDefaults
import top.yukonga.miuix.kmp.basic.Card
import top.yukonga.miuix.kmp.basic.Icon
import top.yukonga.miuix.kmp.basic.Text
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
                val displayProfiles = if (anyGuestActive && activeProfile != null) {
                    listOf(activeProfile) + profiles.filter { it != activeProfile }
                } else {
                    profiles
                }
                items(displayProfiles, key = { it }) { profile ->
                    val isThisActive = activeProfile == profile && anyGuestActive
                    val summary = when {
                        isThisActive && (serviceState.phase == GuestLifecyclePhase.STARTING || serviceState.phase == GuestLifecyclePhase.BOOTING) ->
                            stringResource(R.string.profiles_booting_here)
                        isThisActive -> stringResource(R.string.profiles_running_here)
                        anyGuestActive -> stringResource(R.string.profiles_other_running)
                        else -> stringResource(R.string.workspace_stopped)
                    }
                    ProfileListCard(
                        profile = profile,
                        summary = summary,
                        isActive = isThisActive,
                        startEnabled = relayConnected && !anyGuestActive,
                        stopEnabled = !serviceState.isBusy,
                        onRowClick = { onOpenDetail(profile) },
                        onConfigure = { onOpenDetail(profile) },
                        onStart = { onStartProfile(profile) },
                        onOpen = onOpenSurface,
                        onStop = onStopGuest,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }

            item {
                val images = status?.images.orEmpty()
                val addEnabled = relayConnected && images.isNotEmpty()
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (relayConnected && images.isEmpty()) {
                        Text(
                            text = stringResource(R.string.profiles_no_images),
                            color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
                            modifier = Modifier.padding(horizontal = 4.dp),
                        )
                    }
                    Button(
                        onClick = onOpenCreateProfile,
                        enabled = addEnabled,
                        colors = ButtonDefaults.buttonColorsPrimary(),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        val contentColor = if (addEnabled) {
                            MiuixTheme.colorScheme.onPrimary
                        } else {
                            MiuixTheme.colorScheme.disabledOnPrimaryButton
                        }
                        Icon(
                            painter = painterResource(id = LucideR.drawable.lucide_ic_plus),
                            contentDescription = null,
                            tint = contentColor,
                            modifier = Modifier.size(18.dp),
                        )
                        Spacer(modifier = Modifier.width(8.dp))
                        Text(
                            text = stringResource(R.string.profiles_add_button),
                            color = contentColor,
                        )
                    }
                }
            }
        }
    }
}
