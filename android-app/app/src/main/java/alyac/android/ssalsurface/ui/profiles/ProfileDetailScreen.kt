package alyac.android.ssalsurface.ui.profiles

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import alyac.android.ssalsurface.CliResult
import alyac.android.ssalsurface.GuestServiceState
import alyac.android.ssalsurface.GuestSession
import alyac.android.ssalsurface.ProfileConfig
import alyac.android.ssalsurface.R
import alyac.android.ssalsurface.SsalCliBridge
import alyac.android.ssalsurface.SsalStatus
import alyac.android.ssalsurface.ui.components.ManagerScaffold
import alyac.android.ssalsurface.ui.components.ProfileActionIconButton
import com.composables.icons.lucide.R as LucideR
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import top.yukonga.miuix.kmp.basic.BasicComponent
import top.yukonga.miuix.kmp.basic.Button
import top.yukonga.miuix.kmp.basic.ButtonDefaults
import top.yukonga.miuix.kmp.basic.Card
import top.yukonga.miuix.kmp.basic.Icon
import top.yukonga.miuix.kmp.basic.SmallTitle
import top.yukonga.miuix.kmp.basic.Switch
import top.yukonga.miuix.kmp.basic.Text
import top.yukonga.miuix.kmp.basic.TextButton
import top.yukonga.miuix.kmp.theme.MiuixTheme

private data class CommandRunState(
    val running: Boolean = false,
    val result: CliResult? = null,
)

private fun formatCommandLog(result: CliResult): String = buildString {
    if (result.stdout.isNotBlank()) {
        append(result.stdout.trimEnd())
    }
    if (result.stderr.isNotBlank()) {
        if (isNotEmpty()) append("\n\n--- stderr ---\n")
        append(result.stderr.trimEnd())
    }
    if (isEmpty()) {
        append(result.summary)
    }
}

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
    onOpenApps: () -> Unit,
    onStopGuest: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var config by remember(profileName) { mutableStateOf<ProfileConfig?>(null) }
    var updatingConfigKey by remember(profileName) { mutableStateOf<String?>(null) }
    var cliOutputExpanded by remember(profileName) { mutableStateOf(false) }
    var cliOutputText by remember(profileName) { mutableStateOf<String?>(null) }
    var cliOutputIsError by remember(profileName) { mutableStateOf(false) }
    var prepareState by remember(profileName) { mutableStateOf(CommandRunState()) }
    var doctorState by remember(profileName) { mutableStateOf(CommandRunState()) }
    var logModalTitle by remember { mutableStateOf<String?>(null) }
    var logModalBody by remember { mutableStateOf<String?>(null) }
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
                "camera" -> previous.copy(camera = newValue)
                "mic" -> previous.copy(mic = newValue)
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

    fun runPrepare() {
        if (prepareState.running || !relayConnected || anyGuestActive || busy) return
        scope.launch {
            prepareState = CommandRunState(running = true)
            val res = withContext(Dispatchers.IO) { SsalCliBridge.prepareProfile(profileName) }
            prepareState = CommandRunState(running = false, result = res)
            if (res.ok) {
                refreshConfig()
            }
        }
    }

    fun runDoctor() {
        if (doctorState.running || !relayConnected) return
        scope.launch {
            doctorState = CommandRunState(running = true)
            val res = withContext(Dispatchers.IO) { SsalCliBridge.doctor(profileName) }
            doctorState = CommandRunState(running = false, result = res)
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
                        endActions = {
                            Row(
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                if (isThisRunning) {
                                    ProfileActionIconButton(
                                        iconRes = LucideR.drawable.lucide_ic_square,
                                        contentDescription = stringResource(R.string.workspace_stop),
                                        enabled = !serviceState.isBusy,
                                        tint = MiuixTheme.colorScheme.error,
                                        onClick = onStopGuest,
                                    )
                                    val openContentColor = MiuixTheme.colorScheme.onPrimary
                                    Button(
                                        onClick = onOpenSurface,
                                        colors = ButtonDefaults.buttonColorsPrimary(),
                                    ) {
                                        Icon(
                                            painter = painterResource(id = LucideR.drawable.lucide_ic_external_link),
                                            contentDescription = null,
                                            tint = openContentColor,
                                            modifier = Modifier.size(16.dp),
                                        )
                                        Spacer(modifier = Modifier.width(6.dp))
                                        Text(
                                            text = stringResource(R.string.workspace_open),
                                            color = openContentColor,
                                        )
                                    }
                                } else {
                                    val startEnabled = relayConnected && !anyGuestActive && !busy
                                    val startContentColor = if (startEnabled) {
                                        MiuixTheme.colorScheme.onPrimary
                                    } else {
                                        MiuixTheme.colorScheme.disabledOnPrimaryButton
                                    }
                                    Button(
                                        onClick = { onStartProfile(profileName) },
                                        enabled = startEnabled,
                                        colors = ButtonDefaults.buttonColorsPrimary(),
                                    ) {
                                        Icon(
                                            painter = painterResource(id = LucideR.drawable.lucide_ic_play),
                                            contentDescription = null,
                                            tint = startContentColor,
                                            modifier = Modifier.size(16.dp),
                                        )
                                        Spacer(modifier = Modifier.width(6.dp))
                                        Text(
                                            text = stringResource(R.string.workspace_start),
                                            color = startContentColor,
                                        )
                                    }
                                }
                            }
                        },
                    )
                    if (isThisRunning) {
                        BasicComponent(
                            title = stringResource(R.string.profile_detail_apps_title),
                            summary = stringResource(R.string.profile_detail_apps_summary),
                            onClick = onOpenApps,
                        )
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
                    BasicComponent(
                        title = stringResource(R.string.profile_detail_camera_title),
                        summary = stringResource(R.string.profile_detail_camera_summary),
                        enabled = canEdit,
                        endActions = {
                            Switch(
                                checked = cfg?.camera ?: true,
                                onCheckedChange = { updateBoolConfig("camera", it) },
                                enabled = canEdit,
                            )
                        },
                    )
                    BasicComponent(
                        title = stringResource(R.string.profile_detail_mic_title),
                        summary = stringResource(R.string.profile_detail_mic_summary),
                        enabled = canEdit,
                        endActions = {
                            Switch(
                                checked = cfg?.mic ?: true,
                                onCheckedChange = { updateBoolConfig("mic", it) },
                                enabled = canEdit,
                            )
                        },
                    )
                }
            }

            item(key = "prepare") {
                val prepareTitle = stringResource(R.string.profile_detail_prepare)
                CommandActionSection(
                    sectionTitle = stringResource(R.string.profile_detail_prepare_section),
                    title = prepareTitle,
                    idleSummary = stringResource(R.string.profile_detail_prepare_summary),
                    state = prepareState,
                    runEnabled = relayConnected && !anyGuestActive && !busy,
                    onRun = { runPrepare() },
                    onOpenLog = { res ->
                        logModalTitle = prepareTitle
                        logModalBody = formatCommandLog(res)
                    },
                )
            }

            item(key = "doctor") {
                val doctorTitle = stringResource(R.string.profile_detail_doctor)
                CommandActionSection(
                    sectionTitle = doctorTitle,
                    title = doctorTitle,
                    idleSummary = stringResource(R.string.profile_detail_doctor_summary),
                    state = doctorState,
                    runEnabled = relayConnected,
                    onRun = { runDoctor() },
                    onOpenLog = { res ->
                        logModalTitle = doctorTitle
                        logModalBody = formatCommandLog(res)
                    },
                )
            }

            item(key = "cli_output") {
                CollapsibleReportCard(
                    sectionTitle = stringResource(R.string.profile_detail_cli_output),
                    title = stringResource(R.string.profile_detail_cli_output),
                    summary = when {
                        cliOutputText == null -> stringResource(R.string.profile_detail_cli_output_empty)
                        cliOutputExpanded -> stringResource(R.string.profile_detail_cli_output_collapse)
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

    if (logModalTitle != null && logModalBody != null) {
        Dialog(
            onDismissRequest = {
                logModalTitle = null
                logModalBody = null
            },
        ) {
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier.padding(20.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Text(
                        text = logModalTitle.orEmpty(),
                        style = MiuixTheme.textStyles.title3,
                    )
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(max = 360.dp)
                            .verticalScroll(rememberScrollState()),
                    ) {
                        Text(
                            text = logModalBody.orEmpty(),
                            fontFamily = FontFamily.Monospace,
                            style = MiuixTheme.textStyles.footnote1,
                        )
                    }
                    TextButton(
                        text = stringResource(R.string.action_close),
                        onClick = {
                            logModalTitle = null
                            logModalBody = null
                        },
                        colors = ButtonDefaults.textButtonColorsPrimary(),
                        modifier = Modifier.fillMaxWidth(),
                    )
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
private fun CommandActionSection(
    sectionTitle: String,
    title: String,
    idleSummary: String,
    state: CommandRunState,
    runEnabled: Boolean,
    onRun: () -> Unit,
    onOpenLog: (CliResult) -> Unit,
) {
    SmallTitle(text = sectionTitle)
    Card(modifier = Modifier.fillMaxWidth()) {
        val result = state.result
        val summary = when {
            state.running -> stringResource(R.string.profile_detail_command_running)
            result == null -> idleSummary
            result.ok -> stringResource(R.string.profile_detail_command_succeeded)
            else -> stringResource(R.string.profile_detail_command_failed)
        }
        BasicComponent(
            title = title,
            summary = summary,
            endActions = {
                if (result == null) {
                    val enabled = runEnabled && !state.running
                    ProfileActionIconButton(
                        iconRes = LucideR.drawable.lucide_ic_play,
                        contentDescription = title,
                        tint = MiuixTheme.colorScheme.primary,
                        enabled = enabled,
                        onClick = onRun,
                    )
                } else {
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        ProfileActionIconButton(
                            iconRes = LucideR.drawable.lucide_ic_file_text,
                            contentDescription = stringResource(R.string.profile_detail_cli_output),
                            tint = MiuixTheme.colorScheme.onSurfaceVariantActions,
                            onClick = { onOpenLog(result) },
                        )
                        Box(
                            modifier = Modifier.size(28.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                painter = painterResource(
                                    id = if (result.ok) {
                                        LucideR.drawable.lucide_ic_check
                                    } else {
                                        LucideR.drawable.lucide_ic_x
                                    },
                                ),
                                contentDescription = null,
                                tint = if (result.ok) {
                                    MiuixTheme.colorScheme.primary
                                } else {
                                    MiuixTheme.colorScheme.error
                                },
                                modifier = Modifier.size(20.dp),
                            )
                        }
                    }
                }
            },
        )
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
