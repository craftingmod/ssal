package alyac.android.ssalsurface.ui.images

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import alyac.android.ssalsurface.R
import alyac.android.ssalsurface.SsalImageInfo
import alyac.android.ssalsurface.ui.components.ManagerScaffold
import top.yukonga.miuix.kmp.basic.BasicComponent
import top.yukonga.miuix.kmp.basic.Card
import top.yukonga.miuix.kmp.basic.SmallTitle

@Composable
internal fun ImageDetailScreen(
    image: SsalImageInfo,
    onBack: () -> Unit,
) {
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
        }
    }
}
