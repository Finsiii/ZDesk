package com.zerobits.zdesk

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.content.pm.ActivityInfo
import android.content.res.Configuration
import android.os.Bundle
import android.util.Log
import android.view.KeyEvent
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import kotlinx.coroutines.delay
import java.io.File

private val darkColors = darkColorScheme(
    primary = Color(0xFF9DB0FF),
    onPrimary = Color(0xFF142455),
    primaryContainer = Color(0xFF293459),
    onPrimaryContainer = Color(0xFFDCE4FF),
    secondary = Color(0xFFB6C4ED),
    secondaryContainer = Color(0xFF283149),
    onSecondaryContainer = Color(0xFFDFE7FF),
    background = Color(0xFF10121A),
    surface = Color(0xFF10121A),
    surfaceContainerLowest = Color(0xFF0E1017),
    surfaceContainerLow = Color(0xFF171A25),
    surfaceContainer = Color(0xFF1D2230),
    surfaceContainerHigh = Color(0xFF232939),
    surfaceContainerHighest = Color(0xFF2B3245),
    onSurface = Color(0xFFF3F4FA),
    onSurfaceVariant = Color(0xFFBEC4D4),
    outline = Color(0xFF8E96AC),
    outlineVariant = Color(0xFF373D4E),
)
private val lightColors = lightColorScheme(
    primary = Color(0xFF394FBD),
    onPrimary = Color.White,
    primaryContainer = Color(0xFFDEE5FF),
    onPrimaryContainer = Color(0xFF142455),
    secondary = Color(0xFF4E5C82),
    secondaryContainer = Color(0xFFE0E7FA),
    onSecondaryContainer = Color(0xFF202B47),
    background = Color(0xFFF8F9FD),
    surface = Color(0xFFF8F9FD),
    surfaceContainerLowest = Color.White,
    surfaceContainerLow = Color(0xFFF0F2FB),
    surfaceContainer = Color(0xFFE8ECF7),
    surfaceContainerHigh = Color(0xFFE2E6F2),
    surfaceContainerHighest = Color(0xFFDBE1EF),
    onSurface = Color(0xFF171B2B),
    onSurfaceVariant = Color(0xFF4B5368),
    outline = Color(0xFF717B93),
    outlineVariant = Color(0xFFC8CEDE),
)

private data class ConnectionAttempt(
    val address: String,
    val certificate: String,
    val workspace: Boolean,
    val path: ConnectionPath?,
    val page: WorkspacePage?,
)

private data class LanLinkPrompt(val device: HostDevice?)

class MainActivity : ComponentActivity() {
    private var handle by mutableLongStateOf(0)
    private var workspaceMode by mutableStateOf(false)
    private var desktopFullscreen by mutableStateOf(false)
    private var workspacePickerActive = false
    private var details by mutableStateOf(ConnectionDetails())
    private var notice by mutableStateOf("")
    private var lastReport by mutableStateOf("")
    private var diagnosticReport by mutableStateOf<String?>(null)
    private var codec by mutableStateOf("")
    private var rendered by mutableLongStateOf(0)
    private var audioLevel by mutableStateOf(1f)
    private var audioMuted by mutableStateOf(false)
    private var audioFailed by mutableStateOf(false)
    private var appearance by mutableStateOf(AppAppearance.Dark)
    private var pointerSensitivity by mutableStateOf(1.25f)
    private var heldModifiers by mutableStateOf(setOf<Int>())
    private val decoder = SurfaceDecoder()
    private val audio = AudioPlayback()
    private val identityPath by lazy { File(noBackupFilesDir, "device.identity").absolutePath }
    private val deviceStore by lazy { DeviceStore(getSharedPreferences("devices", MODE_PRIVATE)) }
    private var devices by mutableStateOf<List<HostDevice>>(emptyList())
    private var pendingDevice: HostDevice? = null
    private var attemptedDevice by mutableStateOf<HostDevice?>(null)
    private var attempt by mutableStateOf<ConnectionAttempt?>(null)
    private var showFailure by mutableStateOf(false)
    private var lanLinkPrompt by mutableStateOf<LanLinkPrompt?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        if (!BuildConfig.DEBUG) window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)

        devices = deviceStore.load()
        val savedAppearance = getPreferences(MODE_PRIVATE).getString("appearance", null)
        appearance = AppAppearance.entries.firstOrNull { it.name == savedAppearance } ?: AppAppearance.Dark
        pointerSensitivity = getPreferences(MODE_PRIVATE).getFloat("pointer_sensitivity", 1.25f)
            .takeIf { it.isFinite() }?.coerceIn(0.5f, 2.5f) ?: 1.25f
        setContent {
            val dark = when (appearance) {
                AppAppearance.Dark -> true
                AppAppearance.Light -> false
                AppAppearance.System -> isSystemInDarkTheme()
            }
            SideEffect {
                val bars = WindowCompat.getInsetsController(window, window.decorView)
                bars.isAppearanceLightStatusBars = !dark
                bars.isAppearanceLightNavigationBars = !dark
            }
            MaterialTheme(colorScheme = if (dark) darkColors else lightColors) {
                Surface(Modifier.fillMaxSize()) {
                    val session = handle
                    if (session > 0) {
                        BackHandler {
                            if (desktopFullscreen) desktopFullscreen = false else disconnect()
                        }
                        if (desktopFullscreen) {
                            DisposableEffect(Unit) {
                                val controller = WindowCompat.getInsetsController(window, window.decorView)
                                val bars = WindowInsetsCompat.Type.statusBars() or WindowInsetsCompat.Type.navigationBars()
                                val previousBehavior = controller.systemBarsBehavior
                                controller.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                                controller.hide(bars)
                                onDispose {
                                    controller.systemBarsBehavior = previousBehavior
                                    controller.show(bars)
                                }
                            }
                        }
                        LaunchedEffect(session) {
                            var previous = ""
                            var audioGeneration: Int? = null
                            while (session == handle) {
                                val next = ConnectionDetails.parse(NativeCore.details(session))
                                if (!workspaceMode && (next.state == "reconnecting" && details.state != "reconnecting" ||
                                    next.generation > 0 && details.generation != next.generation
                                )) {
                                    decoder.detach()
                                    heldModifiers = emptySet()
                                    rendered = 0
                                    codec = ""
                                }
                                details = next
                                if (next.state == "connected") {
                                    pendingDevice?.let { devices = deviceStore.remember(it) }
                                    pendingDevice = null
                                }
                                val nextAudioGeneration = next.generation.takeIf {
                                    !workspaceMode && next.state == "connected" && next.audio
                                }
                                if (audioGeneration != nextAudioGeneration) {
                                    audioGeneration = nextAudioGeneration
                                    audioFailed = false
                                    audio.detach()
                                    if (nextAudioGeneration != null) {
                                        audio.attach(session) {
                                            runOnUiThread {
                                                if (handle == session && details.generation == nextAudioGeneration &&
                                                    details.audio && details.state == "connected"
                                                ) audioFailed = true
                                            }
                                        }
                                    }
                                }
                                if (BuildConfig.DEBUG && workspaceMode && next.state != previous) {
                                    Log.i("ZDesk", "Workspace state=${next.state} path=${next.connectionType}")
                                } else if (BuildConfig.DEBUG && !workspaceMode &&
                                    (next.state != previous || rendered == 0L && next.frames % 30L in 1..8)
                                ) {
                                    Log.i("ZDesk", "Session state=${next.state} dimensions=${next.width}x${next.height} control=${next.control} path=${next.connectionType} generation=${next.generation} connectMs=${next.connectMs} received=${next.frames} dropped=${next.dropped}")
                                }
                                previous = next.state
                                if (next.state == "failed" || next.state == "closed") {
                                    val recovery = if (next.message.contains("certificate", ignoreCase = true)) {
                                        "Verify the imported certificate and confirm that the device is authorized on the host."
                                    } else ""
                                    disconnect(next.message.ifEmpty { "Session ended" }, recovery)
                                    break
                                }
                                if (!workspaceMode && next.frames > 240 && rendered == 0L) {
                                    disconnect("The Android decoder did not render video", VIDEO_RECOVERY)
                                    break
                                }
                                delay(250)
                            }
                        }
                        key(session, details.generation) {
                            if (workspaceMode) {
                                WorkspaceScreen(
                                    session, details, deviceName, attempt?.page,
                                    { workspacePickerActive = it },
                                    doctor = { diagnosticReport = details.report(codec, rendered, videoExpected = false) },
                                ) { disconnect() }
                            }
                            else SessionScreen(session)
                        }
                    } else if (showFailure) {
                        ConnectionFailure()
                    } else {
                        DevicesScreen(
                            devices, deviceStore.previousForm(), attemptedDevice, notice,
                            lastReport.takeIf { it.isNotEmpty() }?.let { report -> { diagnosticReport = report } },
                            connect = ::openDevice,
                            share = ::shareIdentity,
                            forget = { devices = deviceStore.forget(it) },
                            appearance = appearance,
                            setAppearance = { selected ->
                                appearance = selected
                                getPreferences(MODE_PRIVATE).edit().putString("appearance", selected.name).apply()
                            },
                            openLanLink = ::previewLanLink,
                        )
                    }
                    diagnosticReport?.let { ConnectionDoctor(it) }
                    lanLinkPrompt?.let { prompt ->
                        LanLinkConfirmation(prompt.device, { lanLinkPrompt = null }) {
                            lanLinkPrompt = null
                            prompt.device?.let { openDevice(it, null, ConnectionPath.Lan) }
                        }
                    }
                }
            }
        }
        handleLanLinkIntent(intent)
        if (BuildConfig.DEBUG && (intent.action == DEBUG_CONNECT || intent.action == DEBUG_WORKSPACE)) {
            val address = intent.getStringExtra("address")
            val certificate = intent.getStringExtra("hostCertificate")
            if (address != null && certificate != null) {
                connect(address, certificate, workspace = intent.action == DEBUG_WORKSPACE)
            }
        }
        if (BuildConfig.DEBUG && intent.action == DEBUG_CERTIFICATE) {
            getExternalFilesDir(null)?.let { directory ->
                File(directory, "zdesk-test-device.cert").writeText(NativeCore.publicIdentity(identityPath))
            }
        }
    }

    override fun onStop() {
        if (!workspaceMode || !workspacePickerActive) disconnect()
        super.onStop()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleLanLinkIntent(intent)
        if (BuildConfig.DEBUG && intent.action == DEBUG_ORIENTATION) {
            requestedOrientation = if (intent.getBooleanExtra("landscape", false)) {
                ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE
            } else {
                ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
            }
        }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        if (BuildConfig.DEBUG) Log.i("ZDesk", "Configuration orientation=${newConfig.orientation} activeSession=${handle != 0L}")
    }

    override fun onDestroy() {
        disconnect()
        audio.close()
        decoder.close()
        super.onDestroy()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus) send(RELEASE)
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (!workspaceMode && details.control && handle != 0L) {
            RemoteKeyboard.physical(event)?.let { key ->
                if (event.action == KeyEvent.ACTION_DOWN || event.action == KeyEvent.ACTION_UP) {
                    send(KEY, key, if (event.action == KeyEvent.ACTION_DOWN) 1 else 0)
                    return true
                }
            }
        }
        return super.dispatchKeyEvent(event)
    }

    private val deviceName: String
        get() = attemptedDevice?.name?.takeIf(String::isNotBlank) ?: "Linux host"

    private fun handleLanLinkIntent(intent: Intent) {
        if (intent.action == Intent.ACTION_VIEW) intent.dataString?.let(::previewLanLink)
    }

    private fun previewLanLink(value: String) {
        if (handle == 0L) lanLinkPrompt = LanLinkPrompt(readLanLink(value))
    }

    private fun openDevice(device: HostDevice, page: WorkspacePage?, path: ConnectionPath) {
        attemptedDevice = device
        pendingDevice = device
        connect(device.address, device.certificate, page != null, path, page)
    }

    private fun connect(
        address: String, certificate: String, workspace: Boolean,
        path: ConnectionPath? = null, page: WorkspacePage? = null,
    ) {
        if (handle != 0L) return
        attempt = ConnectionAttempt(address, certificate, workspace, path, page)
        showFailure = false
        try {
            notice = ""
            lastReport = ""
            diagnosticReport = null
            details = ConnectionDetails()
            codec = ""
            rendered = 0
            workspaceMode = workspace
            handle = NativeCore.openSelected(identityPath, address.trim(), certificate.trim(), path?.id ?: 0, workspace)
        } catch (error: IllegalArgumentException) {
            pendingDevice = null
            notice = error.localizedMessage ?: "Could not open session"
            showFailure = true
        }
    }

    private fun disconnect(message: String = "", recovery: String = "") {
        val session = handle
        if (session == 0L) return
        if (message.isNotBlank() || details.state == "connected") {
            val snapshot = details.report(codec, rendered, videoExpected = !workspaceMode)
            lastReport = if (recovery.isBlank()) snapshot else "$snapshot\n\n$recovery"
        }
        pendingDevice = null
        handle = 0
        desktopFullscreen = false
        workspaceMode = false
        workspacePickerActive = false
        diagnosticReport = null
        heldModifiers = emptySet()
        audio.detach()
        audioFailed = false
        decoder.detach()
        NativeCore.close(session)
        details = ConnectionDetails()
        notice = if (recovery.isBlank()) message else "$message\n$recovery"
        showFailure = message.isNotBlank()
    }

    private fun send(kind: Int, a: Int = 0, b: Int = 0) {
        if (kind == RELEASE) heldModifiers = emptySet()
        val session = handle
        if (session != 0L && !workspaceMode && details.control) NativeCore.input(session, kind, a, b)
    }

    private fun shareIdentity() {
        try {
            val public = NativeCore.publicIdentity(identityPath)
            val share = Intent(Intent.ACTION_SEND).setType("text/plain")
                .putExtra(Intent.EXTRA_TEXT, public)
            startActivity(Intent.createChooser(share, "Share ZDesk device certificate"))
        } catch (error: IllegalStateException) {
            notice = error.localizedMessage ?: "Could not load device identity"
        }
    }

    @Composable
    private fun SessionScreen(session: Long) {
        val description = details
        if (description.state != "connected") {
            SessionWaiting(deviceName, description.state == "reconnecting") { disconnect() }
            return
        }
        val path = when (description.connectionType) {
            "direct" -> "Direct session"
            "relay" -> "TURN relay session"
            else -> "LAN session"
        }
        var trackpad by remember { mutableStateOf(false) }
        var keyboard by remember { mutableStateOf(false) }
        var shortcuts by remember { mutableStateOf(false) }
        var controls by remember { mutableStateOf(false) }
        var volumeDialog by remember { mutableStateOf(false) }
        var pointerDialog by remember { mutableStateOf(false) }
        var surface by remember { mutableStateOf<RemoteSurface?>(null) }
        val landscape = LocalConfiguration.current.orientation == Configuration.ORIENTATION_LANDSCAPE
        val fullscreen = {
            controls = false
            keyboard = false
            desktopFullscreen = true
        }
        val togglePointer = {
            trackpad = !trackpad
            send(RELEASE)
        }
        Column(Modifier.fillMaxSize().safeDrawingPadding().imePadding()) {
            if (!desktopFullscreen) Row(
                Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                DeviceIconButton(DeviceGlyph.Arrow, "Disconnect from $deviceName") { disconnect() }
                Column(Modifier.weight(1f)) {
                    Text(deviceName, style = MaterialTheme.typography.titleMedium, maxLines = 1,
                        overflow = TextOverflow.Ellipsis)
                    Text(
                        if (description.control) path else "$path · View only",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1, overflow = TextOverflow.Ellipsis,
                    )
                    if (description.width > 0 && landscape) {
                        val size = "${description.width} × ${description.height}"
                        Text(if (codec.isBlank()) size else "$size · $rendered rendered",
                            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
                if (description.control) {
                    SessionIconButton(SessionGlyph.Keyboard, if (keyboard) "Hide keyboard" else "Show keyboard") {
                        keyboard = !keyboard
                    }
                }
                SessionIconButton(SessionGlyph.Fullscreen, "Full screen", fullscreen)
                Box {
                    TextButton(onClick = { controls = true }) { Text("Options") }
                    DropdownMenu(expanded = controls, onDismissRequest = { controls = false }) {
                        DropdownMenuItem(text = { Text("Full screen") }, onClick = fullscreen)
                        DropdownMenuItem(
                            text = { Text("Connection Doctor") },
                            onClick = {
                                controls = false
                                send(RELEASE)
                                diagnosticReport = description.report(codec, rendered)
                            },
                        )
                        DropdownMenuItem(text = { Text("Reset zoom") }, onClick = {
                            surface?.resetViewport()
                            controls = false
                        })
                        if (description.control) {
                            DropdownMenuItem(text = { Text(if (trackpad) "Direct touch" else "Trackpad") },
                                onClick = { togglePointer(); controls = false })
                            DropdownMenuItem(text = { Text(if (keyboard) "Hide keyboard" else "Show keyboard") },
                                onClick = { keyboard = !keyboard; controls = false })
                            DropdownMenuItem(text = { Text(if (shortcuts) "Hide shortcuts" else "Show shortcuts") },
                                onClick = { shortcuts = !shortcuts; controls = false })
                            DropdownMenuItem(text = { Text("Trackpad sensitivity") }, onClick = {
                                controls = false
                                pointerDialog = true
                            })
                            for ((label, button) in listOf("Right click" to RIGHT, "Middle click" to MIDDLE)) {
                                DropdownMenuItem(text = { Text(label) }, onClick = {
                                    send(button, 1)
                                    send(button, 0)
                                    controls = false
                                })
                            }
                        }
                        if (description.audio && !audioFailed) {
                            DropdownMenuItem(text = { Text(if (audioMuted) "Unmute audio" else "Mute audio") },
                                onClick = {
                                    audioMuted = !audioMuted
                                    updateAudioGain()
                                    controls = false
                                })
                            DropdownMenuItem(text = { Text("Audio volume") }, onClick = {
                                controls = false
                                volumeDialog = true
                            })
                        } else if (audioFailed) {
                            DropdownMenuItem(text = { Text("Audio output unavailable") }, enabled = false, onClick = {})
                        }
                    }
                }
            }
            Box(Modifier.weight(1f).fillMaxWidth().background(Color.Black), contentAlignment = Alignment.Center) {
                if (description.width > 0 && description.height > 0) {
                    AndroidView(
                        modifier = Modifier.aspectRatio(description.width.toFloat() / description.height, matchHeightConstraintsFirst = landscape),
                        factory = { context ->
                            RemoteSurface(context, decoder, session, description.width, description.height,
                                onRendered = { decoderName, count ->
                                    runOnUiThread {
                                        if (handle == session && details.generation == description.generation) {
                                            codec = decoderName
                                            rendered = count
                                        }
                                    }
                                },
                                onError = { error ->
                                    runOnUiThread {
                                        if (handle == session && details.generation == description.generation) {
                                            disconnect(error, VIDEO_RECOVERY)
                                        }
                                    }
                                },
                            ).also { surface = it }
                        },
                        update = {
                            it.control = description.control
                            it.trackpad = trackpad
                            it.sensitivity = pointerSensitivity
                        },
                    )
                } else {
                    Column(horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                        modifier = Modifier.padding(20.dp)) {
                        CircularProgressIndicator()
                        Text("Waiting for the host’s desktop", color = Color.White)
                    }
                }
            }
            if (!desktopFullscreen) {
                if (description.control && (shortcuts || keyboard)) {
                    ShortcutRow()
                    if (keyboard) KeyboardField()
                }
                if (!keyboard || !description.control) {
                    if (!landscape && description.width > 0) {
                        val dimensions = "${description.width} × ${description.height}"
                        Text(
                            if (codec.isBlank()) dimensions else "$dimensions · $rendered rendered",
                            Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
                            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                            textAlign = TextAlign.Center,
                        )
                    }
                    Surface(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp),
                        shape = MaterialTheme.shapes.large,
                        color = MaterialTheme.colorScheme.surfaceContainer,
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                    ) {
                        Row(
                            Modifier.fillMaxWidth().padding(horizontal = 4.dp),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                if (description.control) {
                                    SessionIconButton(
                                        SessionGlyph.Pointer,
                                        if (trackpad) "Switch to direct touch" else "Switch to trackpad",
                                        togglePointer,
                                    )
                                    Text(if (trackpad) "Trackpad" else "Touch", style = MaterialTheme.typography.labelMedium)
                                }
                                SessionIconButton(SessionGlyph.Reset, "Reset zoom") { surface?.resetViewport() }
                            }
                            TextButton(onClick = { disconnect() }) { Text("Disconnect") }
                        }
                    }
                }
            }
        }
        if (pointerDialog && description.control) {
            val close = {
                getPreferences(MODE_PRIVATE).edit().putFloat("pointer_sensitivity", pointerSensitivity).apply()
                pointerDialog = false
            }
            AlertDialog(
                onDismissRequest = close,
                title = { Text("Trackpad sensitivity") },
                text = {
                    Column {
                        Text("${(pointerSensitivity * 100).toInt()}%")
                        Slider(value = pointerSensitivity, onValueChange = { pointerSensitivity = it },
                            valueRange = 0.5f..2.5f, steps = 7)
                    }
                },
                confirmButton = { TextButton(onClick = close) { Text("Done") } },
            )
        }
        if (volumeDialog && description.audio && !audioFailed) {
            AlertDialog(
                onDismissRequest = { volumeDialog = false },
                title = { Text("Audio volume") },
                text = {
                    Column {
                        Text("${(audioLevel * 100).toInt()}%")
                        Slider(value = audioLevel, onValueChange = {
                            audioLevel = it
                            updateAudioGain()
                        })
                    }
                },
                confirmButton = { TextButton(onClick = { volumeDialog = false }) { Text("Done") } },
            )
        }
    }

    private fun updateAudioGain() = audio.setGain(if (audioMuted) 0f else audioLevel)

    @Composable
    private fun ConnectionFailure() {
        val dismiss = { showFailure = false }
        BackHandler(onBack = dismiss)
        Column(Modifier.fillMaxSize().safeDrawingPadding(), horizontalAlignment = Alignment.CenterHorizontally) {
            Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp)) {
                DeviceIconButton(DeviceGlyph.Arrow, "Back to devices", dismiss)
            }
            Column(
                Modifier.weight(1f).widthIn(max = 460.dp).fillMaxWidth().verticalScroll(rememberScrollState())
                    .padding(horizontal = 24.dp, vertical = 20.dp),
                verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                DeviceIcon(DeviceGlyph.Display, Modifier.size(62.dp), MaterialTheme.colorScheme.error)
                Text("Connection failed", style = MaterialTheme.typography.headlineSmall,
                    textAlign = TextAlign.Center)
                Text("Couldn’t connect to $deviceName.", textAlign = TextAlign.Center)
                Column(Modifier.fillMaxWidth()) {
                    DiagnosticRow("Reason", notice)
                    attempt?.path?.let { DiagnosticRow("Connection path", it.label) }
                }
                attempt?.let { last ->
                    Button(
                        onClick = {
                            pendingDevice = attemptedDevice
                            connect(last.address, last.certificate, last.workspace, last.path, last.page)
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) { Text("Retry connection") }
                }
                if (lastReport.isNotBlank()) {
                    OutlinedButton(onClick = { diagnosticReport = lastReport }, modifier = Modifier.fillMaxWidth()) {
                        Text("Connection Doctor")
                    }
                }
            }
        }
    }

    @Composable
    private fun ConnectionDoctor(report: String) {
        var copied by remember(report) { mutableStateOf(false) }
        val dismiss = { diagnosticReport = null }
        val lines = remember(report) { report.lines().filter(String::isNotBlank) }
        Dialog(
            onDismissRequest = dismiss,
            properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
        ) {
            Surface(Modifier.fillMaxSize()) {
                Column(Modifier.fillMaxSize().safeDrawingPadding(), horizontalAlignment = Alignment.CenterHorizontally) {
                    Row(
                        Modifier.fillMaxWidth().padding(horizontal = 4.dp).heightIn(min = 56.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        DeviceIconButton(DeviceGlyph.Arrow, "Close connection diagnostics", dismiss)
                        Text("Connection Doctor", style = MaterialTheme.typography.titleLarge)
                    }
                    Column(
                        Modifier.weight(1f).widthIn(max = 640.dp).fillMaxWidth()
                            .verticalScroll(rememberScrollState()).padding(horizontal = 20.dp, vertical = 8.dp),
                    ) {
                        Text("Connection", Modifier.padding(bottom = 8.dp), style = MaterialTheme.typography.titleMedium)
                        for (line in lines) {
                            val metric = line.split(" · ", limit = 2)
                            when {
                                line == "Host" || line == "Session" -> Text(
                                    line, Modifier.padding(top = 18.dp, bottom = 8.dp),
                                    style = MaterialTheme.typography.titleMedium,
                                )
                                metric.size == 2 -> DiagnosticRow(metric[0], metric[1])
                                else -> Text(
                                    line, Modifier.padding(vertical = 10.dp),
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                    }
                    OutlinedButton(onClick = {
                        getSystemService(ClipboardManager::class.java).setPrimaryClip(
                            ClipData.newPlainText("ZDesk Connection Doctor", "ZDesk Connection Doctor\n\n$report"),
                        )
                        copied = true
                    }, modifier = Modifier.widthIn(max = 640.dp).fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp)) {
                        Text(if (copied) "Copied" else "Copy report")
                    }
                }
            }
        }
    }

    @Composable
    private fun ShortcutRow() {
        var functions by remember { mutableStateOf(false) }
        val keyPadding = PaddingValues(horizontal = 8.dp, vertical = 8.dp)
        Row(
            Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainer)
                .horizontalScroll(rememberScrollState()).padding(horizontal = 4.dp),
            horizontalArrangement = Arrangement.SpaceEvenly,
        ) {
            for ((label, key) in listOf("Ctrl" to 29, "Alt" to 56, "Shift" to 42, "Super" to 125)) {
                TextButton(
                    onClick = {
                        val down = key !in heldModifiers
                        heldModifiers = if (down) heldModifiers + key else heldModifiers - key
                        send(KEY, key, if (down) 1 else 0)
                    },
                    colors = ButtonDefaults.textButtonColors(
                        contentColor = if (key in heldModifiers) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                    ),
                    contentPadding = keyPadding,
                ) { Text(label, maxLines = 1, softWrap = false) }
            }
            TextButton(onClick = { functions = true }, contentPadding = keyPadding) { Text("Keys", maxLines = 1, softWrap = false) }
        }
        DropdownMenu(expanded = functions, onDismissRequest = { functions = false }) {
            for ((label, key) in listOf("Esc" to 1, "Tab" to 15) +
                (1..12).map { "F$it" to when (it) { 11 -> 87; 12 -> 88; else -> 58 + it } }) {
                DropdownMenuItem(text = { Text(label) }, onClick = {
                    send(KEY, key, 1)
                    send(KEY, key, 0)
                    functions = false
                })
            }
        }
    }

    @Composable
    private fun KeyboardField() {
        val focus = remember { FocusRequester() }
        val ime = LocalSoftwareKeyboardController.current
        var unsupported by remember { mutableStateOf(false) }
        LaunchedEffect(Unit) {
            focus.requestFocus()
            ime?.show()
        }
        OutlinedTextField(
            value = "",
            onValueChange = {
                if (it.isNotEmpty()) unsupported = !RemoteKeyboard.sendText(it) { code, down -> send(KEY, code, down) }
            },
            label = { Text(if (unsupported) "Some characters were skipped" else "Type on the host") },
            singleLine = true,
            keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, imeAction = ImeAction.Send),
            keyboardActions = KeyboardActions(onSend = { send(KEY, 28, 1); send(KEY, 28, 0) }),
            modifier = Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = 8.dp).focusRequester(focus),
        )
    }

    companion object {
        private const val DEBUG_CONNECT = "com.zerobits.zdesk.DEBUG_CONNECT"
        private const val DEBUG_WORKSPACE = "com.zerobits.zdesk.DEBUG_WORKSPACE"
        private const val DEBUG_CERTIFICATE = "com.zerobits.zdesk.DEBUG_CERTIFICATE"
        private const val DEBUG_ORIENTATION = "com.zerobits.zdesk.DEBUG_ORIENTATION"
        private const val VIDEO_RECOVERY =
            "Reconnect and try a lower resolution on the host if video still fails."
    }
}
