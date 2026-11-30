package alyac.android.ssalsurface

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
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
import top.yukonga.miuix.kmp.basic.TextButton
import top.yukonga.miuix.kmp.basic.TopAppBar
import top.yukonga.miuix.kmp.basic.rememberTopAppBarState
import top.yukonga.miuix.kmp.theme.MiuixTheme

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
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
    val scrollBehavior = MiuixScrollBehavior(rememberTopAppBarState())

    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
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
                    val statusTitle = when {
                        active == null -> stringResource(R.string.manager_session_none)
                        active.ready -> stringResource(R.string.guest_running)
                        else -> stringResource(R.string.guest_booting)
                    }
                    Column(
                        modifier = Modifier.padding(bottom = 12.dp),
                    ) {
                        BasicComponent(
                            title = statusTitle,
                            summary = active?.id ?: stringResource(R.string.manager_open_surface_summary),
                            onClick = onOpenSurface,
                        )
                        TextButton(
                            text = stringResource(R.string.manager_open_surface),
                            onClick = onOpenSurface,
                            colors = ButtonDefaults.textButtonColorsPrimary(),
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
                        summary = stringResource(R.string.manager_bootstrap_summary),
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
