package com.zerobits.zdesk

import android.content.ClipData
import android.content.ClipboardManager
import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.pm.ActivityInfo
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.net.Uri
import android.net.ConnectivityManager
import android.os.Bundle
import android.system.ErrnoException
import android.util.Log
import android.view.KeyEvent
import android.view.WindowManager
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.Lifecycle
import com.google.zxing.client.android.Intents
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.io.IOException

private data class ConnectionAttempt(
    val address: String,
    val certificate: String,
    val workspace: Boolean,
    val path: ConnectionPath?,
    val page: WorkspacePage?,
)

private data class LanLinkPrompt(val device: HostDevice?)

private data class SessionProblem(val title: String, val nextStep: String)

private fun sessionProblem(message: String, path: ConnectionPath?): SessionProblem {
    val reason = message.substringBefore('\n').lowercase()
    return when {
        "enrollment" in reason || "node could not start" in reason -> SessionProblem(
            "Tailscale sign-in needed", "Open Settings → Sign in to Tailscale, then try connecting again.",
        )
        listOf("certificate", "unauthorized", "authentication", "permission denied").any { it in reason } -> SessionProblem(
            "Access was refused", "Check this phone’s access on the laptop. Scan a fresh ZDesk QR if the host removed the device.",
        )
        "decoder" in reason || "render video" in reason -> SessionProblem(
            "The phone couldn’t display video", "Retry the connection. If the screen stays blank, open Connection Doctor to check the decoder.",
        )
        "capture" in reason || "pipewire" in reason || "portal" in reason -> SessionProblem(
            "The laptop couldn’t share its screen", "Check the screen sharing permission and make sure the laptop is unlocked.",
        )
        "close_notify" in reason || "early eof" in reason || "unexpected eof" in reason -> SessionProblem(
            "The laptop closed the connection", "If another ZDesk session is open, disconnect it and try again.",
        )
        path == ConnectionPath.Tailscale || "tailscale" in reason -> SessionProblem(
            "The laptop is unreachable", "Check that ZDesk is running on the laptop and both devices are signed in to the same tailnet.",
        )
        else -> SessionProblem(
            "The connection didn’t finish", "Check that the laptop is online and ZDesk is running, then try again.",
        )
    }
}

class MainActivity : ComponentActivity() {
    private var handle by mutableLongStateOf(0)
    private var phoneOnline by mutableStateOf(true)
    private var phoneInternet by mutableStateOf<Boolean?>(null)
    private val deviceHealth = mutableStateMapOf<Pair<String, String>, DeviceHealth>()
    private var suspendedSession: ConnectionAttempt? = null
    private var workspaceMode by mutableStateOf(false)
    private var desktopFullscreen by mutableStateOf(false)
    private var workspacePickerActive = false
    private var details by mutableStateOf(ConnectionDetails())
    private var notice by mutableStateOf("")
    private var lastReport by mutableStateOf("")
    private var diagnosticReport by mutableStateOf<String?>(null)
    private var codec by mutableStateOf("")
    private var playback by mutableStateOf(VideoPlayback())
    private val rendered get() = playback.rendered
    private var audioLevel by mutableStateOf(1f)
    private var audioMuted by mutableStateOf(false)
    private var audioFailed by mutableStateOf(false)
    private var appearance by mutableStateOf(AppAppearance.Dark)
    private var pointerSensitivity by mutableStateOf(1.25f)
    private var trackpadMode by mutableStateOf(true)
    private var streamHeight by mutableStateOf(0)
    private var heldModifiers by mutableStateOf(setOf<Int>())
    private val decoder = SurfaceDecoder()
    private val audio = AudioPlayback()
    private val tailscaleFixture by lazy {
        BuildConfig.DEBUG && intent.action in setOf(DEBUG_CERTIFICATE, DEBUG_CONNECT, DEBUG_WORKSPACE) &&
            intent.getBooleanExtra("tailscaleFixture", false)
    }
    private val fixtureDirectory by lazy { File(noBackupFilesDir, "zdesk-tsnet-fixture") }
    private val identityDirectory by lazy { if (tailscaleFixture) fixtureDirectory else noBackupFilesDir }
    private val identityPath by lazy { File(identityDirectory, "device.identity").absolutePath }
    private val deviceStore by lazy { DeviceStore(getSharedPreferences("devices", MODE_PRIVATE)) }
    private val tailscaleConfig by lazy { File(identityDirectory, "tailscale.json") }
    private var tailscaleIncluded by mutableStateOf(BuildConfig.ZDESK_TSNET_INCLUDED)
    private var tailscaleConfigured by mutableStateOf(false)
    private var tailscaleImporting by mutableStateOf(false)
    private var tailscaleSigningIn by mutableStateOf(false)
    private var tailscaleLoginUrl by mutableStateOf<Uri?>(null)
    private var pendingTailnetPair by mutableStateOf<String?>(null)
    private var tailscaleNetworkMonitor: TailscaleNetworkMonitor? = null
    private var devices by mutableStateOf<List<HostDevice>>(emptyList())
    private var pendingDevice: HostDevice? = null
    private var attemptedDevice by mutableStateOf<HostDevice?>(null)
    private var attempt by mutableStateOf<ConnectionAttempt?>(null)
    private var showFailure by mutableStateOf(false)
    private var lanLinkPrompt by mutableStateOf<LanLinkPrompt?>(null)
    private var pairingInProgress by mutableStateOf(false)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (BuildConfig.DEBUG && intent.action == DEBUG_CLEAR_TSNET_FIXTURE) {
            fixtureDirectory.deleteRecursively()
            finish()
            return
        }
        enableEdgeToEdge()
        if (!BuildConfig.DEBUG) window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)

        devices = deviceStore.load()
        tailscaleConfigured = tailscaleIncluded && tailscaleConfig.isFile
        val savedAppearance = getPreferences(MODE_PRIVATE).getString("appearance", null)
        appearance = AppAppearance.entries.firstOrNull { it.name == savedAppearance } ?: AppAppearance.Dark
        pointerSensitivity = getPreferences(MODE_PRIVATE).getFloat("pointer_sensitivity", 1.25f)
            .takeIf { it.isFinite() }?.coerceIn(0.5f, 2.5f) ?: 1.25f
        trackpadMode = getPreferences(MODE_PRIVATE).getBoolean("trackpad_mode", true)
        val savedHeight = getPreferences(MODE_PRIVATE).getInt("stream_height", 0)
        streamHeight = StreamResolution.choices.firstOrNull { it.height == savedHeight && it.supported() }?.height ?: 0
        setContent {
            val activityScope = rememberCoroutineScope()
            var signInJob by remember { mutableStateOf<Job?>(null) }
            val startTailscaleSignIn: () -> Unit = {
                if (canPair() && tailscaleIncluded) {
                    monitorTailscaleNetwork()
                    tailscaleSigningIn = true
                    tailscaleImporting = true
                    signInJob = activityScope.launch {
                        val signedIn = try {
                            signInToTailscale(tailscaleConfig) { uri ->
                                tailscaleLoginUrl = uri
                                openTailscaleBrowser(uri)
                            }
                        } catch (error: IllegalStateException) {
                            pendingTailnetPair = null
                            notice = error.message ?: "Tailscale sign-in could not start."
                            return@launch
                        } finally {
                            tailscaleImporting = false
                            tailscaleSigningIn = false
                            tailscaleLoginUrl = null
                            signInJob = null
                        }
                        val pairing = pendingTailnetPair
                        pendingTailnetPair = null
                        if (signedIn) {
                            tailscaleConfigured = true
                            notice = "Tailscale is ready."
                            if (pairing != null) {
                                lifecycle.currentStateFlow.first { it.isAtLeast(Lifecycle.State.RESUMED) }
                                if (canPair()) {
                                    pairingInProgress = true
                                    pairHost(pairing)
                                }
                            }
                        } else {
                            notice = "Tailscale sign-in did not finish. Try again from Settings."
                        }
                    }
                }
            }
            val scanQr = rememberLauncherForActivityResult(ScanContract()) { result ->
                val value = result.contents ?: return@rememberLauncherForActivityResult
                if (canPair()) {
                    pairingInProgress = true
                    activityScope.launch { pairHost(value) }
                }
            }
            val pairingImage = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { source ->
                if (source != null && canPair()) {
                    pairingInProgress = true
                    activityScope.launch {
                        try {
                            val value = withContext(Dispatchers.IO) { readPairingImage(contentResolver, source) }
                            if (value != null) pairHost(value)
                            else notice = "No QR code found in this image."
                        } catch (_: PairingImageTooLarge) {
                            notice = "Choose a QR image up to 8 MiB."
                        } catch (_: SecurityException) {
                            notice = "ZDesk could not read the selected image."
                        } catch (_: IOException) {
                            notice = "ZDesk could not open the selected image."
                        } finally {
                            pairingInProgress = false
                        }
                    }
                }
            }
            val enrollmentPicker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { source ->
                if (source == null || handle != 0L) {
                    tailscaleImporting = false
                } else {
                    tailscaleImporting = true
                    activityScope.launch {
                        try {
                            withContext(Dispatchers.IO) {
                                installTailscaleEnrollment(contentResolver, source, tailscaleConfig)
                            }
                            tailscaleConfigured = true
                            notice = "Tailscale configuration installed."
                        } catch (_: InvalidTailscaleEnrollment) {
                            notice = "Select a valid Tailscale enrollment JSON file up to 16 KiB."
                        } catch (_: SecurityException) {
                            notice = "ZDesk could not read the selected configuration."
                        } catch (_: IOException) {
                            notice = "ZDesk could not import the configuration."
                        } catch (_: ErrnoException) {
                            notice = "ZDesk could not store the configuration securely."
                        } finally {
                            tailscaleImporting = false
                        }
                    }
                }
            }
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
            ZDeskTheme(dark) {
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
                            var previousAttempt = 0
                            var audioGeneration: Int? = null
                            while (session == handle) {
                                val next = ConnectionDetails.parse(NativeCore.details(session))
                                if (!workspaceMode && (next.state == "reconnecting" && details.state != "reconnecting" ||
                                    next.generation > 0 && details.generation != next.generation
                                )) {
                                    decoder.detach()
                                    heldModifiers = emptySet()
                                    playback = VideoPlayback()
                                    codec = ""
                                }
                                details = next
                                if (next.state == "connected") {
                                    if (previous != "connected") recordDeviceHealth(DeviceHealth.Reached)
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
                                    (next.state != previous || next.reconnectAttempt != previousAttempt ||
                                        rendered == 0L && next.frames % 30L in 1..8)
                                ) {
                                    Log.i("ZDesk", "Session state=${next.state} dimensions=${next.width}x${next.height} control=${next.control} path=${next.connectionType} generation=${next.generation} connectMs=${next.connectMs} received=${next.frames} dropped=${next.dropped} attempt=${next.reconnectAttempt}")
                                }
                                previous = next.state
                                previousAttempt = next.reconnectAttempt
                                if (next.state == "failed" || next.state == "closed") {
                                    if (next.state == "failed" && phoneOnline) recordDeviceHealth(DeviceHealth.Failed)
                                    val recovery = if (next.message.contains("certificate", ignoreCase = true)) {
                                        "Verify the imported certificate and confirm that the device is authorized on the host."
                                    } else ""
                                    disconnect(next.message.ifEmpty { "Session ended" }, recovery)
                                    break
                                }
                                if (!workspaceMode && next.state == "connected") {
                                    if (NativeCore.refreshStalledVideo(session, next.generation, rendered)) {
                                        if (BuildConfig.DEBUG) Log.i("ZDesk", "Refreshing stalled video at ${next.height}p")
                                    } else if (next.frames > 240 && rendered == 0L) {
                                        handleVideoFailure("The Android decoder did not render video")
                                        break
                                    }
                                }
                                delay(250)
                            }
                        }
                        key(session, details.generation) {
                            if (workspaceMode) {
                                WorkspaceScreen(
                                    session, details, deviceName, attempt?.page,
                                    phoneOnline, phoneInternet,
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
                            devices, { deviceHealth[it.address to it.certificate] ?: DeviceHealth.Unchecked },
                            deviceStore.previousForm(), attemptedDevice, notice,
                            lastReport.takeIf { it.isNotEmpty() }?.let { report -> { diagnosticReport = report } },
                            connect = ::openDevice,
                            share = ::shareIdentity,
                            forget = {
                                deviceHealth.remove(it.address to it.certificate)
                                devices = deviceStore.forget(it)
                            },
                            appearance = appearance,
                            setAppearance = { selected ->
                                appearance = selected
                                getPreferences(MODE_PRIVATE).edit().putString("appearance", selected.name).apply()
                            },
                            scanQr = {
                                if (canPair()) {
                                    if (packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)) {
                                        scanQr.launch(ScanOptions()
                                            .setCaptureActivity(PairingCaptureActivity::class.java)
                                            .setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                                            .setPrompt("Scan the ZDesk QR code on your Linux host")
                                            .setBeepEnabled(false)
                                            .addExtra(Intents.Scan.SCAN_TYPE, Intents.Scan.MIXED_SCAN))
                                    } else {
                                        notice = "No camera available. Use Scan QR image in Add device."
                                    }
                                }
                            },
                            scanQrImage = {
                                if (canPair()) {
                                    try {
                                        pairingImage.launch(arrayOf("image/*"))
                                    } catch (_: ActivityNotFoundException) {
                                        notice = "No document picker is available."
                                    }
                                }
                            },
                            pairingInProgress = pairingInProgress,
                            openLanLink = ::previewLanLink,
                            tailscale = TailscaleAvailability(tailscaleIncluded, tailscaleConfigured, tailscaleImporting),
                            signInTailscale = startTailscaleSignIn,
                            importTailscale = {
                                if (canPair()) {
                                    if (tailscaleIncluded && NativeCore.tailscaleBuilt()) {
                                        tailscaleImporting = true
                                        try {
                                            enrollmentPicker.launch(arrayOf("application/json", "text/plain", "application/octet-stream"))
                                        } catch (_: ActivityNotFoundException) {
                                            tailscaleImporting = false
                                            notice = "No document picker is available."
                                        }
                                    } else {
                                        tailscaleIncluded = false
                                        notice = "Embedded Tailscale is unavailable in this build."
                                    }
                                }
                            },
                        )
                    }
                    diagnosticReport?.let { ConnectionDoctor(it) }
                    if (tailscaleSigningIn) {
                        AlertDialog(
                            onDismissRequest = {},
                            title = { Text("Tailscale sign-in") },
                            text = {
                                Text(if (tailscaleLoginUrl == null) "Preparing secure sign-in…"
                                    else "Finish sign-in in your browser, then return to ZDesk.")
                            },
                            confirmButton = {
                                tailscaleLoginUrl?.let { uri ->
                                    TextButton(onClick = { openTailscaleBrowser(uri) }) { Text("Open browser") }
                                }
                            },
                            dismissButton = {
                                TextButton(onClick = {
                                    pendingTailnetPair = null
                                    signInJob?.cancel()
                                }) { Text("Cancel") }
                            },
                        )
                    } else if (pendingTailnetPair != null) {
                        AlertDialog(
                            onDismissRequest = { pendingTailnetPair = null },
                            title = { Text("Connect through Tailscale") },
                            text = { Text("Sign in to the host’s tailnet. ZDesk will continue pairing after sign-in.") },
                            confirmButton = { Button(onClick = startTailscaleSignIn) { Text("Sign in") } },
                            dismissButton = {
                                TextButton(onClick = { pendingTailnetPair = null }) { Text("Cancel") }
                            },
                        )
                    }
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
                val path = ConnectionPath.entries.firstOrNull { it.id == intent.getIntExtra("provider", 0) }
                connect(address, certificate, workspace = intent.action == DEBUG_WORKSPACE, path = path)
            }
        }
        if (BuildConfig.DEBUG && intent.action == DEBUG_CERTIFICATE) {
            getExternalFilesDir(null)?.let { directory ->
                if (tailscaleFixture) {
                    fixtureDirectory.mkdirs()
                    val source = File(directory, "zdesk-tsnet-fixture.json")
                    val enrolled = runCatching {
                        installTailscaleEnrollment(contentResolver, android.net.Uri.fromFile(source), tailscaleConfig)
                    }.isSuccess
                    if (enrolled) {
                        File(directory, "zdesk-tsnet-fixture.cert").writeText(NativeCore.publicIdentity(identityPath))
                    }
                } else {
                    File(directory, "zdesk-test-device.cert").writeText(NativeCore.publicIdentity(identityPath))
                }
            }
        }
    }

    override fun onStart() {
        super.onStart()
        val resume = suspendedSession ?: return
        suspendedSession = null
        connect(resume.address, resume.certificate, resume.workspace, resume.path, resume.page)
    }

    override fun onStop() {
        if (handle != 0L && (!workspaceMode || !workspacePickerActive)) {
            suspendedSession = attempt
            disconnect()
        }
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
        tailscaleNetworkMonitor?.close()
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
        if (canPair()) lanLinkPrompt = LanLinkPrompt(readLanLink(value))
    }

    private fun canPair() = handle == 0L && !pairingInProgress && !tailscaleImporting

    private fun monitorTailscaleNetwork() {
        if (tailscaleNetworkMonitor == null) {
            getSystemService(ConnectivityManager::class.java)?.let { connectivity ->
                tailscaleNetworkMonitor = TailscaleNetworkMonitor(connectivity, tailscaleIncluded) { online, validated ->
                    phoneOnline = online
                    phoneInternet = validated
                }
            }
        }
    }

    private fun openTailscaleBrowser(uri: Uri) {
        try {
            startActivity(Intent(Intent.ACTION_VIEW, uri).addCategory(Intent.CATEGORY_BROWSABLE))
        } catch (_: ActivityNotFoundException) {
            notice = "Install a browser to complete Tailscale sign-in."
        }
    }

    private suspend fun pairHost(value: String) {
        notice = ""
        val host = try {
            val scanned = readPairingLink(value)
            if (scanned == null) {
                notice = "Use the pairing QR code shown by your ZDesk host."
                return
            }
            if (scanned.path == ConnectionPath.Tailscale && !tailscaleConfigured) {
                if (tailscaleIncluded) pendingTailnetPair = value
                else notice = "Install the ZDesk build with Tailscale support to pair using this QR code."
                return
            }
            if (scanned.path == ConnectionPath.Tailscale) monitorTailscaleNetwork()
            val started = android.os.SystemClock.elapsedRealtime()
            val error = withContext(Dispatchers.IO) { NativeCore.redeemPairing(identityPath, value) }
            if (BuildConfig.DEBUG) {
                Log.i("ZDesk", "Pairing confirmed=${error == null} path=${scanned.path} elapsedMs=${android.os.SystemClock.elapsedRealtime() - started}")
            }
            if (error != null) {
                notice = error
                return
            }
            scanned
        } finally {
            pairingInProgress = false
        }
        devices = deviceStore.remember(host.device)
        openDevice(host.device, null, host.path)
    }

    private fun openDevice(device: HostDevice, page: WorkspacePage?, path: ConnectionPath) {
        if (!canPair()) return
        attemptedDevice = device
        pendingDevice = device.takeUnless { devices.firstOrNull() == it }
        connect(device.address, device.certificate, page != null, path, page)
    }

    private fun connect(
        address: String, certificate: String, workspace: Boolean,
        path: ConnectionPath? = null, page: WorkspacePage? = null,
    ) {
        if (handle != 0L || tailscaleImporting) return
        attempt = ConnectionAttempt(address, certificate, workspace, path, page)
        showFailure = false
        try {
            notice = ""
            lastReport = ""
            diagnosticReport = null
            details = ConnectionDetails()
            codec = ""
            playback = VideoPlayback()
            workspaceMode = workspace
            monitorTailscaleNetwork()
            handle = if (workspace) {
                NativeCore.openSelected(identityPath, address.trim(), certificate.trim(), path?.id ?: 0, true)
            } else {
                NativeCore.openDesktop(identityPath, address.trim(), certificate.trim(), path?.id ?: 0, streamHeight)
            }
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

    private fun recordDeviceHealth(health: DeviceHealth) {
        attempt?.let { deviceHealth[it.address.trim() to it.certificate.trim()] = health }
    }

    private fun setStreamResolution(height: Int) {
        if (handle == 0L || workspaceMode || !NativeCore.setStreamResolution(handle, height)) return
        heldModifiers = emptySet()
        saveStreamResolution(height)
    }

    private fun saveStreamResolution(height: Int) {
        streamHeight = height
        getPreferences(MODE_PRIVATE).edit().putInt("stream_height", height).apply()
    }

    private fun handleVideoFailure(message: String) {
        val recovery = if (streamHeight > 1080) {
            saveStreamResolution(0)
            "Retry connection to use the host's default resolution."
        } else VIDEO_RECOVERY
        disconnect(message, recovery)
    }

    private fun send(kind: Int, a: Int = 0, b: Int = 0) {
        if (kind == RELEASE) heldModifiers = emptySet()
        val session = handle
        if (session != 0L && !workspaceMode && details.control) NativeCore.input(session, kind, a, b)
    }

    private fun releaseShortcutModifiers() {
        val keys = heldModifiers
        heldModifiers = emptySet()
        for (key in keys) send(KEY, key, 0)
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
        var resolutionDialog by remember(session) { mutableStateOf(false) }
        DisposableEffect(session) {
            val keepScreenOn = WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON
            val wasOn = window.attributes.flags and keepScreenOn != 0
            window.addFlags(keepScreenOn)
            onDispose { if (!wasOn) window.clearFlags(keepScreenOn) }
        }
        val description = details
        if (description.state != "connected") {
            SessionWaiting(deviceName, description.state == "reconnecting", description.reconnectAttempt,
                phoneOnline, phoneInternet) { disconnect() }
            return
        }
        val path = when (description.connectionType) {
            "direct" -> "Direct session"
            "relay" -> "TURN relay session"
            "tailscale" -> description.tailscalePathLabel?.let { "Tailscale · $it" } ?: "Tailscale session"
            else -> "LAN session"
        }
        var keyboard by remember { mutableStateOf(false) }
        var imeWasVisible by remember { mutableStateOf(false) }
        var shortcuts by remember { mutableStateOf(false) }
        var controls by remember { mutableStateOf(false) }
        var gestures by remember { mutableStateOf(false) }
        var volumeDialog by remember { mutableStateOf(false) }
        var pointerDialog by remember { mutableStateOf(false) }
        var surface by remember { mutableStateOf<RemoteSurface?>(null) }
        val landscape = LocalConfiguration.current.orientation == Configuration.ORIENTATION_LANDSCAPE
        val imeVisible = WindowInsets.ime.getBottom(LocalDensity.current) > 0

        BackHandler(enabled = keyboard) { keyboard = false }
        LaunchedEffect(imeVisible) {
            if (imeVisible) {
                imeWasVisible = true
            } else if (imeWasVisible) {
                imeWasVisible = false
                keyboard = false
            }
        }

        val toggleFullscreen = {
            controls = false
            desktopFullscreen = !desktopFullscreen
        }
        val togglePointer = {
            trackpadMode = !trackpadMode
            getPreferences(MODE_PRIVATE).edit().putBoolean("trackpad_mode", trackpadMode).apply()
            send(RELEASE)
        }
        val keyboardLabel = if (keyboard) "Hide keyboard" else "Show keyboard"
        val fullscreenLabel = if (desktopFullscreen) "Exit full screen" else "Full screen"
        val optionsMenu: @Composable (Boolean) -> Unit = { compact ->
            Box {
                if (compact) {
                    SessionIconButton(SessionGlyph.More, "Options") { controls = true }
                } else {
                    TextButton(onClick = { controls = true }) { Text("Options") }
                }
                DropdownMenu(expanded = controls, onDismissRequest = { controls = false }) {
                    DropdownMenuItem(text = { Text(fullscreenLabel) }, onClick = toggleFullscreen)
                    DropdownMenuItem(text = { Text("Stream resolution") }, onClick = {
                        controls = false
                        resolutionDialog = true
                    })
                    DropdownMenuItem(text = { Text("Connection Doctor") }, onClick = {
                        controls = false
                        send(RELEASE)
                        diagnosticReport = description.report(codec, rendered)
                    })
                    DropdownMenuItem(text = { Text("Reset zoom") }, onClick = {
                        surface?.resetViewport()
                        controls = false
                    })
                    DropdownMenuItem(text = { Text("Touch gestures") }, onClick = {
                        controls = false
                        gestures = true
                    })
                    if (description.control) {
                        DropdownMenuItem(text = { Text(if (trackpadMode) "Direct touch" else "Trackpad") },
                            onClick = { togglePointer(); controls = false })
                        DropdownMenuItem(text = { Text(keyboardLabel) },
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
                    if (desktopFullscreen) {
                        DropdownMenuItem(text = { Text("Disconnect") }, onClick = { disconnect() })
                    }
                }
            }
        }
        if (resolutionDialog) {
            StreamResolutionDialog(
                selected = streamHeight,
                width = description.width,
                height = description.height,
                close = { resolutionDialog = false },
                select = { height ->
                    resolutionDialog = false
                    setStreamResolution(height)
                },
            )
        }
        val dimensions = "${description.width} × ${description.height}"
        val videoStatus = buildList {
            if (description.slowNetwork) add("Slow connection")
            add(description.rttLabel)
            playback.fps?.let { add("$it fps") }
            playback.decodeMs?.let { add("Decode $it ms") }
        }.joinToString(" · ")
        val statusColor = if (description.slowNetwork) MaterialTheme.colorScheme.error
            else MaterialTheme.colorScheme.onSurfaceVariant
        Column(Modifier.fillMaxSize().safeDrawingPadding()) {
            if (!desktopFullscreen) {
                Row(
                    Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    TextButton(onClick = { disconnect() }) { Text("Disconnect") }
                    Column(Modifier.weight(1f)) {
                        Text(deviceName, style = MaterialTheme.typography.titleSmall, maxLines = 1,
                            overflow = TextOverflow.Ellipsis)
                        val connectionLabel = if (description.control) path else "$path · View only"
                        Text(
                            if (landscape) "$connectionLabel · $dimensions" else connectionLabel,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1, overflow = TextOverflow.Ellipsis,
                        )
                        if (landscape) {
                            Text(videoStatus, style = MaterialTheme.typography.labelSmall,
                                color = statusColor, maxLines = 1)
                        }
                    }
                    if (description.control) {
                        SessionIconButton(SessionGlyph.Keyboard, keyboardLabel) { keyboard = !keyboard }
                    }
                    if (!landscape) {
                        SessionIconButton(SessionGlyph.Fullscreen, fullscreenLabel, onClick = toggleFullscreen)
                    }
                    optionsMenu(false)
                }
            }
            Box(Modifier.weight(1f).fillMaxWidth().background(Color.Black), contentAlignment = Alignment.Center) {
                if (description.width > 0 && description.height > 0) {
                    AndroidView(
                        modifier = Modifier.aspectRatio(description.width.toFloat() / description.height, matchHeightConstraintsFirst = landscape),
                        factory = { context ->
                            RemoteSurface(context, decoder, session, description.width, description.height,
                                onRendered = { decoderName, sample ->
                                    runOnUiThread {
                                        if (handle == session && details.generation == description.generation) {
                                            codec = decoderName
                                            playback = sample
                                        }
                                    }
                                },
                                onError = { error ->
                                    runOnUiThread {
                                        if (handle == session && details.generation == description.generation) {
                                            handleVideoFailure(error)
                                        }
                                    }
                                },
                                releaseShortcutModifiers = {
                                    if (handle == session) releaseShortcutModifiers()
                                },
                            ).also { surface = it }
                        },
                        update = {
                            it.control = description.control
                            it.trackpad = trackpadMode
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
                if (description.control) {
                    AndroidView(
                        modifier = Modifier.align(Alignment.TopStart).size(1.dp),
                        factory = { context ->
                            RemoteImeView(
                                context,
                                sendKey = { code, down -> send(KEY, code, down) },
                                type = { RemoteKeyboard.sendText(it, 42 in heldModifiers) { code, down -> send(KEY, code, down) } },
                                unsupported = {
                                    Toast.makeText(context, "Some characters are unavailable for remote typing", Toast.LENGTH_SHORT).show()
                                },
                            )
                        },
                        onRelease = { it.showKeyboard(false) },
                        update = { it.showKeyboard(keyboard) },
                    )
                }
                if (desktopFullscreen) {
                    Surface(
                        modifier = Modifier.align(Alignment.TopEnd).padding(8.dp),
                        shape = MaterialTheme.shapes.large,
                        color = MaterialTheme.colorScheme.surfaceContainer.copy(alpha = 0.94f),
                    ) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text(videoStatus, Modifier.padding(start = 12.dp),
                                style = MaterialTheme.typography.labelSmall, color = statusColor)
                            if (description.control) {
                                SessionIconButton(SessionGlyph.Keyboard, keyboardLabel) { keyboard = !keyboard }
                            }
                            optionsMenu(true)
                        }
                    }
                }
            }
            if (description.control && shortcuts) ShortcutRow()
            if (!landscape && !desktopFullscreen && !keyboard && description.width > 0) {
                Text(
                    "$dimensions · $videoStatus" + if (rendered > 0) " · $rendered rendered" else "",
                    Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
                    style = MaterialTheme.typography.bodySmall, color = statusColor,
                    textAlign = TextAlign.Center,
                )
            }
        }
        if (gestures) {
            AlertDialog(
                onDismissRequest = { gestures = false },
                title = { Text("Touch gestures") },
                text = { Text("Swipe with two fingers to scroll. Pinch to zoom. In Trackpad mode, drag with one finger to move the pointer. Lift all fingers to restart a gesture after adding a third finger.") },
                confirmButton = { TextButton(onClick = { gestures = false }) { Text("Done") } },
            )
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
        val path = attempt?.path
        val problem = remember(notice, path) { sessionProblem(notice, path) }
        var showDetails by remember(notice) { mutableStateOf(false) }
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
                Surface(shape = MaterialTheme.shapes.large, color = MaterialTheme.colorScheme.errorContainer,
                    contentColor = MaterialTheme.colorScheme.onErrorContainer) {
                    Box(Modifier.size(54.dp), contentAlignment = Alignment.Center) {
                        DeviceIcon(DeviceGlyph.Display, Modifier.size(27.dp))
                    }
                }
                Text(problem.title, style = MaterialTheme.typography.headlineSmall, textAlign = TextAlign.Center)
                Text(deviceName, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center)
                Text(problem.nextStep, style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.Center)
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
                if (notice.isNotBlank()) {
                    TextButton(onClick = { showDetails = !showDetails }) {
                        Text(if (showDetails) "Hide technical details" else "Technical details")
                    }
                    if (showDetails) Column(Modifier.fillMaxWidth()) {
                        DiagnosticRow("Reason", notice)
                        path?.let { DiagnosticRow("Connection path", it.label) }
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

    companion object {
        private const val DEBUG_CONNECT = "com.zerobits.zdesk.DEBUG_CONNECT"
        private const val DEBUG_WORKSPACE = "com.zerobits.zdesk.DEBUG_WORKSPACE"
        private const val DEBUG_CERTIFICATE = "com.zerobits.zdesk.DEBUG_CERTIFICATE"
        private const val DEBUG_CLEAR_TSNET_FIXTURE = "com.zerobits.zdesk.DEBUG_CLEAR_TSNET_FIXTURE"
        private const val DEBUG_ORIENTATION = "com.zerobits.zdesk.DEBUG_ORIENTATION"
        private const val VIDEO_RECOVERY =
            "Reconnect, then open Options and choose a lower stream resolution."
    }
}
