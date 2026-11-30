package alyac.android.ssalsurface.ui.images

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import android.text.format.Formatter
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import alyac.android.ssalsurface.CliResult
import alyac.android.ssalsurface.R
import alyac.android.ssalsurface.SsalCliBridge
import alyac.android.ssalsurface.SsalImageInfo
import alyac.android.ssalsurface.SsalStatus
import alyac.android.ssalsurface.ui.components.ManagerScaffold
import alyac.android.ssalsurface.ui.components.RefreshIconButton
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import top.yukonga.miuix.kmp.basic.BasicComponent
import top.yukonga.miuix.kmp.basic.ButtonDefaults
import top.yukonga.miuix.kmp.basic.Card
import top.yukonga.miuix.kmp.basic.SmallTitle
import top.yukonga.miuix.kmp.basic.Text
import top.yukonga.miuix.kmp.basic.TextButton
import top.yukonga.miuix.kmp.basic.TextField
import top.yukonga.miuix.kmp.theme.MiuixTheme

private val IMAGE_NAME_REGEX = Regex("^[A-Za-z0-9_-]{1,64}$")

private data class PickedDocumentInfo(
    val displayName: String,
    val sizeBytes: Long?,
    val suggestedImageName: String,
)

private fun queryPickedDocument(context: Context, uri: Uri): PickedDocumentInfo {
    var displayName: String? = null
    var sizeBytes: Long? = null
    runCatching {
        context.contentResolver.query(
            uri,
            arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
            null,
            null,
            null,
        )?.use { cursor ->
            if (cursor.moveToFirst()) {
                val nameIndex = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (nameIndex >= 0 && !cursor.isNull(nameIndex)) {
                    displayName = cursor.getString(nameIndex)
                }
                val sizeIndex = cursor.getColumnIndex(OpenableColumns.SIZE)
                if (sizeIndex >= 0 && !cursor.isNull(sizeIndex)) {
                    sizeBytes = cursor.getLong(sizeIndex).takeIf { it >= 0L }
                }
            }
        }
    }
    val resolvedName = displayName?.takeIf { it.isNotBlank() }
        ?: uri.lastPathSegment?.substringAfterLast('/')
        ?: "system.img"
    val base = resolvedName
        .replace(Regex("\\.(img|raw)$", RegexOption.IGNORE_CASE), "")
        .replace(Regex("[^A-Za-z0-9_-]+"), "_")
        .trim('_')
        .take(64)
        .ifEmpty { "lineage" }
    return PickedDocumentInfo(
        displayName = resolvedName,
        sizeBytes = sizeBytes,
        suggestedImageName = base,
    )
}

@Composable
internal fun ImagesScreen(
    openDrawer: (() -> Unit)?,
    relayConnected: Boolean,
    status: SsalStatus?,
    onRefresh: () -> Unit,
    onOpenImageDetail: (SsalImageInfo) -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val images = status?.images.orEmpty()
    val lastAddJob = status?.lastJob?.takeIf { it.operation == "add" }
    val addJobRunning = lastAddJob?.status == "running"

    var selectedUri by remember { mutableStateOf<Uri?>(null) }
    var importing by remember { mutableStateOf(false) }
    var importError by remember { mutableStateOf<String?>(null) }

    val pickerLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenDocument(),
    ) { uri ->
        if (uri != null) {
            selectedUri = uri
            importError = null
        }
    }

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
                            summary = stringResource(R.string.images_import_summary),
                            onClick = {
                                if (!addJobRunning) pickerLauncher.launch(arrayOf("*/*"))
                            },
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

            if (lastAddJob != null) {
                item {
                    val targetName = lastAddJob.imageName ?: "image"
                    val (jobTitle, jobSummary) = when (lastAddJob.status) {
                        "running" -> stringResource(R.string.images_import_running, targetName) to
                            stringResource(R.string.images_import_running_summary)
                        "completed" -> stringResource(R.string.images_import_completed, targetName) to
                            (lastAddJob.message ?: "")
                        else -> stringResource(R.string.images_import_failed, targetName) to
                            (lastAddJob.message ?: "")
                    }
                    Card(modifier = Modifier.fillMaxWidth()) {
                        BasicComponent(
                            title = jobTitle,
                            summary = jobSummary,
                        )
                    }
                }
            }

            item {
                SmallTitle(text = stringResource(R.string.images_import_section))
                Card(modifier = Modifier.fillMaxWidth()) {
                    Column(
                        modifier = Modifier.padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Text(
                            text = stringResource(R.string.images_import_title),
                            style = MiuixTheme.textStyles.title4,
                        )
                        Text(
                            text = stringResource(R.string.images_import_summary),
                            color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
                        )
                        TextButton(
                            text = stringResource(R.string.images_import_action),
                            onClick = { pickerLauncher.launch(arrayOf("*/*")) },
                            enabled = relayConnected && !addJobRunning && !importing,
                            colors = ButtonDefaults.textButtonColorsPrimary(),
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }
            }
        }
    }

    val uriToImport = selectedUri
    if (uriToImport != null) {
        val docInfo = remember(uriToImport) { queryPickedDocument(context, uriToImport) }
        ImportImageDialog(
            docInfo = docInfo,
            importing = importing,
            error = importError,
            onDismiss = {
                if (!importing) selectedUri = null
            },
            onImport = { imageName ->
                scope.launch {
                    importing = true
                    importError = null
                    val result = withContext(Dispatchers.IO) {
                        runCatching {
                            context.contentResolver.openFileDescriptor(uriToImport, "r")?.use { pfd ->
                                SsalCliBridge.addImageFd(imageName, pfd.fileDescriptor)
                            } ?: CliResult(
                                ok = false,
                                code = 1,
                                stdout = "",
                                stderr = "Unable to open selected file",
                            )
                        }.getOrElse { e ->
                            CliResult(
                                ok = false,
                                code = 1,
                                stdout = "",
                                stderr = e.message ?: "Failed to open selected file",
                            )
                        }
                    }
                    importing = false
                    if (result.ok) {
                        selectedUri = null
                        onRefresh()
                    } else {
                        importError = result.summary
                    }
                }
            },
        )
    }
}

@Composable
private fun ImportImageDialog(
    docInfo: PickedDocumentInfo,
    importing: Boolean,
    error: String?,
    onDismiss: () -> Unit,
    onImport: (imageName: String) -> Unit,
) {
    val context = LocalContext.current
    var imageName by remember(docInfo) { mutableStateOf(docInfo.suggestedImageName) }
    val trimmed = imageName.trim()
    val nameValid = IMAGE_NAME_REGEX.matches(trimmed)

    Dialog(onDismissRequest = onDismiss) {
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(20.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(
                    text = stringResource(R.string.images_import_dialog_title),
                    style = MiuixTheme.textStyles.title3,
                )
                val sizeLabel = docInfo.sizeBytes?.let {
                    " (${Formatter.formatShortFileSize(context, it)})"
                }.orEmpty()
                Text(
                    text = "${docInfo.displayName}$sizeLabel",
                    color = MiuixTheme.colorScheme.onSurfaceVariantSummary,
                )
                TextField(
                    value = imageName,
                    onValueChange = { imageName = it },
                    label = stringResource(R.string.images_import_name_label),
                    singleLine = true,
                    enabled = !importing,
                    modifier = Modifier.fillMaxWidth(),
                )
                if (!nameValid && trimmed.isNotEmpty()) {
                    Text(
                        text = stringResource(R.string.images_import_name_invalid),
                        color = MiuixTheme.colorScheme.error,
                    )
                }
                error?.let {
                    Text(
                        text = it,
                        color = MiuixTheme.colorScheme.error,
                    )
                }
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    TextButton(
                        text = stringResource(R.string.profiles_cancel_action),
                        onClick = onDismiss,
                        enabled = !importing,
                        modifier = Modifier.weight(1f),
                    )
                    TextButton(
                        text = stringResource(R.string.images_import_confirm),
                        onClick = { onImport(trimmed) },
                        enabled = !importing && nameValid,
                        colors = ButtonDefaults.textButtonColorsPrimary(),
                        modifier = Modifier.weight(1f),
                    )
                }
            }
        }
    }
}
