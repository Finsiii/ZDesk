package com.zerobits.zdesk

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.os.PersistableBundle
import android.os.SystemClock
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import org.json.JSONObject
import java.util.Locale

internal enum class WorkspacePage(val title: String, val glyph: DeviceGlyph? = null) {
    Terminal("Terminal", DeviceGlyph.Terminal),
    Files("Files", DeviceGlyph.Folder),
    Metrics("System metrics", DeviceGlyph.Pulse),
    Clipboard("Clipboard"),
}

private const val CLIPBOARD_BYTES = 2048

@Composable
internal fun WorkspaceScreen(
    handle: Long,
    details: ConnectionDetails,
    deviceName: String,
    requested: WorkspacePage?,
    pickerActive: (Boolean) -> Unit,
    doctor: () -> Unit,
    disconnect: () -> Unit,
) {
    if (details.state != "connected") {
        SessionWaiting(deviceName, details.state == "reconnecting", disconnect)
        return
    }
    val typing = WindowInsets.ime.getBottom(LocalDensity.current) > 0
    val available = buildList {
        if (details.access.terminal) add(WorkspacePage.Terminal)
        if (details.access.files) add(WorkspacePage.Files)
        if (details.access.metrics) add(WorkspacePage.Metrics)
        if (details.access.clipboard) add(WorkspacePage.Clipboard)
    }
    val firstPage = requested?.takeIf { it in available }
        ?: WorkspacePage.Metrics.takeIf { it in available } ?: available.firstOrNull()
    var page by remember(handle, firstPage) { mutableStateOf(firstPage) }
    Column(Modifier.fillMaxSize().safeDrawingPadding().imePadding()) {
        if (!typing) WorkspaceHeader(deviceName, details.connectionType, page, doctor, disconnect)
        if (firstPage == null) {
            Text("The host granted no workspace permissions.", Modifier.padding(16.dp))
            return@Column
        }
        if (requested != null && requested !in available) {
            Text("${requested.title} access was not granted by the host.", Modifier.padding(16.dp),
                color = MaterialTheme.colorScheme.error)
        }
        val active = page?.takeIf { it in available } ?: firstPage
        val workspace = remember(handle) { WorkspaceState(handle) }
        DisposableEffect(workspace) { onDispose { workspace.close() } }
        val clipboard = LocalContext.current.getSystemService(ClipboardManager::class.java)
        LaunchedEffect(workspace, active) {
            workspace.poll(active) { text ->
                val clip = ClipData.newPlainText("ZDesk clipboard", text)
                clip.description.extras = PersistableBundle().apply {
                    putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true)
                }
                clipboard.setPrimaryClip(clip)
            }
        }
        Column(Modifier.weight(1f).fillMaxWidth().padding(horizontal = 14.dp, vertical = 8.dp)) {
            when (active) {
                WorkspacePage.Metrics -> MetricsPage(workspace.metrics)
                WorkspacePage.Files -> FilesPage(workspace, pickerActive, Modifier.fillMaxSize())
                WorkspacePage.Terminal -> TerminalPage(workspace, typing, Modifier.fillMaxSize())
                WorkspacePage.Clipboard -> ClipboardPage(workspace, clipboard)
            }
        }
        if (workspace.error.isNotEmpty()) {
            Text(workspace.error, Modifier.padding(horizontal = 14.dp, vertical = 6.dp), color = MaterialTheme.colorScheme.error)
        }
        if (!typing) {
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
            NavigationBar(
                containerColor = MaterialTheme.colorScheme.surface,
                windowInsets = WindowInsets(0, 0, 0, 0),
            ) {
                for (item in available) {
                    NavigationBarItem(
                        selected = active == item,
                        onClick = { page = item },
                        enabled = !workspace.transferring,
                        icon = {
                            val tint = if (active == item) MaterialTheme.colorScheme.primary
                            else MaterialTheme.colorScheme.onSurfaceVariant
                            if (item.glyph != null) DeviceIcon(item.glyph, color = tint)
                            else SessionIcon(SessionGlyph.Clipboard, tint = tint)
                        },
                        label = { Text(item.title, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                    )
                }
            }
        }
    }
}

@Composable
private fun WorkspaceHeader(
    name: String, connectionType: String, page: WorkspacePage?, doctor: () -> Unit, disconnect: () -> Unit,
) {
    val route = when (connectionType) {
        "lan" -> "LAN · No video"
        "direct" -> "Direct · No video"
        "relay" -> "Relay · No video"
        else -> "No video"
    }
    var menu by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().heightIn(min = 56.dp), verticalAlignment = Alignment.CenterVertically) {
        DeviceIconButton(DeviceGlyph.Arrow, "Disconnect from $name", disconnect)
        Column(Modifier.weight(1f).padding(vertical = 6.dp)) {
            Text(name, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (page != null) Text(page.title, style = MaterialTheme.typography.bodySmall)
            Text(route, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Box {
            SessionIconButton(SessionGlyph.More, "Workspace options") { menu = true }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                DropdownMenuItem(
                    text = { Text("Connection Doctor") },
                    onClick = { menu = false; doctor() },
                )
                DropdownMenuItem(
                    text = { Text("Disconnect") },
                    onClick = { menu = false; disconnect() },
                )
            }
        }
    }
    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
}

@Composable
private fun ClipboardPage(workspace: WorkspaceState, clipboard: ClipboardManager) {
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Button(onClick = { workspace.request("clipboard_read") }) { Text("Copy from host") }
        TextButton(onClick = {
            val local = clipboard.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString()
            if (local.isNullOrEmpty()) workspace.error = "There is no plain text on the local clipboard."
            else if (local.toByteArray(Charsets.UTF_8).size > CLIPBOARD_BYTES) {
                workspace.error = "Clipboard text must be at most 2048 UTF-8 bytes."
            } else {
                workspace.request("clipboard_write", JSONObject().put("text", local))
            }
        }) { Text("Send to host") }
        if (workspace.clipboardStatus.isNotEmpty()) Text(workspace.clipboardStatus)
    }
}

@Composable
private fun MetricsPage(sample: JSONObject?) {
    if (sample == null) {
        Text("Waiting for a sample")
        return
    }
    val cpu = sample.optDouble("cpu_percent").takeIf { it.isFinite() }
    val total = sample.optLong("memory_total_kib")
    val used = total - sample.optLong("memory_available_kib")
    val uptime = sample.optLong("uptime_seconds")
    Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()),
        verticalArrangement = Arrangement.spacedBy(10.dp)) {
        MetricCard("CPU usage", cpu?.let { "${format("%.1f", it)}%" } ?: "Sampling…",
            cpu?.let { (it / 100).toFloat() })
        MetricCard("Memory used",
            "${format("%.2f", used / 1048576.0)} of ${format("%.2f", total / 1048576.0)} GiB",
            if (total > 0) used.toFloat() / total else null)
        MetricCard("Uptime", "${uptime / 86400} days, ${uptime / 3600 % 24} hours, ${uptime / 60 % 60} minutes")
        MetricCard("1-minute load average", format("%.2f", sample.optDouble("load_1")))
    }
}

@Composable
private fun MetricCard(label: String, value: String, fraction: Float? = null) {
    Card(colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainer)) {
        Column(Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(label, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(value, style = MaterialTheme.typography.titleMedium)
            if (fraction != null) LinearProgressIndicator(
                progress = { fraction.coerceIn(0f, 1f) },
                modifier = Modifier.fillMaxWidth(),
            )
        }
    }
}

private fun format(pattern: String, value: Double) = String.format(Locale.ROOT, pattern, value)

private data class Entry(val name: String, val directory: Boolean, val size: Long)
private data class DownloadChoice(val path: String, val name: String)
private enum class FileAction(val title: String) { Create("New folder"), Rename("Rename"), Delete("Delete") }

@Composable
private fun FilesPage(workspace: WorkspaceState, pickerActive: (Boolean) -> Unit, modifier: Modifier) {
    val context = LocalContext.current
    var selected by remember(workspace.path, workspace.entries) { mutableStateOf<Entry?>(null) }
    var action by remember { mutableStateOf<FileAction?>(null) }
    var uploadParent by remember { mutableStateOf<String?>(null) }
    var downloadChoice by remember { mutableStateOf<DownloadChoice?>(null) }
    var filtering by remember(workspace.path) { mutableStateOf(false) }
    var query by remember(workspace.path) { mutableStateOf("") }
    val uploadPicker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { source ->
        pickerActive(false)
        val parent = uploadParent
        uploadParent = null
        if (source != null && parent != null) {
            workspace.beginTransfer(WorkspaceTransfer.upload(context, source, parent))
        }
    }
    val downloadPicker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { folder ->
        pickerActive(false)
        val item = downloadChoice
        downloadChoice = null
        if (folder != null && item != null) {
            workspace.beginTransfer(WorkspaceTransfer.download(context, folder, item.path, item.name))
        }
    }
    fun launchPicker(open: () -> Unit) {
        pickerActive(true)
        try {
            open()
        } catch (_: android.content.ActivityNotFoundException) {
            pickerActive(false)
            uploadParent = null
            downloadChoice = null
            workspace.error = "No document picker is available."
        }
    }
    val breadcrumbs: @Composable (Modifier) -> Unit = { pathModifier ->
        Row(pathModifier, verticalAlignment = Alignment.CenterVertically) {
            val segments = remember(workspace.path) { workspace.path.split('/').filter(String::isNotEmpty) }
            Row(
                Modifier.weight(1f).horizontalScroll(rememberScrollState()),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                val inFolder = workspace.path.isNotEmpty()
                TextButton(enabled = inFolder && !workspace.transferring, onClick = { workspace.list("") }) {
                    SessionIcon(SessionGlyph.Home)
                    Text("  Files")
                }
                for ((index, segment) in segments.withIndex()) {
                    Text("/", color = MaterialTheme.colorScheme.onSurfaceVariant)
                    TextButton(
                        enabled = !workspace.transferring && index < segments.lastIndex,
                        onClick = { workspace.list(segments.take(index + 1).joinToString("/")) },
                    ) { Text(segment, maxLines = 1) }
                }
            }
            DeviceIconButton(DeviceGlyph.Search, if (filtering) "Close file search" else "Search files") {
                filtering = !filtering
                if (!filtering) query = ""
            }
        }
    }
    val actions: @Composable (Modifier) -> Unit = { actionsModifier ->
        Row(actionsModifier.horizontalScroll(rememberScrollState()), verticalAlignment = Alignment.CenterVertically) {
            TextButton(enabled = !workspace.transferring && workspace.path.isNotEmpty(), onClick = {
                workspace.list(workspace.path.substringBeforeLast('/', ""))
            }) { Text("Up") }
            TextButton(enabled = !workspace.transferring, onClick = { action = FileAction.Create }) { Text("New folder") }
            TextButton(enabled = !workspace.transferring, onClick = { workspace.list(workspace.path) }) { Text("Refresh") }
            TextButton(enabled = !workspace.transferring, onClick = {
                uploadParent = workspace.path
                launchPicker { uploadPicker.launch(arrayOf("*/*")) }
            }) { Text("Upload") }
        }
    }
    val shortScreen = LocalConfiguration.current.screenHeightDp < 560
    BoxWithConstraints(modifier.fillMaxWidth()) {
        val inlineControls = maxWidth >= 650.dp && shortScreen
        Column(Modifier.fillMaxSize()) {
            if (inlineControls) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    breadcrumbs(Modifier.weight(1f))
                    actions(Modifier)
                }
            } else {
                breadcrumbs(Modifier.fillMaxWidth())
                actions(Modifier.fillMaxWidth())
            }
            if (filtering) {
                OutlinedTextField(
                    query, { value ->
                        query = value.take(255)
                        selected = selected?.takeIf { it.name.contains(query.trim(), ignoreCase = true) }
                    }, Modifier.fillMaxWidth(),
                    label = { Text("Search this folder") }, singleLine = true,
                )
            }
            Row(Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Text("Name", Modifier.weight(1f), style = MaterialTheme.typography.labelMedium)
                Text("Size", style = MaterialTheme.typography.labelMedium)
            }
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
            val visible = remember(workspace.entries, query) {
                workspace.entries.filter { it.name.contains(query.trim(), ignoreCase = true) }
            }
            LazyColumn(Modifier.weight(1f).semantics { contentDescription = "Files in current folder" }) {
                items(visible) { entry ->
                    val active = entry == selected
                    Surface(color = if (active) MaterialTheme.colorScheme.secondaryContainer else MaterialTheme.colorScheme.surface) {
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable { selected = entry }.padding(horizontal = 10.dp, vertical = 6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            if (entry.directory) DeviceIcon(DeviceGlyph.Folder, color = MaterialTheme.colorScheme.primary)
                            else SessionIcon(SessionGlyph.File, tint = MaterialTheme.colorScheme.onSurfaceVariant)
                            Text(entry.name, Modifier.weight(1f), maxLines = 2, overflow = TextOverflow.Ellipsis)
                            Text(
                                if (entry.directory) "—" else fileSize(entry.size),
                                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                                textAlign = TextAlign.End,
                            )
                        }
                    }
                    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                }
            }
            if (workspace.truncated) Text("Showing the first group of items.")
            if (workspace.listed && workspace.entries.isEmpty() && workspace.error.isEmpty()) Text("This folder is empty.")
            if (query.isNotBlank() && workspace.entries.isNotEmpty() && visible.isEmpty()) Text("No matching files.")
            val entry = selected
            if (entry != null && !workspace.transferring) {
                Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState())) {
                    if (entry.directory) TextButton(onClick = { workspace.list(workspace.child(entry.name)) }) { Text("Open") }
                    else TextButton(onClick = {
                        downloadChoice = DownloadChoice(workspace.child(entry.name), entry.name)
                        launchPicker { downloadPicker.launch(null) }
                    }) { Text("Download") }
                    TextButton(onClick = { action = FileAction.Rename }) { Text("Rename") }
                    TextButton(onClick = { action = FileAction.Delete }) { Text("Delete") }
                }
            }
            if (workspace.transferStatus.isNotEmpty()) Text(workspace.transferStatus)
            if (workspace.transferring) {
                LinearProgressIndicator(progress = { workspace.transferProgress }, modifier = Modifier.fillMaxWidth())
                TextButton(enabled = workspace.transferCancellable, onClick = workspace::cancelTransfer) { Text("Cancel transfer") }
            }
            action?.let { current ->
                val target = entry?.let { workspace.child(it.name) }
                if (current == FileAction.Delete && target != null) {
                    AlertDialog(
                        onDismissRequest = { action = null },
                        title = { Text("Delete workspace item") },
                        text = { Text("Permanently delete “${entry?.name.orEmpty()}” from the host?") },
                        dismissButton = { TextButton(onClick = { action = null }) { Text("Cancel") } },
                        confirmButton = {
                            TextButton(onClick = {
                                if (workspace.request("delete", JSONObject().put("path", target))) action = null
                            }) { Text("Delete", color = MaterialTheme.colorScheme.error) }
                        },
                    )
                } else {
                    var name by remember(current) { mutableStateOf(if (current == FileAction.Rename) entry?.name.orEmpty() else "") }
                    val valid = name.isNotEmpty() && name != "." && name != ".." && '/' !in name && '\\' !in name
                    AlertDialog(
                        onDismissRequest = { action = null },
                        title = { Text(current.title) },
                        text = { OutlinedTextField(name, { name = it.take(255) }, label = { Text("Name") }, singleLine = true) },
                        dismissButton = { TextButton(onClick = { action = null }) { Text("Cancel") } },
                        confirmButton = {
                            TextButton(enabled = valid, onClick = {
                                val args = if (current == FileAction.Create) JSONObject().put("path", workspace.child(name))
                                           else JSONObject().put("path", target).put("to", workspace.child(name))
                                if (workspace.request(if (current == FileAction.Create) "mkdir" else "rename", args)) action = null
                            }) { Text(if (current == FileAction.Create) "Create" else "Rename") }
                        },
                    )
                }
            }
        }
    }
}

private fun fileSize(bytes: Long): String = when {
    bytes >= (1L shl 30) -> "${format("%.1f", bytes.toDouble() / (1L shl 30))} GiB"
    bytes >= (1L shl 20) -> "${format("%.1f", bytes.toDouble() / (1L shl 20))} MiB"
    bytes >= (1L shl 10) -> "${format("%.1f", bytes.toDouble() / (1L shl 10))} KiB"
    else -> "$bytes B"
}

@Composable
private fun TerminalPage(workspace: WorkspaceState, typing: Boolean, modifier: Modifier) {
    var input by remember(workspace.terminalActive) { mutableStateOf("") }
    val density = LocalDensity.current
    val columnPx = with(density) { 8.sp.toPx() }
    val rowPx = with(density) { 18.sp.toPx() }
    fun send(suffix: String, clearInput: Boolean = true) {
        val text = if (suffix == "\r" || suffix == "\t") input + suffix else suffix
        if (workspace.request("terminal_send", JSONObject().put("text", text)) && clearInput) input = ""
    }
    val entry: @Composable (Modifier) -> Unit = { fieldModifier ->
        OutlinedTextField(
            input, { input = it.take(512) }, fieldModifier, label = { Text("Terminal input") },
            singleLine = true, keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, imeAction = ImeAction.Send),
            keyboardActions = KeyboardActions(onSend = { send("\r") }),
        )
    }
    val shortcuts: @Composable (Modifier, Boolean) -> Unit = { keysModifier, includeClose ->
        Row(
            keysModifier.horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Button(onClick = { send("\r") }) { Text("Send") }
            for ((label, key) in listOf(
                "Esc" to "\u001b", "Ctrl+C" to "\u0003", "Tab" to "\t",
                "↑" to "\u001b[A", "↓" to "\u001b[B", "←" to "\u001b[D", "→" to "\u001b[C",
            )) {
                OutlinedButton(
                    onClick = { send(key, clearInput = key != "\u001b") },
                    enabled = input.isEmpty() || !key.startsWith("\u001b["),
                    shape = MaterialTheme.shapes.small,
                ) { Text(label) }
            }
            if (includeClose) TextButton(onClick = { workspace.request("terminal_close") }) { Text("Close terminal") }
        }
    }
    val shortScreen = LocalConfiguration.current.screenHeightDp < 560
    BoxWithConstraints(modifier.fillMaxWidth()) {
        val inlineControls = maxWidth >= 650.dp && shortScreen
        Column(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            if (!typing && (!workspace.terminalActive || !inlineControls)) {
                TextButton(onClick = {
                    if (workspace.terminalActive) workspace.request("terminal_close")
                    else workspace.openTerminal()
                }) { Text(if (workspace.terminalActive) "Close terminal" else "Open terminal") }
            }
            Box(
                Modifier.weight(1f).fillMaxWidth()
                    .background(MaterialTheme.colorScheme.surfaceContainerLowest, MaterialTheme.shapes.medium)
                    .padding(horizontal = 10.dp, vertical = 6.dp).onSizeChanged {
                        workspace.terminalSize = IntSize((it.width / columnPx).toInt().coerceIn(32, 180),
                            (it.height / rowPx).toInt().coerceIn(12, 80))
                    },
            ) {
                Text(
                    workspace.terminalView,
                    Modifier.fillMaxSize().verticalScroll(rememberScrollState()).horizontalScroll(rememberScrollState()),
                    fontFamily = FontFamily.Monospace, fontSize = 13.sp, lineHeight = 18.sp, softWrap = false,
                )
            }
            if (workspace.terminalActive) {
                if (inlineControls) {
                    Row(
                        Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        entry(Modifier.weight(1f))
                        if (!typing) shortcuts(Modifier.weight(1.3f), true)
                    }
                } else {
                    if (!typing) shortcuts(Modifier.fillMaxWidth(), false)
                    entry(Modifier.fillMaxWidth())
                }
            }
        }
    }
}

private class WorkspaceState(private val handle: Long) {
    private data class Pending(val op: String, val path: String)
    private var pending: Pending? = null
    private var sampledAt = 0L
    private var appliedSize = IntSize.Zero
    private var deferredTerminalInput: JSONObject? = null
    private var transfer by mutableStateOf<WorkspaceTransfer?>(null)
    private var closed = false
    var metrics by mutableStateOf<JSONObject?>(null)
        private set
    var entries by mutableStateOf<List<Entry>>(emptyList())
        private set
    var path by mutableStateOf("")
        private set
    var listed by mutableStateOf(false)
        private set
    var truncated by mutableStateOf(false)
        private set
    var terminalActive by mutableStateOf(false)
        private set
    var terminalView by mutableStateOf("")
        private set
    var terminalSize = IntSize(80, 24)
    var error by mutableStateOf("")
    val transferring get() = transfer != null
    var transferProgress by mutableStateOf(0f)
        private set
    var transferStatus by mutableStateOf("")
        private set
    var transferCancellable by mutableStateOf(false)
        private set
    var clipboardStatus by mutableStateOf("")
        private set

    fun child(name: String) = if (path.isEmpty()) name else "$path/$name"
    fun list(path: String) = request("list", JSONObject().put("path", path))

    fun openTerminal() {
        if (request("terminal_open", dimensions())) appliedSize = terminalSize
    }

    fun request(op: String, args: JSONObject = JSONObject()): Boolean {
        if (closed || (transferring && !isTransfer(op))) return false
        val waiting = pending?.op
        if (waiting != null) {
            if (op == "terminal_send" && waiting.startsWith("terminal_") && deferredTerminalInput == null) {
                deferredTerminalInput = args
                return true
            }
            if (op != "terminal_poll") error = "A workspace request is in progress. Try again."
            return false
        }
        val accepted = NativeCore.workspaceRequest(handle, args.put("op", op).toString())
        if (accepted) pending = Pending(op, args.optString("path"))
        else error = "Could not send the workspace request."
        return accepted
    }

    suspend fun poll(page: WorkspacePage, copyClipboard: (String) -> Unit) {
        while (true) {
            val waiting = pending
            if (waiting != null) {
                NativeCore.workspaceReply(handle)?.let { json ->
                    pending = null
                    val response = JSONObject(json)
                    if (isTransfer(waiting.op)) {
                        transfer?.reply(waiting.op, response)
                        updateTransferStatus()
                    } else reply(waiting, response, copyClipboard)
                }
            } else if (transferring) {
                transfer?.next()?.let { request(it.getString("op"), it) }
                updateTransferStatus()
            } else {
                when (page) {
                    WorkspacePage.Metrics -> {
                        val now = SystemClock.elapsedRealtime()
                        if (now - sampledAt >= 2_000 && request("metrics")) sampledAt = now
                    }
                    WorkspacePage.Files -> if (!listed) list(path)
                    WorkspacePage.Terminal -> if (terminalActive) updateTerminal()
                    WorkspacePage.Clipboard -> Unit
                }
            }
            delay(if (transferring) 12 else if (pending != null) 40 else 160)
        }
    }

    fun beginTransfer(next: WorkspaceTransfer) {
        if (closed || transferring) {
            next.close()
            return
        }
        error = ""
        transfer = next
        updateTransferStatus()
    }

    fun cancelTransfer() {
        transfer?.cancel()
        transferCancellable = false
    }

    fun close() {
        closed = true
        transfer?.close()
    }

    private fun updateTransferStatus() {
        val active = transfer ?: return
        transferProgress = active.progress
        transferStatus = active.status
        transferCancellable = active.cancellable
        if (active.finished) {
            if (active.uploaded) listed = false
            active.close()
            transfer = null
        }
    }

    private fun isTransfer(op: String) =
        op.startsWith("upload_") || op.startsWith("download_") || op == "cancel_transfer"

    private fun dimensions() = JSONObject().put("rows", terminalSize.height).put("cols", terminalSize.width)

    private fun updateTerminal() {
        val queued = deferredTerminalInput
        when {
            queued != null -> if (request("terminal_send", queued)) deferredTerminalInput = null
            terminalSize != appliedSize -> if (request("terminal_resize", dimensions())) appliedSize = terminalSize
            else -> request("terminal_poll")
        }
    }

    private fun reply(request: Pending, data: JSONObject, copyClipboard: (String) -> Unit) {
        val op = request.op
        if (!data.optBoolean("ok")) {
            error = data.optString("error", "Workspace request failed.")
            if (op == "list") listed = true
            if (op == "terminal_poll" || op == "terminal_resize") terminalActive = false
            return
        }
        error = ""
        when {
            op == "metrics" -> metrics = data
            op == "list" -> {
                val items = data.optJSONArray("entries")
                entries = buildList {
                    for (index in 0 until (items?.length() ?: 0)) {
                        val item = items?.optJSONObject(index) ?: continue
                        add(Entry(item.optString("name"), item.optBoolean("directory"), item.optLong("size")))
                    }
                }
                listed = true
                truncated = data.optBoolean("truncated")
                path = request.path
            }
            op.startsWith("terminal_") -> {
                terminalActive = op != "terminal_close" && data.optBoolean("active")
                terminalView = if (op == "terminal_close") "" else data.optString("view")
                if (!terminalActive) deferredTerminalInput = null
            }
            op == "clipboard_read" -> {
                val text = data.optString("text")
                clipboardStatus = when {
                    text.isEmpty() -> "The host clipboard has no plain text."
                    text.toByteArray(Charsets.UTF_8).size > CLIPBOARD_BYTES -> "The host clipboard text exceeds the limit."
                    else -> {
                        copyClipboard(text)
                        "Host text copied to the local clipboard."
                    }
                }
            }
            op == "clipboard_write" -> clipboardStatus = "Local text copied to the host clipboard."
            else -> listed = false
        }
    }
}
