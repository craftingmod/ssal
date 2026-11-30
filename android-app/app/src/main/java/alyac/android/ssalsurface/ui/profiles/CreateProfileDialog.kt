package alyac.android.ssalsurface.ui.profiles

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import alyac.android.ssalsurface.R
import alyac.android.ssalsurface.SsalImageInfo
import top.yukonga.miuix.kmp.basic.BasicComponent
import top.yukonga.miuix.kmp.basic.ButtonDefaults
import top.yukonga.miuix.kmp.basic.Card
import top.yukonga.miuix.kmp.basic.SmallTitle
import top.yukonga.miuix.kmp.basic.Text
import top.yukonga.miuix.kmp.basic.TextButton
import top.yukonga.miuix.kmp.basic.TextField
import top.yukonga.miuix.kmp.theme.MiuixTheme

@Composable
internal fun CreateProfileDialog(
    images: List<SsalImageInfo>,
    creating: Boolean,
    error: String?,
    onDismiss: () -> Unit,
    onCreate: (imageName: String, profileName: String) -> Unit,
) {
    var selectedImage by remember(images) { mutableStateOf(images.firstOrNull()?.name.orEmpty()) }
    var profileName by remember { mutableStateOf("") }

    Dialog(onDismissRequest = onDismiss) {
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(20.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(
                    text = stringResource(R.string.profiles_add_title),
                    style = MiuixTheme.textStyles.title3,
                )
                SmallTitle(text = stringResource(R.string.profiles_select_image))
                images.forEach { image ->
                    val selected = image.name == selectedImage
                    BasicComponent(
                        title = if (selected) "✓ ${image.name}" else image.name,
                        summary = image.path,
                        onClick = { selectedImage = image.name },
                    )
                }
                TextField(
                    value = profileName,
                    onValueChange = { profileName = it },
                    label = stringResource(R.string.manager_profile_label),
                    singleLine = true,
                    enabled = !creating,
                    modifier = Modifier.fillMaxWidth(),
                )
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
                        enabled = !creating,
                        modifier = Modifier.weight(1f),
                    )
                    TextButton(
                        text = stringResource(R.string.profiles_create_action),
                        onClick = { onCreate(selectedImage, profileName) },
                        enabled = !creating && selectedImage.isNotEmpty(),
                        colors = ButtonDefaults.textButtonColorsPrimary(),
                        modifier = Modifier.weight(1f),
                    )
                }
            }
        }
    }
}
