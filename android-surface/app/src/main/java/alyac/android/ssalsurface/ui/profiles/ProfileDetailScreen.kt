package alyac.android.ssalsurface.ui.profiles

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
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
import com.composables.icons.lucide.R as LucideR
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import top.yukonga.miuix.kmp.basic.BasicComponent
import top.yukonga.miuix.kmp.basic.ButtonDefaults
import top.yukonga.miuix.kmp.basic.Card
import top.yukonga.miuix.kmp.basic.Icon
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
    var config by remember(profileName) { mutableStateOf<ProfileConfig?>(null) }
    var updatingConfigKey by remember(profileName) { mutableStateOf<String?>(null) }
    var cliOutputExpanded by remember(profileName) { mutableStateOf(false) }
    var cliOutputText by remember(profileName) { mutableStateOf<String?>(null) }
    var cliOutputIsError by remember(profileName) { mutableStateOf(false) }
    var doctorExpanded by remember(profileName) { mutableStateOf(false) }
    var doctorLoading by remember(profileName) { mutableStateOf(false) }
    var doctorReport by remember(profileName) { mutableStateOf<String?>(null) }
    var doctorError by remember(profileName) { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var confirmDelete by remember { mutableStateOf(false) }

    val activeProfile = serviceState.profile ?: status?.runningProfile
    val anyGuestActive = serviceState.isActive || session != null || status?.runningProfile != null
    val isThisRunning = activeProfile == profileName && anyGuestActive

    suspend fun refreshConfig() {
        if (!relayConnected) return
        val cfg = withContext(Dispatchers.IO) { SsalCliBridge.queryProfileConfig(profileName) }
        cfg.onSuccess { config = it }.onFailure {
            cliOutputText = it.message ?: "Failed to query profile config"
            cliOutputIsError = true
        }
    }

    LaunchedEffect(profileName, relayConnected) {
        refreshConfig()
    }

    fun updateBoolConfig(key: String, newValue: Boolean) {
        if (busy || updatingConfigKey != null || anyGuestActive) return
        val previous = config
        if (previous != null) {
            config = when (key) {
                "microg" -> previous.copy(microg = newValue)
                "adguard_ca" -> previous.copy(adguardCa = newValue)
                "adguard_proxy" -> previous.copy(adguardProxy = newValue)
                else -> previous
            }
        }
        scope.launch {
            updatingConfigKey = key
            val result = withContext(Dispatchers.IO) {
                SsalCliBridge.setProfileConfig(profileName, key, newValue)
            }
            if (result.ok) {
                cliOutputText = result.stdout.trim().ifEmpty { "$key = $newValue" }
                cliOutputIsError = false
                refreshConfig()
            } else {
                cliOutputText = result.summary
                cliOutputIsError = true
                refreshConfig()
            }
            updatingConfigKey = null
        }
    }

    fun toggleDoctor() {
        if (doctorExpanded) {
            doctorExpanded = false
            return
        }
        if (doctorReport != null) {
            doctorExpanded = true
            return
        }
        if (doctorLoading || !relayConnected) return
        scope.launch {
            doctorLoading = true
            doctorError = null
            val doc = withContext(Dispatchers.IO) { SsalCliBridge.doctor(profileName) }
            doctorLoading = false
            if (doc.ok) {
                doctorReport = doc.stdout.trim().ifEmpty { doc.summary }
            } else {
                doctorError = doc.summary
            }
            doctorExpanded = true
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
            item(key = "general") {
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
                                            val res = withContext(Dispatchers.IO) {
                                                SsalCliBridge.prepareProfile(profileName)
                                            }
                                            if (res.ok) {
                                                cliOutputText = res.stdout.trim().ifEmpty { "Prepared" }
                                                cliOutputIsError = false
                                                refreshConfig()
                                            } else {
                                                cliOutputText = res.summary
                                                cliOutputIsError = true
                                            }
                                            busy = false
                                        }
                                    },
                                    enabled = relayConnected && !anyGuestActive && !busy,
                                    modifier = Modifier.weight(1f),
                                )
                            }
                        }
                    }
                }
            }

            item(key = "integration") {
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

            item(key = "cli_output") {
                CollapsibleReportCard(
                    sectionTitle = stringResource(R.string.profile_detail_cli_output),
                    title = stringResource(R.string.profile_detail_cli_output),
                    summary = when {
                        cliOutputText == null -> stringResource(R.string.profile_detail_cli_output_empty)
                        cliOutputExpanded -> stringResource(R.string.profile_detail_doctor_collapse)
                        cliOutputIsError -> stringResource(R.string.profile_detail_cli_output_error)
                        else -> stringResource(R.string.profile_detail_cli_output_ok)
                    },
                    expanded = cliOutputExpanded && cliOutputText != null,
                    enabled = cliOutputText != null,
                    reportText = cliOutputText,
                    isError = cliOutputIsError,
                    onToggle = {
                        if (cliOutputText != null) {
                            cliOutputExpanded = !cliOutputExpanded
                        }
                    },
                )
            }

            item(key = "unsupported") {
                SmallTitle(text = stringResource(R.string.profile_detail_unsupported_section))
                Card(modifier = Modifier.fillMaxWidth()) {
                    BasicComponent(
                        title = stringResource(R.string.profile_detail_display_hardware),
                        summary = stringResource(R.string.engine_api_not_exposed),
                        enabled = false,
                    )
                }
            }

            item(key = "doctor") {
                CollapsibleReportCard(
                    sectionTitle = stringResource(R.string.profile_detail_doctor),
                    title = stringResource(R.string.profile_detail_doctor),
                    summary = when {
                        doctorLoading -> stringResource(R.string.profile_detail_doctor_loading)
                        doctorExpanded -> stringResource(R.string.profile_detail_doctor_collapse)
                        else -> stringResource(R.string.profile_detail_doctor_expand)
                    },
                    expanded = doctorExpanded,
                    enabled = relayConnected && !doctorLoading,
                    reportText = doctorError ?: doctorReport,
                    isError = doctorError != null,
                    onToggle = { toggleDoctor() },
                )
            }

            item(key = "danger") {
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
                                        cliOutputText = res.summary
                                        cliOutputIsError = true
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

@Composable
private fun CollapsibleReportCard(
    sectionTitle: String,
    title: String,
    summary: String,
    expanded: Boolean,
    enabled: Boolean,
    reportText: String?,
    isError: Boolean,
    onToggle: () -> Unit,
) {
    SmallTitle(text = sectionTitle)
    Card(modifier = Modifier.fillMaxWidth()) {
        BasicComponent(
            title = title,
            summary = summary,
            enabled = enabled,
            onClick = onToggle,
            endActions = {
                Icon(
                    painter = painterResource(
                        id = if (expanded) {
                            LucideR.drawable.lucide_ic_chevron_up
                        } else {
                            LucideR.drawable.lucide_ic_chevron_down
                        },
                    ),
                    contentDescription = null,
                    tint = if (enabled) {
                        MiuixTheme.colorScheme.onSurfaceVariantActions
                    } else {
                        MiuixTheme.colorScheme.disabledOnSecondaryVariant
                    },
                    modifier = Modifier.size(18.dp),
                )
            },
        )
        AnimatedVisibility(visible = expanded && reportText != null) {
            reportText?.let { text ->
                Text(
                    text = text,
                    color = if (isError) MiuixTheme.colorScheme.error else MiuixTheme.colorScheme.onSurface,
                    fontFamily = if (isError) null else FontFamily.Monospace,
                    style = if (isError) MiuixTheme.textStyles.body2 else MiuixTheme.textStyles.footnote1,
                    modifier = Modifier.padding(start = 16.dp, end = 16.dp, bottom = 16.dp),
                )
            }
        }
    }
}
