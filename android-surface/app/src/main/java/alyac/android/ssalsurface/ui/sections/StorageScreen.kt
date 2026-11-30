package alyac.android.ssalsurface.ui.sections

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
import alyac.android.ssalsurface.SsalStatus
import alyac.android.ssalsurface.ui.components.ManagerScaffold
import top.yukonga.miuix.kmp.basic.BasicComponent
import top.yukonga.miuix.kmp.basic.Card
import top.yukonga.miuix.kmp.basic.SmallTitle

@Composable
internal fun StorageScreen(
    openDrawer: (() -> Unit)?,
    status: SsalStatus?,
) {
    ManagerScaffold(
        title = stringResource(R.string.nav_storage),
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
                SmallTitle(text = stringResource(R.string.storage_overview_section))
                Card(modifier = Modifier.fillMaxWidth()) {
                    BasicComponent(
                        title = stringResource(R.string.manager_profiles_title),
                        summary = stringResource(
                            R.string.manager_profiles_count,
                            status?.profiles?.size ?: 0,
                            status?.images?.size ?: 0,
                        ),
                    )
                    BasicComponent(
                        title = stringResource(R.string.storage_userdata_title),
                        summary = stringResource(R.string.engine_api_not_exposed),
                        enabled = false,
                    )
                }
            }
        }
    }
}
