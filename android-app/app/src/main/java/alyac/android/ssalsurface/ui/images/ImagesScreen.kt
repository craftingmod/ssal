package alyac.android.ssalsurface.ui.images

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import alyac.android.ssalsurface.R
import alyac.android.ssalsurface.SsalImageInfo
import alyac.android.ssalsurface.SsalStatus
import alyac.android.ssalsurface.ui.components.ManagerScaffold
import alyac.android.ssalsurface.ui.components.RefreshIconButton
import com.composables.icons.lucide.R as LucideR
import top.yukonga.miuix.kmp.basic.BasicComponent
import top.yukonga.miuix.kmp.basic.Button
import top.yukonga.miuix.kmp.basic.ButtonDefaults
import top.yukonga.miuix.kmp.basic.Card
import top.yukonga.miuix.kmp.basic.Icon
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
    onOpenAddImage: () -> Unit,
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
                if (!relayConnected) {
                    Card(modifier = Modifier.fillMaxWidth()) {
                        BasicComponent(
                            title = stringResource(R.string.manager_relay_waiting),
                            summary = stringResource(R.string.manager_bootstrap_summary),
                        )
                    }
                } else if (images.isEmpty()) {
                    Card(modifier = Modifier.fillMaxWidth()) {
                        BasicComponent(
                            title = stringResource(R.string.images_empty),
                            summary = stringResource(R.string.images_add_summary),
                            onClick = onOpenAddImage,
                        )
                    }
                }
            }

            if (relayConnected && images.isNotEmpty()) {
                items(images, key = { it.name }) { image ->
                    val summary = buildString {
                        append(image.path)
                        image.androidVersion?.let { append(" • Android ").append(it) }
                        image.sha256?.let { append("\n").append(it.take(16)).append("…") }
                    }
                    Card(modifier = Modifier.fillMaxWidth()) {
                        BasicComponent(
                            title = image.name,
                            summary = summary,
                            onClick = { onOpenImageDetail(image) },
                        )
                    }
                }
            }

            item {
                Button(
                    onClick = onOpenAddImage,
                    colors = ButtonDefaults.buttonColorsPrimary(),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Icon(
                        painter = painterResource(id = LucideR.drawable.lucide_ic_plus),
                        contentDescription = null,
                        tint = MiuixTheme.colorScheme.onPrimary,
                        modifier = Modifier.size(18.dp),
                    )
                    Spacer(modifier = Modifier.width(8.dp))
                    Text(
                        text = stringResource(R.string.images_add_title),
                        color = MiuixTheme.colorScheme.onPrimary,
                    )
                }
            }
        }
    }
}
