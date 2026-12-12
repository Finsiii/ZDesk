package com.zerobits.zdesk

import android.content.SharedPreferences
import androidx.activity.compose.BackHandler
import androidx.compose.animation.Crossfade
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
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
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.json.JSONArray
import org.json.JSONObject

internal enum class ConnectionPath(val id: Int, val label: String) {
    Lan(1, "Native LAN"),
    Rendezvous(4, "Existing Internet profile"),
    Tailscale(5, "Tailscale"),
}

internal data class HostDevice(val name: String, val address: String, val certificate: String)

internal class DeviceStore(private val preferences: SharedPreferences) {
    fun load(): List<HostDevice> {
        val list = runCatching { JSONArray(preferences.getString("hosts", "[]")) }.getOrNull()
            ?: return emptyList()
        return (0 until minOf(list.length(), LIMIT)).mapNotNull { index ->
            val item = list.optJSONObject(index) ?: return@mapNotNull null
            val address = item.optString("address")
            val certificate = item.optString("certificate")
            if (address.isBlank() || certificate.isBlank()) null
            else HostDevice(item.optString("name"), address, certificate)
        }
    }

    fun previousForm() = HostDevice(
        "",
        preferences.getString("address", "").orEmpty(),
        preferences.getString("certificate", "").orEmpty(),
    )

    fun remember(device: HostDevice): List<HostDevice> {
        val previous = previousForm()
        val devices = load().filterNot { it.address == device.address && it.certificate == device.certificate }
        val migrated = previous.address == device.address && previous.certificate == device.certificate
        return persist((listOf(device) + devices).take(LIMIT), migrated)
    }

    fun forget(device: HostDevice): List<HostDevice> = persist(load() - device)

    private fun persist(devices: List<HostDevice>, migrated: Boolean = false): List<HostDevice> {
        val list = JSONArray()
        for (device in devices) list.put(JSONObject()
            .put("name", device.name)
            .put("address", device.address)
            .put("certificate", device.certificate))
        preferences.edit().putString("hosts", list.toString()).apply {
            if (migrated) remove("address").remove("certificate")
        }.apply()
        return devices
    }

    private companion object {
        const val LIMIT = 8
    }
}

internal enum class AppAppearance { System, Dark, Light }

private enum class DevicesPage(val label: String, val glyph: DeviceGlyph) {
    Devices("Devices", DeviceGlyph.Display),
    Activity("Activity", DeviceGlyph.Clock),
    Settings("Settings", DeviceGlyph.Settings),
    Search("Search", DeviceGlyph.Search),
    Detail("Device details", DeviceGlyph.Display),
    Pair("Add a Linux host", DeviceGlyph.Add),
}

private val primaryPages = listOf(DevicesPage.Devices, DevicesPage.Activity, DevicesPage.Settings)
private val navigationItems = primaryPages.map { it.label to it.glyph }

@Composable
internal fun DevicesScreen(
    devices: List<HostDevice>,
    health: (HostDevice) -> DeviceHealth,
    draft: HostDevice,
    retry: HostDevice?,
    notice: String,
    doctor: (() -> Unit)?,
    connect: (HostDevice, WorkspacePage?, ConnectionPath) -> Unit,
    share: () -> Unit,
    forget: (HostDevice) -> Unit,
    appearance: AppAppearance,
    setAppearance: (AppAppearance) -> Unit,
    scanQr: () -> Unit,
    scanQrImage: () -> Unit,
    pairingInProgress: Boolean,
    openLanLink: (String) -> Unit,
    tailscale: TailscaleAvailability,
    importTailscale: () -> Unit,
    signInTailscale: () -> Unit,
) {
    var route by rememberSaveable { mutableStateOf(DevicesPage.Devices.name) }
    val page = DevicesPage.valueOf(route.substringAfterLast('/'))
    var selectedIndex by rememberSaveable { mutableStateOf(-1) }
    var forgetIndex by rememberSaveable { mutableStateOf(-1) }
    var name by rememberSaveable { mutableStateOf(draft.name) }
    var address by rememberSaveable { mutableStateOf(draft.address) }
    var certificate by rememberSaveable { mutableStateOf(draft.certificate) }
    var manualPair by rememberSaveable { mutableStateOf(false) }
    var query by rememberSaveable { mutableStateOf("") }
    var showAppearance by rememberSaveable { mutableStateOf(false) }
    val selected = devices.getOrNull(selectedIndex)

    fun open(page: DevicesPage) {
        route += "/${page.name}"
    }

    fun selectTab(page: DevicesPage) {
        route = if (page == DevicesPage.Devices) page.name else "${DevicesPage.Devices.name}/${page.name}"
    }

    fun pair(device: HostDevice) {
        name = device.name
        address = device.address
        certificate = device.certificate
        manualPair = device.address.isNotBlank() || device.certificate.isNotBlank()
        open(DevicesPage.Pair)
    }

    fun show(device: HostDevice) {
        selectedIndex = devices.indexOf(device)
        open(DevicesPage.Detail)
    }

    fun back() {
        if (page == DevicesPage.Pair && manualPair && route.substringBeforeLast('/').substringAfterLast('/') != DevicesPage.Detail.name) {
            manualPair = false
        } else {
            route = route.substringBeforeLast('/', DevicesPage.Devices.name)
        }
    }

    fun search() {
        query = ""
        open(DevicesPage.Search)
    }

    BackHandler(page != DevicesPage.Devices, onBack = ::back)

    BoxWithConstraints(Modifier.fillMaxSize().safeDrawingPadding().imePadding()) {
        val narrow = maxWidth < 320.dp
        val margin = if (narrow) 12.dp else 22.dp
        val useRail = maxWidth >= 640.dp && LocalDensity.current.fontScale <= 1.4f
        val compactHeight = maxHeight < 540.dp
        val navigation: @Composable () -> Unit = {
            DeviceNavigation(
                items = navigationItems,
                selected = page.label,
                rail = useRail,
                onSelect = { index -> selectTab(primaryPages[index]) },
            )
        }
        Row(Modifier.fillMaxSize()) {
            if (useRail && page in primaryPages) navigation()
            Column(Modifier.weight(1f).fillMaxHeight(), horizontalAlignment = Alignment.CenterHorizontally) {
                Row(
                    Modifier.widthIn(max = 760.dp).fillMaxWidth().heightIn(min = if (compactHeight) 50.dp else 64.dp)
                        .padding(horizontal = if (narrow) 6.dp else 14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (page !in primaryPages) {
                        DeviceIconButton(DeviceGlyph.Arrow, "Back", ::back)
                        Text(page.label, style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f),
                            maxLines = 1, overflow = TextOverflow.Ellipsis)
                    } else if (page == DevicesPage.Devices) {
                        Surface(
                            modifier = Modifier.padding(start = 6.dp, end = 10.dp).size(if (narrow) 28.dp else 34.dp),
                            shape = MaterialTheme.shapes.medium,
                            color = MaterialTheme.colorScheme.primaryContainer,
                        ) {
                            Box(contentAlignment = Alignment.Center) {
                                DeviceIcon(DeviceGlyph.Display, Modifier.size(20.dp), MaterialTheme.colorScheme.onPrimaryContainer)
                            }
                        }
                        Text("ZDesk", style = if (narrow) MaterialTheme.typography.titleLarge else MaterialTheme.typography.headlineSmall,
                            modifier = Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
                    } else {
                        Text(page.label, style = MaterialTheme.typography.headlineSmall,
                            modifier = Modifier.weight(1f).padding(start = 8.dp))
                    }
                    if (page == DevicesPage.Devices) {
                        DeviceIconButton(DeviceGlyph.Add, "Add device") { pair(HostDevice("", "", "")) }
                    } else if (page in primaryPages) {
                        DeviceIconButton(DeviceGlyph.Search, "Search", ::search)
                    }
                }

                Crossfade(
                    targetState = page,
                    modifier = Modifier.weight(1f).widthIn(max = 760.dp).fillMaxWidth(),
                    animationSpec = tween(160),
                    label = "Device page",
                ) { screen ->
                    Column(
                        Modifier.fillMaxSize()
                            .verticalScroll(rememberScrollState()).padding(start = margin, end = margin, bottom = 20.dp),
                        verticalArrangement = Arrangement.spacedBy(14.dp),
                    ) {
                        if (notice.isNotBlank()) Surface(
                            color = if (retry != null) MaterialTheme.colorScheme.errorContainer
                                else MaterialTheme.colorScheme.surfaceContainerHigh,
                            contentColor = if (retry != null) MaterialTheme.colorScheme.onErrorContainer
                                else MaterialTheme.colorScheme.onSurface,
                            shape = MaterialTheme.shapes.medium,
                        ) {
                            Column(Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Text(notice, style = MaterialTheme.typography.bodyMedium)
                                if (retry != null) TextButton(onClick = { pair(retry) }) { Text("Review connection") }
                            }
                        }
                        when (screen) {
                            DevicesPage.Devices -> {
                                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                    Text("Devices", Modifier.semantics { heading() }, style = MaterialTheme.typography.headlineLarge)
                                    if (devices.isNotEmpty()) {
                                        val count = if (devices.size == 1) "1 saved host" else "${devices.size} saved hosts"
                                        Text(count, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                    }
                                }
                                DeviceSearchShortcut(::search)
                                if (devices.isEmpty()) {
                                    Surface(
                                        color = MaterialTheme.colorScheme.surfaceContainerLow,
                                        shape = MaterialTheme.shapes.large,
                                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                                    ) {
                                        Column(Modifier.fillMaxWidth().padding(if (narrow) 14.dp else 20.dp),
                                            verticalArrangement = Arrangement.spacedBy(10.dp)) {
                                            DeviceIcon(DeviceGlyph.Display, color = MaterialTheme.colorScheme.primary)
                                            Text("Connect your first device", style = MaterialTheme.typography.titleLarge)
                                            Text("Scan the pairing QR code shown by your Linux host.",
                                                color = MaterialTheme.colorScheme.onSurfaceVariant)
                                            Button(
                                                onClick = scanQr,
                                                enabled = !pairingInProgress && !tailscale.importing,
                                                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                                                shape = MaterialTheme.shapes.medium,
                                            ) {
                                                Text(if (pairingInProgress) "Pairing…" else "Scan QR")
                                            }
                                            TextButton(onClick = { pair(draft) }) { Text("Other ways to connect") }
                                        }
                                    }
                                } else DeviceList(devices, highlightFirst = true, health = health, open = ::show)
                            }
                            DevicesPage.Activity -> {
                                Text("Recent connections", style = MaterialTheme.typography.titleLarge)
                                if (devices.isEmpty()) Text("Devices appear here after their first successful connection.")
                                else DeviceList(devices, highlightFirst = false, health = health, open = ::show)
                            }
                            DevicesPage.Settings -> {
                                DeviceSectionLabel("Connection")
                                SettingsGroup {
                                    DeviceRow("Connection Doctor", "Review the last session", DeviceGlyph.Pulse, enabled = doctor != null) {
                                        doctor?.invoke()
                                    }
                                    DeviceDivider()
                                    val tailscaleStatus = when {
                                        !tailscale.included -> "Embedded provider unavailable in this build"
                                        tailscale.importing -> "Importing configuration…"
                                        tailscale.configured -> "Configuration installed"
                                        else -> "Advanced · enrollment from a file"
                                    }
                                    if (tailscale.included) {
                                        DeviceRow(
                                            "Sign in to Tailscale",
                                            if (tailscale.configured) "Check or renew access" else "Connect this phone to your tailnet",
                                            DeviceGlyph.Shield,
                                            enabled = !tailscale.importing, action = signInTailscale,
                                        )
                                        DeviceDivider()
                                    }
                                    DeviceRow(
                                        "Import Tailscale configuration", tailscaleStatus, DeviceGlyph.Shield,
                                        enabled = tailscale.included && !tailscale.importing,
                                        action = importTailscale,
                                    )
                                }
                                DeviceSectionLabel("Security")
                                SettingsGroup {
                                    DeviceRow("Trusted devices", null, DeviceGlyph.Shield) { selectTab(DevicesPage.Devices) }
                                    DeviceDivider()
                                    DeviceRow("Share my certificate", "Authorize this phone on a host", DeviceGlyph.Display, action = share)
                                }
                                DeviceSectionLabel("Appearance")
                                SettingsGroup {
                                    DeviceRow("Theme", appearance.name, DeviceGlyph.Palette) { showAppearance = true }
                                }
                            }
                            DevicesPage.Search -> {
                                OutlinedTextField(
                                    value = query, onValueChange = { query = it.take(80) },
                                    placeholder = { Text("Search or run a command…") }, singleLine = true,
                                    leadingIcon = { DeviceIcon(DeviceGlyph.Search) },
                                    modifier = Modifier.fillMaxWidth(), shape = MaterialTheme.shapes.large,
                                )
                                val matches: (String) -> Boolean = { it.contains(query.trim(), ignoreCase = true) }
                                val result = devices.filter { matches(it.title) || matches(it.address) }
                                DeviceSectionLabel("Quick actions")
                                Column {
                                    devices.firstOrNull()?.takeIf { matches("Connect to last device") }?.let { device ->
                                        DeviceRow("Connect to last device", device.title, DeviceGlyph.Play) { show(device) }
                                    }
                                    if (matches("Pair new device")) DeviceRow("Pair new device", null, DeviceGlyph.Add) {
                                        pair(HostDevice("", "", ""))
                                    }
                                    if (doctor != null && matches("Connection diagnostics"))
                                        DeviceRow("Connection Doctor", null, DeviceGlyph.Pulse, action = doctor)
                                    if (matches("Open settings")) DeviceRow("Open settings", null, DeviceGlyph.Settings) {
                                        selectTab(DevicesPage.Settings)
                                    }
                                }
                                DeviceSectionLabel("Devices")
                                if (result.isEmpty()) Text("No devices found.", color = MaterialTheme.colorScheme.onSurfaceVariant)
                                else DeviceList(result, highlightFirst = false, health = health, open = ::show)
                            }
                            DevicesPage.Detail -> selected?.let { device ->
                                Column(
                                    Modifier.fillMaxWidth().padding(vertical = if (narrow) 6.dp else 12.dp),
                                    horizontalAlignment = Alignment.CenterHorizontally,
                                    verticalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    Surface(
                                        modifier = Modifier.size(if (compactHeight) 44.dp else 58.dp),
                                        shape = MaterialTheme.shapes.large,
                                        color = MaterialTheme.colorScheme.surfaceContainerHigh,
                                    ) {
                                        Box(contentAlignment = Alignment.Center) {
                                            DeviceIcon(DeviceGlyph.Display, Modifier.size(if (compactHeight) 24.dp else 32.dp),
                                                MaterialTheme.colorScheme.primary)
                                        }
                                    }
                                    Text(
                                        device.title, textAlign = TextAlign.Center,
                                        style = if (narrow) MaterialTheme.typography.headlineSmall else MaterialTheme.typography.headlineLarge,
                                    )
                                    Text(device.address, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center)
                                    DeviceHealthLabel(health(device))
                                }
                                ConnectionActions(device, form = false, tailscale = tailscale,
                                    importTailscale = importTailscale, signInTailscale = signInTailscale) {
                                    workspace, path -> connect(device, workspace, path)
                                }
                                DeviceDivider()
                                DeviceRow("Device settings", "Review address and certificate", DeviceGlyph.Settings) { pair(device) }
                                TextButton(onClick = { forgetIndex = selectedIndex }) { Text("Forget device") }
                            }
                            DevicesPage.Pair -> {
                                if (manualPair) {
                                    PairFields(name, { name = it }, address, { address = it }, certificate, { certificate = it })
                                    val device = HostDevice(name.trim(), address.trim(), certificate.trim())
                                    ConnectionActions(device, form = true, tailscale = tailscale,
                                        importTailscale = importTailscale, signInTailscale = signInTailscale) {
                                        workspace, path -> connect(device, workspace, path)
                                    }
                                    TextButton(onClick = { manualPair = false }) { Text("Use a QR code") }
                                } else {
                                    PairingOptions(scanQr, scanQrImage, pairingInProgress, tailscale.importing,
                                        openLanLink, { manualPair = true }, share)
                                }
                            }
                        }
                    }
                }

                if (!useRail && page in primaryPages) navigation()
            }
        }
    }

    if (showAppearance) AlertDialog(
        onDismissRequest = { showAppearance = false },
        title = { Text("Theme") },
        text = {
            Column {
                for (mode in AppAppearance.entries) DeviceRow(
                    mode.name, if (appearance == mode) "Current theme" else null, DeviceGlyph.Palette,
                ) { setAppearance(mode); showAppearance = false }
            }
        },
        confirmButton = { TextButton(onClick = { showAppearance = false }) { Text("Done") } },
    )

    devices.getOrNull(forgetIndex)?.let { device ->
        AlertDialog(
            onDismissRequest = { forgetIndex = -1 },
            title = { Text("Forget this device?") },
            text = { Text("The address and certificate will be removed from this phone.") },
            confirmButton = {
                TextButton(onClick = {
                    forgetIndex = -1
                    selectedIndex = -1
                    selectTab(DevicesPage.Devices)
                    forget(device)
                }) { Text("Forget") }
            },
            dismissButton = { TextButton(onClick = { forgetIndex = -1 }) { Text("Cancel") } },
        )
    }
}

@Composable
private fun DeviceSearchShortcut(open: () -> Unit) {
    Surface(
        modifier = Modifier.fillMaxWidth(),
        onClick = open,
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        shape = MaterialTheme.shapes.medium,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
    ) {
        Row(
            Modifier.heightIn(min = 48.dp).padding(horizontal = 14.dp, vertical = 8.dp)
                .semantics {
                    role = Role.Button
                    contentDescription = "Search"
                },
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            DeviceIcon(DeviceGlyph.Search, Modifier.size(19.dp), MaterialTheme.colorScheme.onSurfaceVariant)
            Text("Search devices or commands", color = MaterialTheme.colorScheme.onSurfaceVariant,
                style = MaterialTheme.typography.bodyMedium)
        }
    }
}

@Composable
private fun DeviceSectionLabel(label: String) {
    Text(label, Modifier.semantics { heading() }, color = MaterialTheme.colorScheme.onSurfaceVariant,
        style = MaterialTheme.typography.titleSmall)
}
