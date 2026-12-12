package com.zerobits.zdesk

import android.media.MediaCodecList
import android.media.MediaFormat
import android.os.Build
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp

internal data class StreamResolution(val label: String, val width: Int, val height: Int) {
    fun supported(): Boolean {
        if (height <= 1080) return true
        if (BuildConfig.DEBUG && Build.MODEL.contains("WayDroid", ignoreCase = true)) return false
        val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, width, height).apply {
            setInteger(MediaFormat.KEY_FRAME_RATE, 30)
        }
        return runCatching {
            MediaCodecList(MediaCodecList.REGULAR_CODECS).findDecoderForFormat(format) != null
        }.getOrDefault(false)
    }

    companion object {
        val choices = listOf(
            StreamResolution("Host default", 0, 0),
            StreamResolution("540p", 960, 540),
            StreamResolution("720p", 1280, 720),
            StreamResolution("1080p", 1920, 1080),
            StreamResolution("1440p", 2560, 1440),
            StreamResolution("4K UHD", 3840, 2160),
        )
    }
}

@Composable
internal fun StreamResolutionDialog(
    selected: Int,
    width: Int,
    height: Int,
    close: () -> Unit,
    select: (Int) -> Unit,
) {
    val supported = remember { StreamResolution.choices.associateWith { it.supported() } }
    AlertDialog(
        onDismissRequest = close,
        title = { Text("Stream resolution") },
        text = {
            Column(
                Modifier.heightIn(max = 318.dp).verticalScroll(rememberScrollState()).selectableGroup(),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text("Currently streaming ${width} × ${height}", color = MaterialTheme.colorScheme.onSurfaceVariant)
                for (choice in StreamResolution.choices) {
                    val enabled = supported.getValue(choice)
                    val active = selected == choice.height
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 48.dp)
                            .selectable(active, enabled = enabled, role = Role.RadioButton) { select(choice.height) },
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        RadioButton(selected = active, onClick = null, enabled = enabled)
                        Column {
                            Text(choice.label, color = if (enabled) MaterialTheme.colorScheme.onSurface
                                else MaterialTheme.colorScheme.onSurfaceVariant)
                            if (!enabled) Text("Decoder unavailable on this device", style = MaterialTheme.typography.bodySmall)
                        }
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = close) { Text("Close") } },
    )
}
