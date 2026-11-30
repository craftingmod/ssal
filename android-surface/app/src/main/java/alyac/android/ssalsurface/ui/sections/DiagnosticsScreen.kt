package alyac.android.ssalsurface.ui.sections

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
import alyac.android.ssalsurface.R
import alyac.android.ssalsurface.SsalCliBridge
import alyac.android.ssalsurface.ui.components.ManagerScaffold
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import top.yukonga.miuix.kmp.basic.ButtonDefaults
import top.yukonga.miuix.kmp.basic.Card
import top.yukonga.miuix.kmp.basic.SmallTitle
import top.yukonga.miuix.kmp.basic.Text
import top.yukonga.miuix.kmp.basic.TextButton
import top.yukonga.miuix.kmp.theme.MiuixTheme

@Composable
internal fun DiagnosticsScreen(
    openDrawer: (() -> Unit)?,
    relayConnected: Boolean,
) {
    val scope = rememberCoroutineScope()
    var outputTitle by remember { mutableStateOf("doctor") }
    var outputText by remember { mutableStateOf("") }
    var loading by remember { mutableStateOf(false) }

    fun runQuery(title: String, block: () -> alyac.android.ssalsurface.CliResult) {
        if (!relayConnected || loading) return
        scope.launch {
            loading = true
            outputTitle = title
            val res = withContext(Dispatchers.IO) { block() }
            loading = false
            outputText = if (res.ok) {
                res.stdout.trim().ifEmpty { res.summary }
            } else {
                res.summary
            }
        }
    }

    LaunchedEffect(relayConnected) {
        if (relayConnected && outputText.isEmpty()) {
            runQuery("ssal doctor") { SsalCliBridge.doctor() }
        }
    }

    ManagerScaffold(
        title = stringResource(R.string.nav_diagnostics),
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
                SmallTitle(text = stringResource(R.string.diagnostics_actions_section))
                Card(modifier = Modifier.fillMaxWidth()) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(16.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        TextButton(
                            text = "Doctor",
                            onClick = { runQuery("ssal doctor") { SsalCliBridge.doctor() } },
                            enabled = relayConnected && !loading,
                            colors = ButtonDefaults.textButtonColorsPrimary(),
                            modifier = Modifier.weight(1f),
                        )
                        TextButton(
                            text = "Daemon Logs",
                            onClick = { runQuery("ssal logs") { SsalCliBridge.logs() } },
                            enabled = relayConnected && !loading,
                            modifier = Modifier.weight(1f),
                        )
                        TextButton(
                            text = "Logcat",
                            onClick = { runQuery("ssal logcat -d") { SsalCliBridge.logcatDump() } },
                            enabled = relayConnected && !loading,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
            }

            item {
                SmallTitle(text = outputTitle)
                Card(modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.padding(16.dp)) {
                        Text(
                            text = when {
                                !relayConnected -> stringResource(R.string.manager_relay_waiting)
                                loading -> stringResource(R.string.diagnostics_loading)
                                outputText.isEmpty() -> stringResource(R.string.diagnostics_empty)
                                else -> outputText
                            },
                            fontFamily = FontFamily.Monospace,
                            style = MiuixTheme.textStyles.footnote1,
                        )
                    }
                }
            }
        }
    }
}
