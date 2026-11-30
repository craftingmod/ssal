package alyac.android.ssalsurface.ui.components

import android.content.Context
import android.net.Uri
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import alyac.android.ssalsurface.R
import top.yukonga.miuix.kmp.basic.ButtonDefaults
import top.yukonga.miuix.kmp.basic.Card
import top.yukonga.miuix.kmp.basic.Text
import top.yukonga.miuix.kmp.basic.TextButton
import top.yukonga.miuix.kmp.theme.MiuixTheme

internal sealed interface ModuleCheckIssue {
    data object NotInstalled : ModuleCheckIssue
    data class VersionMismatch(val installed: String, val expected: String) : ModuleCheckIssue
}

internal fun exportSsalModuleZip(context: Context, uri: Uri): Result<Unit> = runCatching {
    context.assets.open("ssal-module.zip").use { input ->
        val output = context.contentResolver.openOutputStream(uri)
            ?: error("unable to open destination")
        output.use { out ->
            input.copyTo(out)
        }
    }
}

internal fun parseSsalVersionNumber(raw: String?): String? =
    raw?.trim()?.removePrefix("ssal ")?.trim()?.takeIf { it.isNotEmpty() }

@Composable
internal fun ModuleInstallDialog(
    issue: ModuleCheckIssue,
    exporting: Boolean,
    exportStatus: String?,
    exportError: Boolean,
    onDismiss: () -> Unit,
    onExportZip: () -> Unit,
) {
    val title = when (issue) {
        ModuleCheckIssue.NotInstalled -> stringResource(R.string.module_dialog_not_installed_title)
        is ModuleCheckIssue.VersionMismatch -> stringResource(R.string.module_dialog_mismatch_title)
    }
    val message = when (issue) {
        ModuleCheckIssue.NotInstalled -> stringResource(R.string.module_dialog_not_installed_message)
        is ModuleCheckIssue.VersionMismatch -> stringResource(
            R.string.module_dialog_mismatch_message,
            issue.installed,
            issue.expected,
        )
    }

    Dialog(onDismissRequest = { if (!exporting) onDismiss() }) {
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(20.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(
                    text = title,
                    style = MiuixTheme.textStyles.title3,
                )
                Text(
                    text = message,
                    style = MiuixTheme.textStyles.body2,
                )
                exportStatus?.let { status ->
                    Text(
                        text = status,
                        style = MiuixTheme.textStyles.body2,
                        color = if (exportError) {
                            MiuixTheme.colorScheme.error
                        } else {
                            MiuixTheme.colorScheme.primary
                        },
                    )
                }
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    TextButton(
                        text = stringResource(R.string.module_dialog_later),
                        onClick = onDismiss,
                        enabled = !exporting,
                        modifier = Modifier.weight(1f),
                    )
                    TextButton(
                        text = if (exporting) {
                            stringResource(R.string.settings_export_module_exporting)
                        } else {
                            stringResource(R.string.module_dialog_export_zip)
                        },
                        onClick = onExportZip,
                        enabled = !exporting,
                        colors = ButtonDefaults.textButtonColorsPrimary(),
                        modifier = Modifier.weight(1f),
                    )
                }
            }
        }
    }
}
