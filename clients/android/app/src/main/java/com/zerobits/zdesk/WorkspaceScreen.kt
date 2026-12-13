package com.zerobits.zdesk

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Intent
import android.net.Uri
import android.os.PersistableBundle
import android.os.SystemClock
import androidx.activity.compose.BackHandler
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
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import java.text.DateFormat
import java.util.Date
import java.util.Locale

internal enum class WorkspacePage(val title: String, val glyph: DeviceGlyph? = null) {
    Terminal("Terminal", DeviceGlyph.Terminal),
    Files("Files", DeviceGlyph.Folder),
    Metrics("System metrics", DeviceGlyph.Pulse),
    Clipboard("Clipboard"),
}

private const val CLIPBOARD_BYTES = 2048
private const val TERMINAL_INPUT_REPLY_MS = 8L
private const val TERMINAL_INTERACTIVE_POLL_MS = 40L
private const val TERMINAL_SCROLL_POLL_MS = 65L
private const val TERMINAL_IDLE_POLL_MS = 200L
private const val TERMINAL_HISTORY_ROWS = 400

@Composable
internal fun WorkspaceScreen(
    handle: Long,
    details: ConnectionDetails,
    deviceName: String,
    requested: WorkspacePage?,
    phoneOnline: Boolean,
    phoneInternet: Boolean?,
    pickerActive: (Boolean) -> Unit,
    doctor: () -> Unit,
    disconnect: () -> Unit,
) {
    var selectedPage by remember(handle, requested) { mutableStateOf(requested) }
    if (details.state != "connected") {
        SessionWaiting(deviceName, details.state == "reconnecting", details.reconnectAttempt,
            phoneOnline, phoneInternet, disconnect)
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
    val page = selectedPage?.takeIf { it in available } ?: firstPage
    val terminal = page == WorkspacePage.Terminal
    Column(
        Modifier.fillMaxSize()
            .then(if (terminal) Modifier.background(TerminalColors.background) else Modifier)
            .safeDrawingPadding().imePadding(),
    ) {
        if (!phoneOnline) {
            Text(
                "Phone offline · Waiting for the network",
                Modifier.padding(horizontal = 14.dp, vertical = 6.dp),
                color = MaterialTheme.colorScheme.error,
                style = MaterialTheme.typography.bodySmall,
            )
        }
        if (!typing) WorkspaceHeader(
            deviceName, details, page, doctor, disconnect,
            back = { if (terminal && firstPage != page) selectedPage = firstPage else disconnect() },
            destinations = if (terminal) available.filter { it != WorkspacePage.Terminal } else emptyList(),
            navigate = { selectedPage = it },
        )
        if (firstPage == null) {
            Text("The host granted no workspace permissions.", Modifier.padding(16.dp))
            return@Column
        }
        if (requested != null && requested !in available) {
            Text("${requested.title} access was not granted by the host.", Modifier.padding(16.dp),
                color = MaterialTheme.colorScheme.error)
        }
        val active = page?.takeIf { it in available } ?: firstPage
        val workspace = remember(handle, details.generation) { WorkspaceState(handle, details.generation) }
        BackHandler(enabled = !typing && (active != firstPage || workspace.transferring)) {
            if (!workspace.transferring) selectedPage = firstPage
        }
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
        Column(
            Modifier.weight(1f).fillMaxWidth()
                .then(if (terminal) Modifier else Modifier.padding(horizontal = 14.dp, vertical = 8.dp)),
        ) {
            when (active) {
                WorkspacePage.Metrics -> MetricsPage(workspace.metrics, workspace.processes, workspace::readProcesses)
                WorkspacePage.Files -> FilesPage(
                    workspace, details.access.filesReadOnly, pickerActive,
                    openTerminal = if (details.access.terminal) ({ selectedPage = WorkspacePage.Terminal }) else null,
                    modifier = Modifier.fillMaxSize(),
                )
                WorkspacePage.Terminal -> TerminalPage(workspace, typing, Modifier.fillMaxSize())
                WorkspacePage.Clipboard -> ClipboardPage(workspace, clipboard)
            }
        }
        if (workspace.error.isNotEmpty()) {
            Text(workspace.error, Modifier.padding(horizontal = 14.dp, vertical = 6.dp), color = MaterialTheme.colorScheme.error)
        }
        if (!typing && !terminal) {
            WorkspaceTabs(available, active, !workspace.transferring) { selectedPage = it }
        }
    }
}

@Composable
private fun WorkspaceTabs(
    pages: List<WorkspacePage>, active: WorkspacePage, enabled: Boolean, select: (WorkspacePage) -> Unit,
) {
    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
    Row(
        Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surface)
            .padding(horizontal = 10.dp, vertical = 4.dp).selectableGroup(),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        for (item in pages) {
            val selected = item == active
            val colors = MaterialTheme.colorScheme
            val tint = if (selected) colors.primary else colors.onSurfaceVariant
            Surface(
                modifier = Modifier.weight(1f),
                shape = MaterialTheme.shapes.medium,
                color = if (selected) colors.surfaceContainerHigh else colors.surface,
            ) {
                Column(
                    Modifier.heightIn(min = 48.dp)
                        .selectable(selected, enabled = enabled, role = Role.Tab, onClick = { select(item) })
                        .padding(horizontal = 4.dp, vertical = 5.dp),
                    verticalArrangement = Arrangement.spacedBy(2.dp, Alignment.CenterVertically),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    if (item.glyph != null) DeviceIcon(item.glyph, color = tint)
                    else SessionIcon(SessionGlyph.Clipboard, tint = tint)
                    Text(item.title, style = MaterialTheme.typography.labelSmall, color = tint,
                        textAlign = TextAlign.Center, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
            }
        }
    }
}

@Composable
private fun WorkspaceHeader(
    name: String, details: ConnectionDetails, page: WorkspacePage?, doctor: () -> Unit, disconnect: () -> Unit,
    back: () -> Unit, destinations: List<WorkspacePage>, navigate: (WorkspacePage) -> Unit,
) {
    val route = when (details.connectionType) {
        "lan" -> "LAN · No video"
        "direct" -> "Direct · No video"
        "relay" -> "Relay · No video"
        "tailscale" -> details.tailscalePathLabel?.let { "Tailscale · $it · No video" } ?: "Tailscale · No video"
        else -> "No video"
    }
    var menu by remember { mutableStateOf(false) }
    val compact = page == WorkspacePage.Terminal
    Row(Modifier.fillMaxWidth().heightIn(min = if (compact) 48.dp else 56.dp)
        .background(MaterialTheme.colorScheme.surface).padding(horizontal = 6.dp),
        verticalAlignment = Alignment.CenterVertically) {
        DeviceIconButton(DeviceGlyph.Arrow, if (compact) "Back" else "Disconnect from $name", back)
        Column(Modifier.weight(1f).padding(vertical = 6.dp)) {
            Text(name, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (!compact) {
                if (page != null) Text(page.title, style = MaterialTheme.typography.bodySmall)
                Text(route, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            if (details.workspaceReplyMs >= 500) {
                Text("Slow response · ${details.workspaceReplyMs} ms", style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error)
            }
        }
        Box {
            SessionIconButton(SessionGlyph.More, "Workspace options") { menu = true }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                for (destination in destinations) {
                    DropdownMenuItem(text = { Text(destination.title) }, onClick = {
                        menu = false
                        navigate(destination)
                    })
                }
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

private fun format(pattern: String, value: Double) = String.format(Locale.ROOT, pattern, value)

private data class Entry(val name: String, val directory: Boolean, val size: Long, val modifiedUnix: Long)
private data class DownloadChoice(val path: String, val name: String)
private data class FileError(val description: String, val permissionDenied: Boolean = false)

private fun fileError(data: JSONObject, fallback: String): FileError =
    if (data.optString("code") == "permission_denied") {
        FileError("The Linux account running ZDesk needs permission to read this item.", true)
    } else FileError(data.optString("error", fallback))

private data class FilePreview(
    val path: String,
    val name: String,
    val text: String? = null,
    val truncated: Boolean = false,
    val error: FileError? = null,
)
private enum class FileAction(val title: String) { Create("New folder"), Rename("Rename"), Delete("Delete") }

@Composable
private fun FilesPage(
    workspace: WorkspaceState,
    readOnly: Boolean,
    pickerActive: (Boolean) -> Unit,
    openTerminal: (() -> Unit)?,
    modifier: Modifier,
) {
    val context = LocalContext.current
    var selected by remember(workspace.path, workspace.entries) { mutableStateOf<Entry?>(null) }
    var action by remember { mutableStateOf<FileAction?>(null) }
    var uploadParent by remember { mutableStateOf<String?>(null) }
    var downloadChoice by remember { mutableStateOf<DownloadChoice?>(null) }
    var filtering by remember(workspace.path) { mutableStateOf(false) }
    var query by remember(workspace.path) { mutableStateOf("") }
    val fileListState = remember(workspace.path) { LazyListState() }
    BackHandler(
        enabled = !workspace.transferring && (filtering || selected != null || workspace.path.isNotEmpty()),
    ) {
        when {
            filtering -> { filtering = false; query = "" }
            selected != null -> selected = null
            else -> workspace.list(workspace.path.substringBeforeLast('/', ""))
        }
    }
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
                if (inFolder) {
                    TextButton(enabled = !workspace.transferring, onClick = { workspace.list("") }) {
                        SessionIcon(SessionGlyph.Home)
                        Text(workspace.rootName, Modifier.padding(start = 6.dp), maxLines = 1)
                    }
                } else {
                    Row(Modifier.padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                        SessionIcon(SessionGlyph.Home)
                        Text(workspace.rootName, Modifier.padding(start = 6.dp), maxLines = 1)
                    }
                }
                for ((index, segment) in segments.withIndex()) {
                    Text("/", color = MaterialTheme.colorScheme.onSurfaceVariant)
                    if (index == segments.lastIndex) {
                        Text(segment, Modifier.padding(horizontal = 12.dp), maxLines = 1,
                            style = MaterialTheme.typography.labelLarge)
                    } else {
                        TextButton(
                            enabled = !workspace.transferring,
                            onClick = { workspace.list(segments.take(index + 1).joinToString("/")) },
                        ) { Text(segment, maxLines = 1) }
                    }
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
            if (!readOnly) {
                TextButton(enabled = !workspace.transferring, onClick = { action = FileAction.Create }) { Text("New folder") }
            }
            TextButton(enabled = !workspace.transferring, onClick = { workspace.list(workspace.path) }) { Text("Refresh") }
            if (!readOnly) {
                TextButton(enabled = !workspace.transferring, onClick = {
                    uploadParent = workspace.path
                    launchPicker { uploadPicker.launch(arrayOf("*/*")) }
                }) { Text("Upload") }
            }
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
            if (readOnly) {
                Text("Read-only access", Modifier.padding(horizontal = 10.dp),
                    style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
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
            if (workspace.listing) {
                LinearProgressIndicator(Modifier.fillMaxWidth())
            } else {
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
            }
            val visible = remember(workspace.entries, query) {
                workspace.entries.filter { it.name.contains(query.trim(), ignoreCase = true) }
            }
            LazyColumn(
                Modifier.weight(1f).semantics { contentDescription = "Files in current folder" },
                state = fileListState,
            ) {
                if (visible.isEmpty()) {
                    item {
                        val title = when {
                            workspace.listing || !workspace.listed -> "Opening folder…"
                            workspace.directoryError != null -> "Couldn’t open this folder"
                            query.isNotBlank() -> "No matching files"
                            workspace.omitted > 0 -> "No readable items"
                            else -> "This folder is empty"
                        }
                        Column(
                            Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 28.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Text(title, style = MaterialTheme.typography.titleMedium)
                            val detail = workspace.directoryError?.description ?: when {
                                workspace.listing || !workspace.listed -> null
                                query.isNotBlank() -> "Try a different filename."
                                workspace.omitted > 0 -> "Some entries are outside the permissions for this share."
                                workspace.path.isEmpty() -> "This is the host’s ${workspace.rootName} share."
                                else -> null
                            }
                            detail?.let {
                                Text(it, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                    }
                }
                items(visible, key = { it.name }) { entry ->
                    val active = entry == selected
                    Surface(color = if (active) MaterialTheme.colorScheme.secondaryContainer else MaterialTheme.colorScheme.surface) {
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = 56.dp)
                                .clickable(enabled = !workspace.transferring && !workspace.listing) {
                                    if (entry.directory) workspace.list(workspace.child(entry.name))
                                    else workspace.openPreview(entry.name)
                                }.padding(horizontal = 10.dp, vertical = 6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            if (entry.directory) DeviceIcon(DeviceGlyph.Folder, color = MaterialTheme.colorScheme.primary)
                            else SessionIcon(SessionGlyph.File, tint = MaterialTheme.colorScheme.onSurfaceVariant)
                            Column(Modifier.weight(1f)) {
                                Text(entry.name, maxLines = 2, overflow = TextOverflow.Ellipsis)
                                val subtitle = remember(entry) {
                                    if (entry.directory) "Folder"
                                    else entry.modifiedUnix.takeIf { it > 0 }?.let {
                                        DateFormat.getDateInstance(DateFormat.MEDIUM).format(Date(it * 1000))
                                    }
                                }
                                if (subtitle != null) Text(subtitle, style = MaterialTheme.typography.labelMedium,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                            Text(
                                if (entry.directory) "—" else fileSize(entry.size),
                                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                                textAlign = TextAlign.End,
                            )
                            if (!readOnly) {
                                SessionIconButton(SessionGlyph.More, "Actions for ${entry.name}") { selected = entry }
                            }
                        }
                    }
                    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                }
                if (workspace.hasMoreFiles) {
                    item {
                        TextButton(onClick = workspace::loadMoreFiles, enabled = !workspace.listing) {
                            Text("Load more")
                        }
                    }
                }
            }
            workspace.directoryError?.let { error ->
                if (visible.isNotEmpty()) Text(error.description, style = MaterialTheme.typography.bodySmall)
                Row(verticalAlignment = Alignment.CenterVertically) {
                    TextButton(onClick = workspace::retryFolder) { Text("Try again") }
                    if (error.permissionDenied && openTerminal != null) {
                        TextButton(onClick = openTerminal) { Text("Open Terminal") }
                    }
                }
            }
            if (workspace.truncated || workspace.omitted > 0 && visible.isNotEmpty()) {
                Text(
                    if (workspace.truncated) "Only the first group of items is shown."
                    else "Some entries are outside this share’s permissions.",
                    Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            val entry = selected
            if (entry != null && !workspace.transferring) {
                Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState())) {
                    if (entry.directory) TextButton(onClick = { workspace.list(workspace.child(entry.name)) }) { Text("Open") }
                    else {
                        TextButton(onClick = { workspace.openPreview(entry.name) }) { Text("Preview") }
                        TextButton(onClick = {
                            downloadChoice = DownloadChoice(workspace.child(entry.name), entry.name)
                            launchPicker { downloadPicker.launch(null) }
                        }) { Text("Download") }
                    }
                    if (!readOnly) {
                        TextButton(onClick = { action = FileAction.Rename }) { Text("Rename") }
                        TextButton(onClick = { action = FileAction.Delete }) { Text("Delete") }
                    }
                }
            }
            if (workspace.transferStatus.isNotEmpty()) Text(workspace.transferStatus)
            workspace.downloadedUri?.let { uri ->
                TextButton(onClick = {
                    try {
                        val type = context.contentResolver.getType(uri) ?: "application/octet-stream"
                        context.startActivity(Intent(Intent.ACTION_VIEW).setDataAndType(uri, type)
                            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION))
                    } catch (_: android.content.ActivityNotFoundException) {
                        workspace.error = "No app can open this file. You can find it in the folder you chose."
                    } catch (_: SecurityException) {
                        workspace.error = "Open the file from the folder where you saved it."
                    }
                }) { Text("Open downloaded file") }
            }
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
            workspace.preview?.let { preview ->
                AlertDialog(
                    onDismissRequest = workspace::closePreview,
                    title = { Text(preview.name, maxLines = 2, overflow = TextOverflow.Ellipsis) },
                    text = {
                        Column(Modifier.heightIn(max = 400.dp).verticalScroll(rememberScrollState()),
                            verticalArrangement = Arrangement.spacedBy(10.dp)) {
                            when {
                                preview.error != null -> Text(preview.error.description)
                                preview.text == null -> {
                                    LinearProgressIndicator(Modifier.fillMaxWidth())
                                    Text("Reading file…")
                                }
                                preview.text.isEmpty() -> Text("This file is empty.")
                                else -> SelectionContainer {
                                    Text(preview.text, fontFamily = FontFamily.Monospace)
                                }
                            }
                            if (preview.truncated) Text("Download the file to read the rest.",
                                style = MaterialTheme.typography.bodySmall)
                        }
                    },
                    dismissButton = {
                        if (preview.error?.permissionDenied == true && openTerminal != null) {
                            TextButton(onClick = {
                                workspace.closePreview()
                                openTerminal()
                            }) { Text("Open Terminal") }
                        } else if (preview.error?.permissionDenied != true) TextButton(onClick = {
                            downloadChoice = DownloadChoice(preview.path, preview.name)
                            workspace.closePreview()
                            launchPicker { downloadPicker.launch(null) }
                        }) { Text("Download") }
                    },
                    confirmButton = { TextButton(onClick = workspace::closePreview) { Text("Close") } },
                )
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
    WorkspaceTerminal(
        active = workspace.terminalActive,
        opening = workspace.terminalOpening,
        shell = workspace.terminalShell,
        view = workspace.terminalView,
        firstRow = workspace.terminalFirstRow,
        screen = workspace.terminalScreen,
        historyRows = workspace.terminalHistory,
        archive = workspace.history.archive,
        alternateScreen = workspace.terminalAlternateScreen,
        typing = typing,
        open = workspace::openTerminal,
        close = workspace::closeTerminal,
        resize = workspace::resizeTerminal,
        scroll = workspace::scrollTerminal,
        live = { workspace.scrollTerminal(-TERMINAL_HISTORY_ROWS) },
        type = workspace::typeTerminal,
        modifier = modifier,
    )
}

private class WorkspaceState(private val handle: Long, private val generation: Int) {
    private data class Pending(val op: String, val path: String, val pageCursor: JSONObject?, val history: Int)
    private data class FolderRequest(val path: String, val after: JSONObject? = null)
    private val requests = ArrayDeque<Pending>()
    private val pending get() = requests.firstOrNull()
    private var sampledAt = 0L
    private var processesRequested = false
    private var appliedSize = IntSize.Zero
    private var terminalOpenRequested = true
    private var terminalCloseRequested = false
    private val terminalInput = StringBuilder()
    val history = TerminalHistory()
    private var terminalActivityAt = 0L
    private var terminalPolledAt = 0L
    private var requestedHistory = 0
    private var scrollbackRows = TERMINAL_HISTORY_ROWS
    private var fastTerminalInput = false
    private var terminalRevision: Long? = null
    private val wake = Channel<Unit>(Channel.CONFLATED)
    private var transfer by mutableStateOf<WorkspaceTransfer?>(null)
    private var closed = false
    var metrics by mutableStateOf<JSONObject?>(null)
        private set
    var processes by mutableStateOf<JSONObject?>(null)
        private set
    var entries by mutableStateOf<List<Entry>>(emptyList())
        private set
    var path by mutableStateOf("")
        private set
    var listed by mutableStateOf(false)
        private set
    var rootName by mutableStateOf("Files")
        private set
    var omitted by mutableStateOf(0)
        private set
    var directoryError by mutableStateOf<FileError?>(null)
        private set
    private var failedDirectory = FolderRequest("")
    private var nextDirectory by mutableStateOf<FolderRequest?>(null)
    private var nextPage by mutableStateOf<JSONObject?>(null)
    val hasMoreFiles get() = nextPage != null
    private var listingInFlight by mutableStateOf(false)
    val listing get() = nextDirectory != null || listingInFlight
    var preview by mutableStateOf<FilePreview?>(null)
        private set
    var downloadedUri by mutableStateOf<Uri?>(null)
        private set
    var truncated by mutableStateOf(false)
        private set
    var terminalActive by mutableStateOf(false)
        private set
    var terminalOpening by mutableStateOf(true)
        private set
    var terminalView by mutableStateOf("")
        private set
    var terminalFirstRow by mutableStateOf(0)
        private set
    var terminalScreen by mutableStateOf<JSONObject?>(null)
        private set
    var terminalHistory by mutableStateOf(0)
        private set
    var terminalAlternateScreen by mutableStateOf(false)
        private set
    private var terminalMouseSgr = false
    private var terminalApplicationCursor = false
    var terminalShell by mutableStateOf("")
        private set
    private var terminalSize = IntSize.Zero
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
    fun list(path: String) {
        nextDirectory = FolderRequest(path)
        directoryError = null
        closePreview()
    }

    fun retryFolder() {
        directoryError = null
        nextDirectory = failedDirectory
    }

    fun readProcesses() {
        processesRequested = true
        wake.trySend(Unit)
    }

    fun loadMoreFiles() {
        val cursor = nextPage ?: return
        directoryError = null
        nextDirectory = FolderRequest(path, cursor)
    }

    fun openPreview(name: String) {
        preview = FilePreview(child(name), name)
    }

    fun closePreview() {
        preview = null
    }

    private fun updateFiles() {
        val target = nextDirectory ?: FolderRequest(path).takeUnless { listed }
        if (target != null) {
            listingInFlight = request("list", JSONObject().put("path", target.path).put("after", target.after))
            nextDirectory = null
            if (!listingInFlight) {
                failedDirectory = target
                directoryError = FileError("Check your connection and try opening the folder again.")
                listed = true
                error = ""
            }
        } else {
            val document = preview ?: return
            if (document.text == null && document.error == null &&
                !request("preview", JSONObject().put("path", document.path))
            ) {
                preview = document.copy(error = FileError("Try opening this file again."))
                error = ""
            }
        }
    }

    fun openTerminal() {
        if (terminalActive || terminalOpening) return
        terminalOpenRequested = true
        terminalOpening = true
        error = ""
        wake.trySend(Unit)
    }

    fun closeTerminal() {
        terminalInput.clear()
        terminalCloseRequested = true
        if (pending == null && !transferring) updateTerminal()
        wake.trySend(Unit)
    }

    fun resizeTerminal(size: IntSize) {
        if (terminalSize == size) return
        terminalSize = size
        wake.trySend(Unit)
    }

    fun scrollTerminal(rows: Int, column: Int = 1, row: Int = 1) {
        if (!terminalActive || rows == 0) return
        if (terminalAlternateScreen) {
            val event = if (terminalMouseSgr) {
                val button = if (rows > 0) 64 else 65
                val col = column.coerceIn(1, terminalSize.width.coerceAtLeast(1))
                val line = row.coerceIn(1, terminalSize.height.coerceAtLeast(1))
                "\u001b[<$button;$col;${line}M"
            } else {
                val prefix = if (terminalApplicationCursor) "\u001bO" else "\u001b["
                prefix + if (rows > 0) "A" else "B"
            }
            typeTerminal(event.repeat(kotlin.math.abs(rows.coerceIn(-80, 80))))
            return
        }
        val offset = (requestedHistory + rows).coerceIn(0, scrollbackRows)
        if (offset == requestedHistory) return
        requestedHistory = offset
        wake.trySend(Unit)
    }

    fun typeTerminal(text: String) {
        if (!terminalActive || terminalCloseRequested || text.isEmpty()) return
        val queuedUnits = terminalInput.length + text.length
        if (queuedUnits > 4096 || (queuedUnits > 4096 / 3 &&
                terminalInput.toString().encodeToByteArray().size + text.encodeToByteArray().size > 4096)
        ) {
            error = "The terminal is still receiving your input. Try again in a moment."
            return
        }
        terminalInput.append(text)
        requestedHistory = 0
        terminalActivityAt = SystemClock.elapsedRealtime()
        flushTerminalInput()
        wake.trySend(Unit)
    }

    private fun canRequest(op: String) =
        requests.isEmpty() || (requests.size == 1 && when (op) {
            "terminal_send" -> when (pending?.op) {
                "terminal_poll", "terminal_history", "terminal_send" -> true
                else -> false
            }
            "terminal_poll" -> fastTerminalInput && pending?.op == "terminal_send"
            else -> false
        })

    fun request(op: String, args: JSONObject = JSONObject()): Boolean {
        if (closed || (transferring && !isTransfer(op))) return false
        val terminal = op.startsWith("terminal_")
        if (!canRequest(op)) {
            if (!terminal) error = "A workspace request is in progress. Try again."
            return false
        }
        if (terminal) args.put("styled_only", true)
        val accepted = NativeCore.workspaceRequest(handle, generation, args.put("op", op).toString())
        if (accepted) {
            requests.addLast(Pending(op, args.optString("path"), args.optJSONObject("after"), args.optInt("scrollback")))
            wake.trySend(Unit)
        }
        else if (!terminal || op == "terminal_open") error = "Could not send the workspace request."
        return accepted
    }

    suspend fun poll(page: WorkspacePage, copyClipboard: (String) -> Unit) {
        while (true) {
            val waiting = pending
            if (waiting != null) {
                NativeCore.workspaceReply(handle)?.let { json ->
                    requests.removeFirst()
                    val response = JSONObject(json)
                    if (isTransfer(waiting.op)) {
                        transfer?.reply(waiting.op, response)
                        updateTransferStatus()
                    } else reply(waiting, response, copyClipboard)
                }
            }
            if (page == WorkspacePage.Terminal && !terminalCloseRequested) {
                if (terminalActive && fastTerminalInput && pending?.op == "terminal_send" &&
                    canRequest("terminal_poll") &&
                    SystemClock.elapsedRealtime() - terminalPolledAt >= terminalPollInterval()
                ) pollTerminal()
                flushTerminalInput()
            }
            if (pending == null && transferring) {
                transfer?.next()?.let { request(it.getString("op"), it) }
                updateTransferStatus()
            } else if (pending == null) {
                when (page) {
                    WorkspacePage.Metrics -> {
                        val now = SystemClock.elapsedRealtime()
                        if (processesRequested) {
                            processesRequested = !request("processes")
                        } else if (now - sampledAt >= 2_000 && request("metrics")) sampledAt = now
                    }
                    WorkspacePage.Files -> updateFiles()
                    WorkspacePage.Terminal -> updateTerminal()
                    WorkspacePage.Clipboard -> Unit
                }
            }
            val interval = when {
                transferring -> 12L
                page == WorkspacePage.Terminal && pending != null -> {
                    if (pending?.op != "terminal_poll" || terminalInput.isNotEmpty() ||
                        terminalPollInterval() == TERMINAL_INTERACTIVE_POLL_MS
                    ) TERMINAL_INPUT_REPLY_MS else 24L
                }
                page == WorkspacePage.Terminal && terminalActive -> {
                    val period = when {
                        requestedHistory != terminalHistory && requestedHistory != 0 -> TERMINAL_SCROLL_POLL_MS
                        requestedHistory != 0 -> TERMINAL_IDLE_POLL_MS
                        else -> terminalPollInterval()
                    }
                    val elapsed = if (requestedHistory != 0 && requestedHistory == terminalHistory) 0L
                        else SystemClock.elapsedRealtime() - terminalPolledAt
                    (period - elapsed)
                        .coerceAtLeast(TERMINAL_INPUT_REPLY_MS)
                }
                pending != null -> 40L
                else -> 160L
            }
            withTimeoutOrNull(interval) { wake.receive() }
        }
    }

    fun beginTransfer(next: WorkspaceTransfer) {
        if (closed || transferring) {
            next.close()
            return
        }
        error = ""
        downloadedUri = null
        transfer = next
        updateTransferStatus()
        wake.trySend(Unit)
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
            downloadedUri = active.downloadedUri
            active.close()
            transfer = null
        }
    }

    private fun isTransfer(op: String) =
        op.startsWith("upload_") || op.startsWith("download_") || op == "cancel_transfer"

    private fun dimensions() = JSONObject().put("rows", terminalSize.height).put("cols", terminalSize.width)

    private fun terminalPollInterval() =
        if (SystemClock.elapsedRealtime() - terminalActivityAt < 2_000) TERMINAL_INTERACTIVE_POLL_MS
        else TERMINAL_IDLE_POLL_MS

    private fun flushTerminalInput() {
        if (transferring || terminalInput.isEmpty() || !canRequest("terminal_send")) return
        var end = terminalInput.length.coerceAtMost(680)
        if (end < terminalInput.length && terminalInput[end - 1].isHighSurrogate()) end--
        val chunk = terminalInput.substring(0, end)
        val args = JSONObject().put("text", chunk)
        if (fastTerminalInput) args.put("input_only", true)
        else if (terminalHistory == 0) terminalRevision?.let { args.put("revision", it) }
        if (request("terminal_send", args)) terminalInput.delete(0, end)
    }

    private fun updateTerminal() {
        val sincePoll = SystemClock.elapsedRealtime() - terminalPolledAt
        when {
            terminalCloseRequested -> {
                terminalCloseRequested = false
                request("terminal_close")
            }
            !terminalActive -> {
                if (!terminalOpenRequested || terminalSize == IntSize.Zero) return
                terminalOpenRequested = false
                requestedHistory = 0
                history.reset()
                fastTerminalInput = false
                scrollbackRows = TERMINAL_HISTORY_ROWS
                terminalRevision = null
                terminalOpening = request("terminal_open", dimensions())
                if (terminalOpening) appliedSize = terminalSize
            }
            terminalInput.isNotEmpty() -> flushTerminalInput()
            terminalSize != appliedSize -> {
                if (request("terminal_resize", dimensions().put("scrollback", requestedHistory))) appliedSize = terminalSize
            }
            requestedHistory != terminalHistory -> {
                if (requestedHistory == 0 || sincePoll >= TERMINAL_SCROLL_POLL_MS) pollTerminal()
            }
            requestedHistory == 0 && sincePoll >= terminalPollInterval() -> pollTerminal()
            !terminalAlternateScreen -> history.before?.let { before ->
                request("terminal_history", JSONObject().put("before", before))
            }
        }
    }

    private fun pollTerminal() {
        val args = JSONObject().put("scrollback", requestedHistory)
        if (requestedHistory == terminalHistory) {
            terminalRevision?.let { args.put("revision", it) }
        } else if (requestedHistory > 0 && terminalHistory > 0) {
            args.put("scrollback_delta", requestedHistory - terminalHistory)
        }
        if (request("terminal_poll", args)) terminalPolledAt = SystemClock.elapsedRealtime()
    }

    private fun reply(request: Pending, data: JSONObject, copyClipboard: (String) -> Unit) {
        val op = request.op
        if (op == "terminal_open") terminalOpening = false
        if (op == "processes") {
            processes = data
            return
        }
        if (op == "list") listingInFlight = false
        if (op == "terminal_history" && data.optBoolean("ok")) {
            if (data.optBoolean("active")) {
                history.readPage(data)
            } else {
                terminalActive = false
                terminalInput.clear()
                history.reset()
            }
            return
        }
        if (op == "preview") {
            val document = preview?.takeIf { it.path == request.path } ?: return
            preview = if (data.optBoolean("ok")) document.copy(
                text = data.optString("text"), truncated = data.optBoolean("truncated"),
            ) else document.copy(error = fileError(data, "Couldn’t read this file."))
            return
        }
        if (!data.optBoolean("ok")) {
            if (op == "list") {
                listed = true
                failedDirectory = FolderRequest(request.path, request.pageCursor)
                directoryError = fileError(data, "Check the host’s shared folder and try again.")
                return
            }
            error = data.optString("error", "Workspace request failed.")
            if (op.startsWith("terminal_") && error == "Open the terminal first") {
                terminalActive = false
                terminalScreen = null
                terminalInput.clear()
            }
            return
        }
        error = ""
        when {
            op == "metrics" -> metrics = data
            op == "list" -> {
                val items = data.optJSONArray("entries")
                val page = buildList {
                    for (index in 0 until (items?.length() ?: 0)) {
                        val item = items?.optJSONObject(index) ?: continue
                        add(Entry(item.optString("name"), item.optBoolean("directory"), item.optLong("size"),
                            item.optLong("modified_unix")))
                    }
                }
                entries = if (request.pageCursor == null) page else (entries + page).distinctBy(Entry::name)
                nextPage = data.optJSONObject("next")
                listed = true
                directoryError = null
                rootName = data.optString("root_name", "Files").ifBlank { "Files" }
                omitted = data.optInt("omitted")
                truncated = data.optBoolean("truncated")
                path = request.path
            }
            op.startsWith("terminal_") -> {
                if (data.optBoolean("unchanged")) return
                val active = op != "terminal_close" && data.optBoolean("active")
                if (active && request.history > 0 && requestedHistory == 0) return
                val history = data.optInt("scrollback")
                val revision = if (data.has("revision")) data.optLong("revision") else null
                scrollbackRows = data.optInt("scrollback_rows", TERMINAL_HISTORY_ROWS).coerceIn(0, TERMINAL_HISTORY_ROWS)
                val changed = active != terminalActive || history != terminalHistory ||
                    revision == null || revision != terminalRevision
                terminalActive = active
                terminalAlternateScreen = data.optBoolean("alternate_screen")
                terminalMouseSgr = data.optBoolean("mouse_sgr")
                terminalApplicationCursor = data.optBoolean("application_cursor",
                    data.optJSONObject("screen")?.optBoolean("application_cursor") == true)
                fastTerminalInput = data.has("history_end")
                if (active) this.history.observeFrame(data) else this.history.reset()
                terminalHistory = history
                if (request.history != 0) requestedHistory += history - request.history
                requestedHistory = requestedHistory.coerceIn(0, scrollbackRows)
                terminalRevision = revision
                if (changed) {
                    if (active) terminalActivityAt = SystemClock.elapsedRealtime()
                    terminalView = data.optString("view")
                    terminalFirstRow = data.optInt("view_first_row").coerceIn(0, 80)
                    terminalScreen = data.optJSONObject("screen")
                }
                terminalShell = data.optString("shell")
                if (!terminalActive) terminalInput.clear()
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
