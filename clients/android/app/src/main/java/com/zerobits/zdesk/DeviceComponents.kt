package com.zerobits.zdesk

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

internal enum class DeviceGlyph {
    Display, Search, Add, Arrow, Chevron, Clock, Settings, Play, Terminal, Folder, Pulse, Shield, Palette,
}

@Composable
internal fun DeviceList(devices: List<HostDevice>, highlightFirst: Boolean, open: (HostDevice) -> Unit) {
    Column {
        devices.forEachIndexed { index, device ->
            val highlighted = index == 0 && highlightFirst
            DeviceRow(device.title, device.address, DeviceGlyph.Display, highlighted = highlighted) { open(device) }
            if (!highlighted) DeviceDivider()
        }
    }
}

@Composable
internal fun SettingsGroup(content: @Composable () -> Unit) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer, shape = MaterialTheme.shapes.large,
    ) { Column(Modifier.fillMaxWidth().padding(horizontal = 8.dp)) { content() } }
}

@Composable
internal fun DeviceDivider() = HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)

@Composable
internal fun DeviceRow(
    title: String,
    detail: String?,
    glyph: DeviceGlyph,
    highlighted: Boolean = false,
    enabled: Boolean = true,
    action: () -> Unit,
) {
    val shape = if (highlighted) MaterialTheme.shapes.large else RoundedCornerShape(4.dp)
    Surface(
        onClick = action, enabled = enabled, shape = shape,
        color = if (highlighted) MaterialTheme.colorScheme.surfaceContainerHigh else Color.Transparent,
        modifier = Modifier.fillMaxWidth().then(if (highlighted) Modifier.border(
            1.dp, MaterialTheme.colorScheme.outlineVariant, shape,
        ) else Modifier),
    ) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 52.dp).padding(horizontal = 12.dp, vertical = 11.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            val muted = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = if (enabled) 1f else 0.55f)
            DeviceIcon(glyph, color = muted)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(title, style = MaterialTheme.typography.titleMedium,
                    color = if (enabled) MaterialTheme.colorScheme.onSurface else muted)
                detail?.let {
                    Text(it, color = muted, style = MaterialTheme.typography.bodyMedium,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
            DeviceIcon(DeviceGlyph.Chevron, Modifier.size(18.dp), muted)
        }
    }
}

@Composable
internal fun DeviceIconButton(glyph: DeviceGlyph, label: String, action: () -> Unit) {
    IconButton(onClick = action, modifier = Modifier.semantics { contentDescription = label }) {
        DeviceIcon(glyph)
    }
}

@Composable
internal fun DeviceIcon(
    glyph: DeviceGlyph,
    modifier: Modifier = Modifier.size(24.dp),
    color: Color = MaterialTheme.colorScheme.onSurface,
) {
    Canvas(modifier) {
        scale(size.width / 24f, size.height / 24f, Offset.Zero) {
            val stroke = 1.7f
            fun line(x: Number, y: Number, toX: Number, toY: Number) =
                drawLine(color, Offset(x.toFloat(), y.toFloat()), Offset(toX.toFloat(), toY.toFloat()), stroke, StrokeCap.Round)
            fun points(vararg coords: Number) = (0 until coords.size - 2 step 2).forEach { i ->
                line(coords[i], coords[i + 1], coords[i + 2], coords[i + 3])
            }
            fun circle(x: Number, y: Number, radius: Float) =
                drawCircle(color, radius, Offset(x.toFloat(), y.toFloat()), style = Stroke(stroke))
            when (glyph) {
                DeviceGlyph.Display -> {
                    drawRoundRect(color, Offset(3f, 4f), Size(18f, 12f),
                        androidx.compose.ui.geometry.CornerRadius(2f), style = Stroke(stroke))
                    points(12, 16, 12, 21)
                    points(7, 21, 17, 21)
                }
                DeviceGlyph.Search -> {
                    circle(10, 10, 6.4f)
                    points(15, 15, 21, 21)
                }
                DeviceGlyph.Add -> {
                    points(12, 4, 12, 20)
                    points(4, 12, 20, 12)
                }
                DeviceGlyph.Arrow -> {
                    points(12, 5, 5, 12, 12, 19)
                    points(5, 12, 21, 12)
                }
                DeviceGlyph.Chevron -> points(9, 5, 16, 12, 9, 19)
                DeviceGlyph.Clock -> {
                    circle(12, 12, 8.6f)
                    points(12, 7, 12, 12, 16, 14)
                }
                DeviceGlyph.Settings -> {
                    circle(12, 12, 7f)
                    circle(12, 12, 2.7f)
                    points(12, 3, 12, 5)
                    points(12, 19, 12, 21)
                    points(3, 12, 5, 12)
                    points(19, 12, 21, 12)
                    points(5.5, 5.5, 7, 7)
                    points(17, 17, 18.5, 18.5)
                    points(5.5, 18.5, 7, 17)
                    points(17, 7, 18.5, 5.5)
                }
                DeviceGlyph.Play -> points(8, 4, 20, 12, 8, 20, 8, 4)
                DeviceGlyph.Terminal -> {
                    points(4, 6, 10, 12, 4, 18)
                    points(12, 18, 21, 18)
                }
                DeviceGlyph.Folder -> {
                    points(3, 19, 3, 6, 9, 6, 11, 8, 21, 8, 21, 19, 3, 19)
                    points(3, 10, 21, 10)
                }
                DeviceGlyph.Pulse -> points(2, 12, 7, 12, 10, 5, 14, 19, 17, 12, 22, 12)
                DeviceGlyph.Shield -> {
                    points(12, 3, 20, 6, 19, 15, 16, 19, 12, 21, 8, 19, 5, 15, 4, 6, 12, 3)
                    points(8, 12, 11, 15, 16, 10)
                }
                DeviceGlyph.Palette -> {
                    circle(12, 12, 8.6f)
                    for ((x, y) in listOf(8 to 10, 12 to 7, 16 to 10, 8 to 15))
                        drawCircle(color, 1.2f, Offset(x.toFloat(), y.toFloat()))
                }
            }
        }
    }
}

internal val HostDevice.title: String get() = name.ifBlank { "Linux host" }
