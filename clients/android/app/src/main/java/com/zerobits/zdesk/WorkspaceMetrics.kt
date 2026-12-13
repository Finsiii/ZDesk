package com.zerobits.zdesk

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import java.util.Locale
import org.json.JSONObject

@Composable
internal fun MetricsPage(sample: JSONObject?, processes: JSONObject?, readProcesses: () -> Unit) {
    if (sample == null) {
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(12.dp)) {
                CircularProgressIndicator()
                Text("Reading host metrics…", style = MaterialTheme.typography.bodyMedium)
            }
        }
        return
    }
    var showCores by rememberSaveable { mutableStateOf(false) }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val wide = maxWidth >= 520.dp
        LazyColumn(
            Modifier.fillMaxSize(),
            contentPadding = PaddingValues(bottom = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item("resources") {
                if (wide) {
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        ProcessorSection(sample, showCores, { showCores = !showCores }, Modifier.weight(1f))
                        MemorySection(sample, Modifier.weight(1f))
                    }
                } else {
                    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        ProcessorSection(sample, showCores, { showCores = !showCores })
                        MemorySection(sample)
                    }
                }
            }
            item("sensors") { SensorsSection(sample) }
            item("processes") { ProcessesSection(processes, readProcesses) }
            item("storage") { StorageSection(sample.optJSONObject("storage")) }
            item("network") { NetworkSection(sample) }
            item("power") { PowerSection(sample.optJSONObject("battery")) }
            item("system") { SystemSection(sample) }
        }
    }
}

@Composable
private fun ProcessesSection(sample: JSONObject?, refresh: () -> Unit) {
    var expanded by rememberSaveable { mutableStateOf(false) }
    MetricsSection("Processes by memory") {
        Row {
            TextButton(onClick = {
                expanded = true
                refresh()
            }) {
                Text(if (expanded && sample != null) "Refresh processes" else "Read processes")
            }
            if (expanded) TextButton(onClick = { expanded = false }) { Text("Hide processes") }
        }
        if (expanded && sample?.optBoolean("ok") == false) {
            Text("The host could not provide a process list.", style = MaterialTheme.typography.bodyMedium)
        } else if (expanded && sample != null) {
            val rows = sample.objects("processes")
            if (rows.isEmpty()) Text("No processes available for the host account.")
            for (row in rows) {
                val pid = row.optInt("pid")
                val name = row.optString("name").ifBlank { "Process" }
                val memory = row.optLong("rss_kib") * 1024.0
                MetricRow("$name · $pid", bytes(memory))
            }
            if (sample.optBoolean("scanned_limit_reached")) Text("Showing a partial sample.")
        }
    }
}

@Composable
private fun ProcessorSection(sample: JSONObject, showCores: Boolean, toggleCores: () -> Unit, modifier: Modifier = Modifier) {
    val usage = sample.number("cpu_percent")
    val cores = sample.objects("cpu_cores")
    MetricsSection("Processor", modifier) {
        MetricLevel("CPU usage", usage?.let(::percent) ?: "Sampling…", usage?.div(100.0))
        sample.positive("logical_cpus")?.let { MetricRow("Logical processors", it.toString()) }
        val loads = listOf("load_1", "load_5", "load_15").map { sample.number(it) }
        if (loads.any { it != null }) {
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
            Text("Load average", style = MaterialTheme.typography.labelLarge)
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                for ((index, label) in listOf("1 min", "5 min", "15 min").withIndex()) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(loads[index]?.let { decimal(it, 2) } ?: "—", style = MaterialTheme.typography.titleMedium)
                        Text(label, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
        }
        if (cores.isNotEmpty()) {
            TextButton(onClick = toggleCores) { Text(if (showCores) "Hide per-core usage" else "Show per-core usage") }
            if (showCores) {
                cores.chunked(2).forEach { pair ->
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        pair.forEach { core ->
                            val cpu = core.number("percent")
                            Column(Modifier.weight(1f)) {
                                MetricLevel("CPU ${core.optInt("id")}", cpu?.let(::percent) ?: "Sampling…", cpu?.div(100.0))
                            }
                        }
                        if (pair.size == 1) Box(Modifier.weight(1f))
                    }
                }
                val total = sample.optInt("logical_cpus")
                if (total > cores.size) {
                    Text("Showing ${cores.size} of $total logical processors", style = MaterialTheme.typography.bodySmall)
                }
            }
        }
    }
}

@Composable
private fun MemorySection(sample: JSONObject, modifier: Modifier = Modifier) {
    MetricsSection("Memory", modifier) {
        val total = sample.positive("memory_total_kib")
        val available = sample.count("memory_available_kib")
        if (total != null && available != null) {
            val used = (total - available).coerceIn(0L, total)
            MetricLevel("RAM used", "${bytes(used * 1024.0)} of ${bytes(total * 1024.0)}", used.toDouble() / total)
            MetricRow("Available", bytes(available.coerceAtMost(total) * 1024.0))
        } else {
            Text("Memory data unavailable", style = MaterialTheme.typography.bodyMedium)
        }
        val swapTotal = sample.count("swap_total_kib")
        val swapFree = sample.count("swap_free_kib")
        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        when {
            swapTotal == 0L -> MetricRow("Swap", "Disabled")
            swapTotal != null && swapFree != null -> {
                val used = (swapTotal - swapFree).coerceIn(0L, swapTotal)
                MetricLevel("Swap used", "${bytes(used * 1024.0)} of ${bytes(swapTotal * 1024.0)}", used.toDouble() / swapTotal)
            }
            else -> MetricRow("Swap", "Unavailable")
        }
    }
}

@Composable
private fun StorageSection(storage: JSONObject?) {
    val total = storage?.positive("total_bytes")
    val used = storage?.count("used_bytes")
    val available = storage?.count("available_bytes")
    MetricsSection("System storage") {
        if (total != null && used != null) {
            MetricLevel("Root filesystem used", "${bytes(used.toDouble())} of ${bytes(total.toDouble())}", used.toDouble() / total)
            available?.let { MetricRow("Available to users", bytes(it.toDouble())) }
        } else {
            Text("Storage data unavailable", style = MaterialTheme.typography.bodyMedium)
        }
    }
}

@Composable
private fun NetworkSection(sample: JSONObject) {
    val interfaces = sample.objects("network")
    MetricsSection("Network traffic") {
        if (interfaces.isEmpty()) {
            Text("Network data unavailable", style = MaterialTheme.typography.bodyMedium)
        }
        interfaces.forEachIndexed { index, item ->
            if (index > 0) HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
            Text(item.optString("name"), style = MaterialTheme.typography.titleSmall)
            MetricRow("Receive", item.count("rx_bytes_per_second")?.let { "${bytes(it.toDouble())}/s" } ?: "Sampling…")
            MetricRow("Send", item.count("tx_bytes_per_second")?.let { "${bytes(it.toDouble())}/s" } ?: "Sampling…")
        }
    }
}

@Composable
private fun SensorsSection(sample: JSONObject) {
    val cpu = sample.optJSONObject("cpu_temperature")
    val gpu = sample.optJSONObject("gpu_temperature")
    val fans = sample.objects("fans")
    val temperatures = sample.objects("temperatures").filter { sensor ->
        val label = sensor.optString("label")
        label != cpu?.optString("label") && label != gpu?.optString("label")
    }
    fun degrees(sensor: JSONObject?) = sensor?.number("celsius")?.let { "${decimal(it, 1)} °C" }
    MetricsSection("Temperatures and fans") {
        MetricRow("CPU temperature", degrees(cpu) ?: "Unavailable")
        MetricRow("GPU temperature", degrees(gpu) ?: "Unavailable")
        if (fans.isEmpty()) MetricRow("Fan speed", "Unavailable")
        fans.forEach { fan ->
            fan.count("rpm")?.let { rpm -> MetricRow("Fan · ${fan.optString("label")}", "$rpm RPM") }
        }
        if (temperatures.isNotEmpty()) {
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
            temperatures.forEach { sensor ->
                degrees(sensor)?.let { MetricRow(sensor.optString("label"), it) }
            }
        }
    }
}

@Composable
private fun PowerSection(battery: JSONObject?) {
    MetricsSection("Power") {
        val charge = battery?.number("percent")
        if (charge != null) {
            MetricLevel(
                "Battery",
                listOfNotNull(percent(charge, 0), battery?.optString("status")?.takeIf { it.isNotBlank() }).joinToString(" · "),
                charge / 100.0,
            )
        } else {
            MetricRow("Battery", "Unavailable")
        }
    }
}

@Composable
private fun SystemSection(sample: JSONObject) {
    MetricsSection("System") {
        sample.count("uptime_seconds")?.let { MetricRow("Uptime", uptime(it)) }
        if (!sample.isNull("kernel_release")) MetricRow("Kernel", sample.optString("kernel_release"))
        if (!sample.isNull("architecture")) MetricRow("Architecture", sample.optString("architecture"))
        sample.positive("total_tasks")?.let { total ->
            MetricRow("Tasks", sample.count("runnable_tasks")?.let { "$it runnable of $total" } ?: total.toString())
        }
    }
}

@Composable
private fun MetricsSection(title: String, modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = MaterialTheme.shapes.large,
        color = MaterialTheme.colorScheme.surfaceContainer,
    ) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(9.dp)) {
            Text(title, style = MaterialTheme.typography.titleMedium)
            content()
        }
    }
}

@Composable
private fun MetricLevel(label: String, value: String, fraction: Double?) {
    MetricRow(label, value)
    fraction?.let {
        LinearProgressIndicator(
            progress = { it.toFloat().coerceIn(0f, 1f) },
            modifier = Modifier.fillMaxWidth(),
            trackColor = MaterialTheme.colorScheme.surfaceContainerHighest,
        )
    }
}

@Composable
private fun MetricRow(label: String, value: String) {
    Row(
        Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(
            value, Modifier.weight(1f), style = MaterialTheme.typography.labelLarge.copy(fontFeatureSettings = "tnum"),
            textAlign = TextAlign.End,
        )
    }
}

private fun JSONObject.objects(key: String): List<JSONObject> =
    optJSONArray(key)?.let { array -> (0 until array.length()).mapNotNull { array.optJSONObject(it) } }.orEmpty()

private fun JSONObject.number(key: String) = optDouble(key).takeIf { it.isFinite() }
private fun JSONObject.count(key: String) = optLong(key, -1L).takeIf { it >= 0 }
private fun JSONObject.positive(key: String) = count(key)?.takeIf { it > 0 }
private fun decimal(value: Double, digits: Int) = String.format(Locale.getDefault(), "%.${digits}f", value)
private fun percent(value: Double, digits: Int = 1) = "${decimal(value, digits)}%"

private fun bytes(value: Double): String = when {
    value >= 1099511627776.0 -> "${decimal(value / 1099511627776.0, 2)} TiB"
    value >= 1073741824.0 -> "${decimal(value / 1073741824.0, 2)} GiB"
    value >= 1048576.0 -> "${decimal(value / 1048576.0, 1)} MiB"
    value >= 1024.0 -> "${decimal(value / 1024.0, 1)} KiB"
    else -> "${value.toLong()} B"
}

private fun uptime(seconds: Long): String = buildList {
    val days = seconds / 86400
    val hours = seconds / 3600 % 24
    if (days > 0) add("${days}d")
    if (hours > 0) add("${hours}h")
    add("${seconds / 60 % 60}m")
}.joinToString(" ")
