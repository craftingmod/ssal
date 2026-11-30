package alyac.android.ssalsurface.ui.components

import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import alyac.android.ssalsurface.R
import com.composables.icons.lucide.R as LucideR
import top.yukonga.miuix.kmp.basic.Icon
import top.yukonga.miuix.kmp.basic.IconButton
import top.yukonga.miuix.kmp.basic.MiuixScrollBehavior
import top.yukonga.miuix.kmp.basic.Scaffold
import top.yukonga.miuix.kmp.basic.ScrollBehavior
import top.yukonga.miuix.kmp.basic.TopAppBar
import top.yukonga.miuix.kmp.basic.rememberTopAppBarState
import top.yukonga.miuix.kmp.theme.MiuixTheme

@Composable
internal fun ManagerScaffold(
    title: String,
    openDrawer: (() -> Unit)? = null,
    onBack: (() -> Unit)? = null,
    actions: @Composable RowScope.() -> Unit = {},
    content: @Composable (PaddingValues, ScrollBehavior) -> Unit,
) {
    val scrollBehavior = MiuixScrollBehavior(rememberTopAppBarState())
    Scaffold(
        topBar = {
            TopAppBar(
                title = title,
                scrollBehavior = scrollBehavior,
                navigationIcon = {
                    when {
                        onBack != null -> IconButton(
                            onClick = onBack,
                            modifier = Modifier.padding(start = 8.dp),
                        ) {
                            Icon(
                                painter = painterResource(id = LucideR.drawable.lucide_ic_arrow_left),
                                contentDescription = stringResource(R.string.profiles_back),
                                tint = MiuixTheme.colorScheme.onSurface,
                                modifier = Modifier.size(22.dp),
                            )
                        }
                        openDrawer != null -> IconButton(
                            onClick = openDrawer,
                            modifier = Modifier.padding(start = 8.dp),
                        ) {
                            Icon(
                                painter = painterResource(id = LucideR.drawable.lucide_ic_menu),
                                contentDescription = stringResource(R.string.nav_menu_symbol),
                                tint = MiuixTheme.colorScheme.onSurface,
                                modifier = Modifier.size(22.dp),
                            )
                        }
                    }
                },
                actions = actions,
            )
        },
    ) { innerPadding ->
        content(innerPadding, scrollBehavior)
    }
}

@Composable
internal fun RefreshIconButton(
    enabled: Boolean,
    onClick: () -> Unit,
) {
    IconButton(
        onClick = onClick,
        enabled = enabled,
        modifier = Modifier.padding(end = 8.dp),
    ) {
        Icon(
            painter = painterResource(id = LucideR.drawable.lucide_ic_refresh_cw),
            contentDescription = stringResource(R.string.profiles_refresh),
            tint = if (enabled) {
                MiuixTheme.colorScheme.onSurface
            } else {
                MiuixTheme.colorScheme.disabledOnSecondaryVariant
            },
            modifier = Modifier.size(20.dp),
        )
    }
}
