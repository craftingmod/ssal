package alyac.android.ssalsurface

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import top.yukonga.miuix.kmp.basic.BasicComponent
import top.yukonga.miuix.kmp.basic.ButtonDefaults
import top.yukonga.miuix.kmp.basic.Card
import top.yukonga.miuix.kmp.basic.MiuixScrollBehavior
import top.yukonga.miuix.kmp.basic.Scaffold
import top.yukonga.miuix.kmp.basic.SmallTitle
import top.yukonga.miuix.kmp.basic.Text
import top.yukonga.miuix.kmp.basic.TextButton
import top.yukonga.miuix.kmp.basic.TextField
import top.yukonga.miuix.kmp.basic.TopAppBar
import top.yukonga.miuix.kmp.basic.rememberTopAppBarState
import top.yukonga.miuix.kmp.theme.MiuixTheme

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        SsalCliBridge.ensureStarted(this)
        enableEdgeToEdge()
        setContent {
            MiuixTheme {
                SsalManagerScreen(
                    onOpenSurface = {
                        startActivity(Intent(this, SurfaceActivity::class.java))
                    },
                )
            }
        }
    }
}

@Composable
private fun SsalManagerScreen(
    onOpenSurface: () -> Unit,
) {
    val context = LocalContext.current
    var session by remember { mutableStateOf(GuestSession.current(context)) }
    val serviceState by GuestSessionService.state.collectAsState()
    val relayConnected by SsalCliBridge.connected.collectAsState()
    var profileName by rememberSaveable { mutableStateOf("default") }
    val scrollBehavior = MiuixScrollBehavior(rememberTopAppBarState())

    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
        SsalCliBridge.ensureStarted(context)
        session = GuestSession.current(context)
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = stringResource(R.string.app_name),
                scrollBehavior = scrollBehavior,
            )
        },
    ) { innerPadding ->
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
                SmallTitle(text = stringResource(R.string.manager_session_section))
                Card(
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    val active = session
                    val statusTitle = when (serviceState.phase) {
                        GuestLifecyclePhase.STARTING -> stringResource(R.string.guest_starting)
                        GuestLifecyclePhase.BOOTING -> stringResource(R.string.guest_booting)
                        GuestLifecyclePhase.RUNNING -> stringResource(R.string.guest_running)
                        GuestLifecyclePhase.STOPPING -> stringResource(R.string.guest_stopping)
                        GuestLifecyclePhase.IDLE -> when {
                            active == null -> stringResource(R.string.manager_session_none)
                            active.ready -> stringResource(R.string.guest_running)
                            else -> stringResource(R.string.guest_booting)
                        }
                    }
                    val statusSummary = buildList {
                        serviceState.profile?.let { add(it) }
                        (serviceState.sessionId ?: active?.id)?.let { add(it) }
                        if (serviceState.proxyRunning) {
                            add(stringResource(R.string.guest_proxy_address, GuestHttpsProxy.ENDPOINT))
                        }
                        if (serviceState.microphoneActive) {
                            add(stringResource(R.string.guest_microphone_active))
                        }
                    }.takeIf { it.isNotEmpty() }?.joinToString(" • ")
                        ?: stringResource(R.string.manager_open_surface_summary)

                    Column(
                        modifier = Modifier.padding(bottom = 12.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        BasicComponent(
                            title = statusTitle,
                            summary = statusSummary,
                            onClick = onOpenSurface,
                        )
                        serviceState.lastError?.let { error ->
                            Text(
                                text = error,
                                color = MiuixTheme.colorScheme.error,
                                modifier = Modifier.padding(horizontal = 16.dp),
                            )
                        }
                        TextField(
                            value = profileName,
                            onValueChange = { profileName = it },
                            label = stringResource(R.string.manager_profile_label),
                            singleLine = true,
                            enabled = !serviceState.isActive && active == null,
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 16.dp),
                        )
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 16.dp),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            val canStart = !serviceState.isActive && active == null && profileName.isNotBlank()
                            val canStop = (serviceState.isActive || active != null) && !serviceState.isBusy
                            TextButton(
                                text = stringResource(R.string.manager_start_guest),
                                onClick = {
                                    GuestSessionService.startProfile(context, profileName.trim())
                                },
                                enabled = canStart,
                                colors = ButtonDefaults.textButtonColorsPrimary(),
                                modifier = Modifier.weight(1f),
                            )
                            TextButton(
                                text = stringResource(R.string.manager_stop_guest),
                                onClick = {
                                    GuestSessionService.stopGuest(context)
                                },
                                enabled = canStop,
                                modifier = Modifier.weight(1f),
                            )
                        }
                        TextButton(
                            text = stringResource(R.string.manager_open_surface),
                            onClick = onOpenSurface,
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 16.dp),
                        )
                    }
                }
            }

            item {
                SmallTitle(text = stringResource(R.string.manager_setup_section))
                Card(
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    BasicComponent(
                        title = stringResource(R.string.manager_bootstrap_title),
                        summary = if (relayConnected) {
                            stringResource(R.string.manager_relay_connected)
                        } else {
                            stringResource(R.string.manager_relay_waiting)
                        },
                    )
                    BasicComponent(
                        title = stringResource(R.string.manager_profiles_title),
                        summary = stringResource(R.string.manager_profiles_summary),
                    )
                }
            }
        }
    }
}
