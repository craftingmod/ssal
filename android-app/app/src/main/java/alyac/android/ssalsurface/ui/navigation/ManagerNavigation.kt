package alyac.android.ssalsurface.ui.navigation

import androidx.activity.compose.BackHandler
import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import alyac.android.ssalsurface.R
import alyac.android.ssalsurface.SsalImageInfo
import com.composables.icons.lucide.R as LucideR
import top.yukonga.miuix.kmp.basic.Icon
import top.yukonga.miuix.kmp.basic.Surface
import top.yukonga.miuix.kmp.basic.Text
import top.yukonga.miuix.kmp.theme.MiuixTheme

internal enum class ManagerDestination(
    @param:StringRes val labelRes: Int,
    @param:DrawableRes val iconRes: Int,
) {
    HOME(R.string.nav_home, LucideR.drawable.lucide_ic_house),
    PROFILES(R.string.nav_profiles, LucideR.drawable.lucide_ic_layers),
    APPS(R.string.nav_apps, LucideR.drawable.lucide_ic_layout_grid),
    IMAGES(R.string.nav_images, LucideR.drawable.lucide_ic_disc),
    STORAGE(R.string.nav_storage, LucideR.drawable.lucide_ic_hard_drive),
    DIAGNOSTICS(R.string.nav_diagnostics, LucideR.drawable.lucide_ic_terminal),
    SETTINGS(R.string.nav_settings, LucideR.drawable.lucide_ic_settings),
    ABOUT(R.string.nav_about, LucideR.drawable.lucide_ic_info),
}

internal sealed interface DetailRoute {
    data object None : DetailRoute
    data class ProfileDetail(val profileName: String) : DetailRoute
    data class ImageDetail(val image: SsalImageInfo) : DetailRoute
    data object AddImage : DetailRoute
}

internal enum class WindowWidthClass {
    COMPACT,
    MEDIUM,
    EXPANDED,
}

@Composable
internal fun AdaptiveManagerShell(
    selected: ManagerDestination,
    disabledDestinations: Set<ManagerDestination> = emptySet(),
    hasDetail: Boolean,
    onSelectDestination: (ManagerDestination) -> Unit,
    onBackFromDetail: () -> Unit,
    content: @Composable (
        widthClass: WindowWidthClass,
        openDrawer: (() -> Unit)?,
    ) -> Unit,
) {
    var drawerOpen by remember { mutableStateOf(false) }

    BackHandler(enabled = drawerOpen || hasDetail) {
        if (drawerOpen) {
            drawerOpen = false
        } else if (hasDetail) {
            onBackFromDetail()
        }
    }

    BoxWithConstraints(
        modifier = Modifier
            .fillMaxSize()
            .background(MiuixTheme.colorScheme.background),
    ) {
        val widthClass = when {
            maxWidth < 600.dp -> WindowWidthClass.COMPACT
            maxWidth < 840.dp -> WindowWidthClass.MEDIUM
            else -> WindowWidthClass.EXPANDED
        }

        when (widthClass) {
            WindowWidthClass.COMPACT -> {
                Box(modifier = Modifier.fillMaxSize()) {
                    content(
                        widthClass,
                        if (hasDetail) null else ({ drawerOpen = true }),
                    )

                    AnimatedVisibility(
                        visible = drawerOpen,
                        enter = fadeIn(),
                        exit = fadeOut(),
                    ) {
                        Box(
                            modifier = Modifier
                                .fillMaxSize()
                                .background(Color.Black.copy(alpha = 0.42f))
                                .clickable(
                                    interactionSource = remember { MutableInteractionSource() },
                                    indication = null,
                                ) { drawerOpen = false },
                        )
                    }

                    AnimatedVisibility(
                        visible = drawerOpen,
                        enter = slideInHorizontally { -it },
                        exit = slideOutHorizontally { -it },
                    ) {
                        NavigationDrawerPanel(
                            selected = selected,
                            disabledDestinations = disabledDestinations,
                            onSelect = { dest ->
                                drawerOpen = false
                                onSelectDestination(dest)
                            },
                            modifier = Modifier
                                .width(272.dp)
                                .fillMaxHeight(),
                        )
                    }
                }
            }

            WindowWidthClass.MEDIUM -> {
                Row(modifier = Modifier.fillMaxSize()) {
                    NavigationRailPanel(
                        selected = selected,
                        disabledDestinations = disabledDestinations,
                        onSelect = onSelectDestination,
                    )
                    Box(modifier = Modifier.weight(1f).fillMaxHeight()) {
                        content(widthClass, null)
                    }
                }
            }

            WindowWidthClass.EXPANDED -> {
                Row(modifier = Modifier.fillMaxSize()) {
                    NavigationDrawerPanel(
                        selected = selected,
                        disabledDestinations = disabledDestinations,
                        onSelect = onSelectDestination,
                        modifier = Modifier
                            .width(240.dp)
                            .fillMaxHeight(),
                    )
                    Box(modifier = Modifier.weight(1f).fillMaxHeight()) {
                        content(widthClass, null)
                    }
                }
            }
        }
    }
}

@Composable
private fun NavigationDrawerPanel(
    selected: ManagerDestination,
    disabledDestinations: Set<ManagerDestination>,
    onSelect: (ManagerDestination) -> Unit,
    modifier: Modifier = Modifier,
) {
    Surface(
        modifier = modifier,
        color = MiuixTheme.colorScheme.surfaceContainer,
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .windowInsetsPadding(WindowInsets.safeDrawing)
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 12.dp, vertical = 16.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = stringResource(R.string.app_name),
                style = MiuixTheme.textStyles.title2,
                fontWeight = FontWeight.Bold,
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
            )
            Spacer(modifier = Modifier.height(4.dp))
            ManagerDestination.entries.forEach { dest ->
                val enabled = dest !in disabledDestinations
                val isSelected = dest == selected
                val bg = if (isSelected) {
                    MiuixTheme.colorScheme.primaryContainer
                } else {
                    Color.Transparent
                }
                val fg = when {
                    !enabled -> MiuixTheme.colorScheme.onSurface.copy(alpha = 0.38f)
                    isSelected -> MiuixTheme.colorScheme.onPrimaryContainer
                    else -> MiuixTheme.colorScheme.onSurface
                }
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(12.dp))
                        .background(bg)
                        .clickable(enabled = enabled) { onSelect(dest) }
                        .padding(horizontal = 14.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Icon(
                        painter = painterResource(id = dest.iconRes),
                        contentDescription = null,
                        tint = fg,
                        modifier = Modifier.size(20.dp),
                    )
                    Text(
                        text = stringResource(dest.labelRes),
                        color = fg,
                        style = MiuixTheme.textStyles.body1,
                        fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal,
                    )
                }
            }
        }
    }
}

@Composable
private fun NavigationRailPanel(
    selected: ManagerDestination,
    disabledDestinations: Set<ManagerDestination>,
    onSelect: (ManagerDestination) -> Unit,
) {
    Surface(
        modifier = Modifier
            .width(92.dp)
            .fillMaxHeight(),
        color = MiuixTheme.colorScheme.surfaceContainer,
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .windowInsetsPadding(WindowInsets.safeDrawing)
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 8.dp, vertical = 14.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(
                text = stringResource(R.string.app_name),
                style = MiuixTheme.textStyles.title4,
                fontWeight = FontWeight.Bold,
                modifier = Modifier.padding(vertical = 8.dp),
            )
            ManagerDestination.entries.forEach { dest ->
                val enabled = dest !in disabledDestinations
                val isSelected = dest == selected
                val bg = if (isSelected) {
                    MiuixTheme.colorScheme.primaryContainer
                } else {
                    Color.Transparent
                }
                val fg = when {
                    !enabled -> MiuixTheme.colorScheme.onSurface.copy(alpha = 0.38f)
                    isSelected -> MiuixTheme.colorScheme.onPrimaryContainer
                    else -> MiuixTheme.colorScheme.onSurface
                }
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(12.dp))
                        .background(bg)
                        .clickable(enabled = enabled) { onSelect(dest) }
                        .padding(horizontal = 6.dp, vertical = 10.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Icon(
                        painter = painterResource(id = dest.iconRes),
                        contentDescription = null,
                        tint = fg,
                        modifier = Modifier.size(20.dp),
                    )
                    Text(
                        text = stringResource(dest.labelRes),
                        color = fg,
                        style = MiuixTheme.textStyles.footnote1,
                        fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}
