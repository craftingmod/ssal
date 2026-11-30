package alyac.android.ssalsurface.ui.components

import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import alyac.android.ssalsurface.R
import com.composables.icons.lucide.R as LucideR
import top.yukonga.miuix.kmp.basic.BasicComponent
import top.yukonga.miuix.kmp.basic.Card
import top.yukonga.miuix.kmp.basic.CardDefaults
import top.yukonga.miuix.kmp.basic.Icon
import top.yukonga.miuix.kmp.basic.IconButton
import top.yukonga.miuix.kmp.theme.MiuixTheme

@Composable
internal fun ProfileListCard(
    profile: String,
    summary: String,
    isActive: Boolean,
    startEnabled: Boolean,
    stopEnabled: Boolean,
    onRowClick: () -> Unit,
    onConfigure: () -> Unit,
    onStart: () -> Unit,
    onOpen: () -> Unit,
    onStop: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val cardModifier = if (isActive) {
        modifier.border(
            width = 1.5.dp,
            color = MiuixTheme.colorScheme.primary,
            shape = RoundedCornerShape(CardDefaults.CornerRadius),
        )
    } else {
        modifier
    }
    Card(modifier = cardModifier) {
        BasicComponent(
            title = profile,
            summary = summary,
            onClick = onRowClick,
            endActions = {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (isActive) {
                        ProfileActionIconButton(
                            iconRes = LucideR.drawable.lucide_ic_square,
                            contentDescription = stringResource(R.string.workspace_stop),
                            enabled = stopEnabled,
                            tint = MiuixTheme.colorScheme.error,
                            onClick = onStop,
                        )
                        ProfileActionIconButton(
                            iconRes = LucideR.drawable.lucide_ic_settings,
                            contentDescription = stringResource(R.string.workspace_configure),
                            tint = MiuixTheme.colorScheme.onSurfaceVariantActions,
                            onClick = onConfigure,
                        )
                        ProfileActionIconButton(
                            iconRes = LucideR.drawable.lucide_ic_external_link,
                            contentDescription = stringResource(R.string.workspace_open),
                            tint = MiuixTheme.colorScheme.primary,
                            onClick = onOpen,
                        )
                    } else {
                        ProfileActionIconButton(
                            iconRes = LucideR.drawable.lucide_ic_settings,
                            contentDescription = stringResource(R.string.workspace_configure),
                            tint = MiuixTheme.colorScheme.onSurfaceVariantActions,
                            onClick = onConfigure,
                        )
                        ProfileActionIconButton(
                            iconRes = LucideR.drawable.lucide_ic_play,
                            contentDescription = stringResource(R.string.workspace_start),
                            enabled = startEnabled,
                            tint = MiuixTheme.colorScheme.primary,
                            onClick = onStart,
                        )
                    }
                }
            },
        )
    }
}

@Composable
internal fun ProfileActionIconButton(
    @DrawableRes iconRes: Int,
    contentDescription: String,
    tint: Color,
    onClick: () -> Unit,
    enabled: Boolean = true,
) {
    val shape = RoundedCornerShape(10.dp)
    val backgroundColor = if (enabled) {
        MiuixTheme.colorScheme.secondaryVariant
    } else {
        MiuixTheme.colorScheme.disabledSecondaryVariant
    }
    val borderColor = if (enabled) {
        MiuixTheme.colorScheme.dividerLine
    } else {
        MiuixTheme.colorScheme.dividerLine.copy(alpha = 0.5f)
    }
    IconButton(
        onClick = onClick,
        enabled = enabled,
        modifier = Modifier
            .size(36.dp)
            .clip(shape)
            .background(backgroundColor)
            .border(1.dp, borderColor, shape),
    ) {
        Icon(
            painter = painterResource(id = iconRes),
            contentDescription = contentDescription,
            tint = if (enabled) tint else MiuixTheme.colorScheme.disabledOnSecondaryVariant,
            modifier = Modifier.size(18.dp),
        )
    }
}
