package com.zerobits.zdesk

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp

internal enum class SessionGlyph {
    Keyboard, Fullscreen, Pointer, Reset, File, Home, Clipboard, More,
}

@Composable
internal fun SessionIcon(
    glyph: SessionGlyph, modifier: Modifier = Modifier, tint: Color = MaterialTheme.colorScheme.onSurface,
) {
    Canvas(modifier.size(22.dp)) {
        val unit = size.minDimension / 24
        val stroke = 1.8f * unit
        fun point(x: Float, y: Float) = Offset(x * unit, y * unit)
        fun line(x: Float, y: Float, toX: Float, toY: Float) {
            drawLine(tint, point(x, y), point(toX, toY), stroke, StrokeCap.Round)
        }
        fun rect(x: Float, y: Float, w: Float, h: Float, radius: Float = 2f) {
            drawRoundRect(tint, point(x, y), Size(w * unit, h * unit), CornerRadius(radius * unit), style = Stroke(stroke))
        }
        when (glyph) {
            SessionGlyph.Keyboard -> {
                rect(2f, 5f, 20f, 14f)
                for (y in listOf(9f, 12f)) {
                    for (x in listOf(6f, 10f, 14f, 18f)) {
                        drawCircle(tint, 0.9f * unit, point(x, y))
                    }
                }
                line(8f, 15.5f, 16f, 15.5f)
            }
            SessionGlyph.Fullscreen -> {
                for (x in listOf(4f, 20f)) for (y in listOf(4f, 20f)) {
                    line(x, y, if (x == 4f) 9f else 15f, y)
                    line(x, y, x, if (y == 4f) 9f else 15f)
                }
            }
            SessionGlyph.Pointer -> {
                rect(6f, 2f, 12f, 20f, 6f)
                line(6f, 10f, 18f, 10f)
                line(12f, 3f, 12f, 10f)
            }
            SessionGlyph.Reset -> {
                line(5f, 12f, 19f, 12f)
                line(12f, 5f, 12f, 19f)
                line(5f, 12f, 8f, 9f)
                line(5f, 12f, 8f, 15f)
                line(19f, 12f, 16f, 9f)
                line(19f, 12f, 16f, 15f)
                line(12f, 5f, 9f, 8f)
                line(12f, 5f, 15f, 8f)
                line(12f, 19f, 9f, 16f)
                line(12f, 19f, 15f, 16f)
            }
            SessionGlyph.File -> {
                rect(5f, 3f, 14f, 18f)
                line(8f, 11f, 16f, 11f)
                line(8f, 15f, 16f, 15f)
            }
            SessionGlyph.Home -> {
                line(2f, 10f, 12f, 3f)
                line(12f, 3f, 22f, 10f)
                line(5f, 8f, 5f, 20f)
                line(5f, 20f, 19f, 20f)
                line(19f, 20f, 19f, 8f)
            }
            SessionGlyph.Clipboard -> {
                rect(5f, 5f, 14f, 17f)
                rect(9f, 2f, 6f, 6f)
                line(8f, 12f, 16f, 12f)
                line(8f, 16f, 16f, 16f)
            }
            SessionGlyph.More -> {
                for (x in listOf(5f, 12f, 19f)) drawCircle(tint, 1.5f * unit, point(x, 12f))
            }
        }
    }
}

@Composable
internal fun SessionIconButton(
    glyph: SessionGlyph, label: String, tint: Color = MaterialTheme.colorScheme.onSurface, onClick: () -> Unit,
) {
    IconButton(onClick = onClick, modifier = Modifier.semantics { contentDescription = label }) {
        SessionIcon(glyph, tint = tint)
    }
}

@Composable
internal fun SessionWaiting(
    deviceName: String, reconnecting: Boolean, retryAttempt: Int, phoneOnline: Boolean, phoneInternet: Boolean?,
    cancel: () -> Unit,
) {
    Column(
        Modifier.fillMaxSize().safeDrawingPadding().padding(horizontal = 24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Column(
            Modifier.weight(1f).widthIn(max = 420.dp).fillMaxWidth().verticalScroll(rememberScrollState()).padding(16.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
        ) {
            DeviceIcon(DeviceGlyph.Display, Modifier.size(66.dp), MaterialTheme.colorScheme.primary)
            Text(
                when {
                    !phoneOnline -> "Phone is offline"
                    reconnecting && phoneInternet == true -> "Laptop unreachable"
                    reconnecting -> "Reconnecting…"
                    else -> "Connecting…"
                },
                color = if (!phoneOnline || reconnecting) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface,
                style = MaterialTheme.typography.headlineSmall, textAlign = TextAlign.Center,
            )
            Text(
                when {
                    !phoneOnline -> "ZDesk will reconnect when the phone has a network again."
                    reconnecting && phoneInternet == false ->
                        "The phone has a network. Android hasn’t verified its internet access. ZDesk will keep trying to reach $deviceName."
                    reconnecting -> "ZDesk will keep trying to reach $deviceName. Check the laptop or its network if the interruption continues."
                    else -> "Authenticating $deviceName."
                },
                textAlign = TextAlign.Center, color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp)
            if (phoneOnline && reconnecting && retryAttempt >= 2) {
                Text("Retry attempt $retryAttempt", style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        OutlinedButton(onClick = cancel, modifier = Modifier.widthIn(max = 420.dp).fillMaxWidth().padding(vertical = 8.dp)) {
            Text("Cancel")
        }
    }
}

@Composable
internal fun DiagnosticRow(label: String, value: String) {
    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
    Row(
        Modifier.fillMaxWidth().semantics(mergeDescendants = true) { contentDescription = "$label · $value" }
            .padding(vertical = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(value, Modifier.weight(1.35f), style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.End)
    }
}
