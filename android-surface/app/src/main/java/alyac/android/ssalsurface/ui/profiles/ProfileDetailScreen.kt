package alyac.android.ssalsurface.ui.profiles

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import alyac.android.ssalsurface.GuestServiceState
import alyac.android.ssalsurface.GuestSession
import alyac.android.ssalsurface.ProfileConfig
import alyac.android.ssalsurface.R
import alyac.android.ssalsurface.SsalCliBridge
import alyac.android.ssalsurface.SsalStatus
import alyac.android.ssalsurface.ui.components.ManagerScaffold
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import top.yukonga.miuix.kmp.basic.BasicComponent
import top.yukonga.miuix.kmp.basic.ButtonDefaults
import top.yukonga.miuix.kmp.basic.Card
import top.yukonga.miuix.kmp.basic.SmallTitle
import top.yukonga.miuix.kmp.basic.Switch
import top.yukonga.miuix.kmp.basic.Text
import top.yukonga.miuix.kmp.basic.TextButton
import top.yukonga.miuix.kmp.theme.MiuixTheme

@Composable
internal fun ProfileDetailScreen(
    profileName: String,
    relayConnected: Boolean,
    status: SsalStatus?,
    serviceState: GuestServiceState,
    session: GuestSession?,
    onBack: () -> Unit,
    onRefreshStatus: () -> Unit,
    onStartProfile: (String) -> Unit,
    onOpenSurface: () -> Unit,
    onStopGuest: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var config by remember { mutableStateOf<ProfileConfig?>(null) }
    var doctorReport by remember { mutableStateOf<String?>(null) }
    var actionMessage by remember { mutableStateOf<String?>(null) }
    var actionError by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var confirmDelete by remember { mutableStateOf(false) }

    val activeProfile = serviceState.profile ?: status?.runningProfile
    val anyGuestActive = serviceState.isActive || session != null || status?.runningProfile != null
    val isThisRunning = activeProfile == profileName && anyGuestActive

    fun loadDetails() {
        if (!relayConnected) return
        scope.launch {
            val cfg = withContext(Dispatchers.IO) { SsalCliBridge.queryProfileConfig(profileName) }
            val doc = withContext(Dispatchers.IO) { SsalCliBridge.doctor(profileName) }
            cfg.onSuccess { config = it }.onFailure { actionError = it.message }
            doctorReport = if (doc.ok) doc.stdout.trim() else doc.summary
        }
    }

    LaunchedEffect(profileName, relayConnected) {
        loadDetails()
    }

    fun updateBoolConfig(key: String, newValue: Boolean) {
        if (busy || anyGuestActive) return
        scope.launch {
            busy = true
            actionError = null
            actionMessage = null
            val result = withContext(Dispatchers.IO) {
                SsalCliBridge.setProfileConfig(profileName, key, newValue)
            }
            busy = false
            if (result.ok) {
                actionMessage = result.stdout.trim().ifEmpty { "$key = $newValue" }
                loadDetails()
            } else {
                actionError = result.summary
            }
        }
    }

    ManagerScaffold(
        title = profileName,
        onBack = onBack,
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
                SmallTitle(text = stringResource(R.string.profile_detail_general))
                Card(modifier = Modifier.fillMaxWidth()) {
                    Column(
                        modifier = Modifier.padding(bottom = 12.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        BasicComponent(
                            title = if (isThisRunning) {
                                stringResource(R.string.profiles_running_here)
                            } else {
                                stringResource(R.string.workspace_stopped)
                            },
                            summary = if (anyGuestActive) {
                                stringResource(R.string.profile_detail_locked_running)
                            } else {
                                stringResource(R.string.profile_detail_ready_edit)
                            },
                        )
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 16.dp),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            if (isThisRunning) {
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
                                    onClick = { onStartProfile(profileName) },
                                    enabled = relayConnected && !anyGuestActive && !busy,
                                    colors = ButtonDefaults.textButtonColorsPrimary(),
                                    modifier = Modifier.weight(1f),
                                )
                                TextButton(
                                    text = stringResource(R.string.profile_detail_prepare),
                                    onClick = {
                                        scope.launch {
                                            busy = true
                                            actionError = null
                                            actionMessage = null
                                            val res = withContext(Dispatchers.IO) {
                                                SsalCliBridge.prepareProfile(profileName)
                                            }
                                            busy = false
                                            if (res.ok) {
                                                actionMessage = res.stdout.trim().ifEmpty { "Prepared" }
                                                loadDetails()
                                            } else {
                                                actionError = res.summary
                                            }
                                        }
                                    },
                                    enabled = relayConnected && !anyGuestActive && !busy,
                                    modifier = Modifier.weight(1f),
                                )
                            }
                        }
                        actionMessage?.let {
                            Text(
                                text = it,
                                color = MiuixTheme.colorScheme.primary,
                                modifier = Modifier.padding(horizontal = 16.dp),
                            )
                        }
                        actionError?.let {
                            Text(
                                text = it,
                                color = MiuixTheme.colorScheme.error,
                                modifier = Modifier.padding(horizontal = 16.dp),
                            )
                        }
                    }
                }
            }

            item {
                SmallTitle(text = stringResource(R.string.profile_detail_integration))
                Card(modifier = Modifier.fillMaxWidth()) {
                    val cfg = config
                    val canEdit = relayConnected && !anyGuestActive && !busy && cfg != null
                    BasicComponent(
                        title = "microG",
                        summary = stringResource(R.string.profile_detail_microg_summary),
                        enabled = canEdit,
                        endActions = {
                            Switch(
                                checked = cfg?.microg == true,
                                onCheckedChange = { updateBoolConfig("microg", it) },
                                enabled = canEdit,
                            )
                        },
                    )
                    BasicComponent(
                        title = "AdGuard CA",
                        summary = stringResource(R.string.profile_detail_adguard_ca_summary),
                        enabled = canEdit,
                        endActions = {
                            Switch(
                                checked = cfg?.adguardCa == true,
                                onCheckedChange = { updateBoolConfig("adguard_ca", it) },
                                enabled = canEdit,
                            )
                        },
                    )
                    BasicComponent(
                        title = "AdGuard Proxy",
                        summary = stringResource(R.string.profile_detail_adguard_proxy_summary),
                        enabled = canEdit,
                        endActions = {
                            Switch(
                                checked = cfg?.adguardProxy == true,
                                onCheckedChange = { updateBoolConfig("adguard_proxy", it) },
                                enabled = canEdit,
                            )
                        },
                    )
                }
            }

            item {
                SmallTitle(text = stringResource(R.string.profile_detail_unsupported_section))
                Card(modifier = Modifier.fillMaxWidth()) {
                    BasicComponent(
                        title = stringResource(R.string.profile_detail_display_hardware),
                        summary = stringResource(R.string.engine_api_not_exposed),
                        enabled = false,
                    )
                }
            }

            doctorReport?.let { report ->
                item {
                    SmallTitle(text = stringResource(R.string.profile_detail_doctor))
                    Card(modifier = Modifier.fillMaxWidth()) {
                        Text(
                            text = report,
                            fontFamily = FontFamily.Monospace,
                            style = MiuixTheme.textStyles.footnote1,
                            modifier = Modifier.padding(16.dp),
                        )
                    }
                }
            }

            item {
                SmallTitle(text = stringResource(R.string.profile_detail_danger))
                Card(modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.padding(16.dp)) {
                        TextButton(
                            text = stringResource(R.string.profile_detail_delete),
                            onClick = { confirmDelete = true },
                            enabled = relayConnected && !anyGuestActive && !busy,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }
            }
        }
    }

    if (confirmDelete) {
        Dialog(onDismissRequest = { if (!busy) confirmDelete = false }) {
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier.padding(20.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Text(
                        text = stringResource(R.string.profile_detail_delete_title, profileName),
                        style = MiuixTheme.textStyles.title3,
                    )
                    Text(
                        text = stringResource(R.string.profile_detail_delete_warning),
                        color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
                    )
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        TextButton(
                            text = stringResource(R.string.profiles_cancel_action),
                            onClick = { confirmDelete = false },
                            enabled = !busy,
                            modifier = Modifier.weight(1f),
                        )
                        TextButton(
                            text = stringResource(R.string.profile_detail_delete_confirm),
                            onClick = {
                                scope.launch {
                                    busy = true
                                    val res = withContext(Dispatchers.IO) {
                                        SsalCliBridge.removeProfile(profileName)
                                    }
                                    busy = false
                                    confirmDelete = false
                                    if (res.ok) {
                                        onRefreshStatus()
                                        onBack()
                                    } else {
                                        actionError = res.summary
                                    }
                                }
                            },
                            enabled = !busy,
                            colors = ButtonDefaults.textButtonColorsPrimary(),
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
            }
        }
    }
}
