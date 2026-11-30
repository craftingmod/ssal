package alyac.android.ssalsurface.ui.images

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import alyac.android.ssalsurface.R
import alyac.android.ssalsurface.SsalCliBridge
import alyac.android.ssalsurface.SsalImageInfo
import alyac.android.ssalsurface.ui.components.ManagerScaffold
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import top.yukonga.miuix.kmp.basic.BasicComponent
import top.yukonga.miuix.kmp.basic.ButtonDefaults
import top.yukonga.miuix.kmp.basic.Card
import top.yukonga.miuix.kmp.basic.SmallTitle
import top.yukonga.miuix.kmp.basic.Text
import top.yukonga.miuix.kmp.basic.TextButton
import top.yukonga.miuix.kmp.theme.MiuixTheme

@Composable
internal fun ImageDetailScreen(
    image: SsalImageInfo,
    relayConnected: Boolean,
    onBack: () -> Unit,
    onRefreshStatus: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var confirmDelete by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var deleteError by remember { mutableStateOf<String?>(null) }

    ManagerScaffold(
        title = image.name,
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
                SmallTitle(text = stringResource(R.string.images_detail_info))
                Card(modifier = Modifier.fillMaxWidth()) {
                    BasicComponent(
                        title = stringResource(R.string.images_detail_name),
                        summary = image.name,
                    )
                    BasicComponent(
                        title = stringResource(R.string.images_detail_ref),
                        summary = image.path,
                    )
                    BasicComponent(
                        title = stringResource(R.string.images_detail_version),
                        summary = image.androidVersion ?: stringResource(R.string.images_detail_unknown),
                    )
                    BasicComponent(
                        title = stringResource(R.string.images_detail_hash),
                        summary = image.sha256 ?: stringResource(R.string.images_detail_unknown),
                    )
                }
            }

            if (deleteError != null) {
                item {
                    Card(modifier = Modifier.fillMaxWidth()) {
                        Text(
                            text = deleteError.orEmpty(),
                            color = MiuixTheme.colorScheme.error,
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
                            text = stringResource(R.string.images_detail_delete),
                            onClick = {
                                deleteError = null
                                confirmDelete = true
                            },
                            enabled = relayConnected && !busy,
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
                        text = stringResource(R.string.images_detail_delete_title, image.name),
                        style = MiuixTheme.textStyles.title3,
                    )
                    Text(
                        text = stringResource(R.string.images_detail_delete_warning),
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
                                        SsalCliBridge.removeImage(image.name)
                                    }
                                    busy = false
                                    confirmDelete = false
                                    if (res.ok) {
                                        onRefreshStatus()
                                        onBack()
                                    } else {
                                        deleteError = res.summary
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
