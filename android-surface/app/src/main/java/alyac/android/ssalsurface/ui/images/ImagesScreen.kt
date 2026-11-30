package alyac.android.ssalsurface.ui.images

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import alyac.android.ssalsurface.R
import alyac.android.ssalsurface.SsalImageInfo
import alyac.android.ssalsurface.SsalStatus
import alyac.android.ssalsurface.ui.components.ManagerScaffold
import alyac.android.ssalsurface.ui.components.RefreshIconButton
import top.yukonga.miuix.kmp.basic.BasicComponent
import top.yukonga.miuix.kmp.basic.Card
import top.yukonga.miuix.kmp.basic.SmallTitle
import top.yukonga.miuix.kmp.basic.Text
import top.yukonga.miuix.kmp.theme.MiuixTheme

@Composable
internal fun ImagesScreen(
    openDrawer: (() -> Unit)?,
    relayConnected: Boolean,
    status: SsalStatus?,
    onRefresh: () -> Unit,
    onOpenImageDetail: (SsalImageInfo) -> Unit,
) {
    val images = status?.images.orEmpty()

    ManagerScaffold(
        title = stringResource(R.string.nav_images),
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
                SmallTitle(text = stringResource(R.string.images_library_section))
                Card(modifier = Modifier.fillMaxWidth()) {
                    if (!relayConnected) {
                        BasicComponent(
                            title = stringResource(R.string.manager_relay_waiting),
                            summary = stringResource(R.string.manager_bootstrap_summary),
                        )
                    } else if (images.isEmpty()) {
                        BasicComponent(
                            title = stringResource(R.string.images_empty),
                            summary = stringResource(R.string.images_import_cli_note),
                        )
                    } else {
                        BasicComponent(
                            title = stringResource(R.string.images_count_title, images.size),
                            summary = stringResource(R.string.images_library_summary),
                        )
                    }
                }
            }

            if (images.isNotEmpty()) {
                items(images, key = { it.name }) { image ->
                    Card(modifier = Modifier.fillMaxWidth()) {
                        BasicComponent(
                            title = image.name,
                            summary = image.path,
                            onClick = { onOpenImageDetail(image) },
                        )
                    }
                }
            }

            item {
                SmallTitle(text = stringResource(R.string.images_import_section))
                Card(modifier = Modifier.fillMaxWidth()) {
                    Column(
                        modifier = Modifier.padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            text = stringResource(R.string.images_import_title),
                            style = MiuixTheme.textStyles.title4,
                        )
                        Text(
                            text = stringResource(R.string.images_import_cli_note),
                            color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
                        )
                    }
                }
            }
        }
    }
}
