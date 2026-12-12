package com.zerobits.zdesk

import android.content.SharedPreferences
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.json.JSONArray
import org.json.JSONObject

internal enum class ConnectionPath(val id: Int, val label: String, val available: Boolean = true) {
    Lan(1, "Native LAN"),
    TailscaleDirect(2, "Tailscale Direct P2P", false),
    Derp(3, "DERP Relay", false),
    Rendezvous(4, "Existing Internet profile"),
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

@Composable
internal fun DevicesScreen(
    devices: List<HostDevice>,
    draft: HostDevice,
    retry: HostDevice?,
    notice: String,
    doctor: (() -> Unit)?,
    connect: (HostDevice, WorkspacePage?, ConnectionPath) -> Unit,
    share: () -> Unit,
    forget: (HostDevice) -> Unit,
    appearance: AppAppearance,
    setAppearance: (AppAppearance) -> Unit,
    openLanLink: (String) -> Unit,
) {
    var page by rememberSaveable { mutableStateOf(DevicesPage.Devices) }
    var selectedIndex by rememberSaveable { mutableStateOf(-1) }
    var forgetIndex by rememberSaveable { mutableStateOf(-1) }
    var name by rememberSaveable { mutableStateOf(draft.name) }
    var address by rememberSaveable { mutableStateOf(draft.address) }
    var certificate by rememberSaveable { mutableStateOf(draft.certificate) }
    var manualPair by rememberSaveable { mutableStateOf(false) }
    var query by rememberSaveable { mutableStateOf("") }
    var showAppearance by rememberSaveable { mutableStateOf(false) }
    val primaryPages = listOf(DevicesPage.Devices, DevicesPage.Activity, DevicesPage.Settings)
    val selected = devices.getOrNull(selectedIndex)

    fun pair(device: HostDevice) {
        name = device.name
        address = device.address
        certificate = device.certificate
        manualPair = device.address.isNotBlank() || device.certificate.isNotBlank()
        page = DevicesPage.Pair
    }

    fun show(device: HostDevice) {
        selectedIndex = devices.indexOf(device)
        page = DevicesPage.Detail
    }

    fun back() {
        page = DevicesPage.Devices
    }

    BackHandler(page != DevicesPage.Devices, onBack = ::back)

    BoxWithConstraints(Modifier.fillMaxSize().safeDrawingPadding().imePadding()) {
        val narrow = maxWidth < 320.dp
        val margin = if (narrow) 12.dp else 22.dp
        Column(Modifier.fillMaxSize(), horizontalAlignment = Alignment.CenterHorizontally) {
            Row(
                Modifier.widthIn(max = 760.dp).fillMaxWidth().heightIn(min = 64.dp)
                    .padding(horizontal = if (narrow) 6.dp else 14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (page !in primaryPages) {
                    DeviceIconButton(DeviceGlyph.Arrow, "Back", ::back)
                    Text(page.label, style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f),
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                } else if (page == DevicesPage.Devices) {
                    Surface(
                        modifier = Modifier.padding(start = 6.dp, end = 8.dp).size(if (narrow) 28.dp else 38.dp),
                        shape = MaterialTheme.shapes.medium,
                        color = MaterialTheme.colorScheme.primaryContainer,
                    ) {
                        Box(contentAlignment = Alignment.Center) {
                            DeviceIcon(DeviceGlyph.Display, color = MaterialTheme.colorScheme.onPrimaryContainer)
                        }
                    }
                    Text("ZDesk", style = if (narrow) MaterialTheme.typography.titleLarge else MaterialTheme.typography.headlineSmall,
                        modifier = Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
                } else {
                    Text(page.label, style = MaterialTheme.typography.headlineSmall,
                        modifier = Modifier.weight(1f).padding(start = 8.dp))
                }
                if (page in primaryPages) {
                    DeviceIconButton(DeviceGlyph.Search, "Search") {
                        query = ""
                        page = DevicesPage.Search
                    }
                    if (page == DevicesPage.Devices) DeviceIconButton(DeviceGlyph.Add, "Add device") {
                        pair(HostDevice("", "", ""))
                    }
                }
            }

            androidx.compose.runtime.key(page) {
                Column(
                    Modifier.weight(1f).widthIn(max = 760.dp).fillMaxWidth()
                        .verticalScroll(rememberScrollState()).padding(start = margin, end = margin, bottom = 20.dp),
                    verticalArrangement = Arrangement.spacedBy(14.dp),
                ) {
                    if (notice.isNotBlank()) SettingsGroup {
                        Column(Modifier.fillMaxWidth().padding(12.dp)) {
                            Text(notice, color = MaterialTheme.colorScheme.error)
                            if (retry != null) TextButton(onClick = { pair(retry) }) { Text("Review connection") }
                        }
                    }
                    when (page) {
                        DevicesPage.Devices -> {
                            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Text("Devices", style = MaterialTheme.typography.headlineLarge)
                                Text("Your Linux machines, anywhere.", color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                            if (devices.isEmpty()) {
                                Card(colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainer)) {
                                    Column(Modifier.fillMaxWidth().padding(if (narrow) 14.dp else 20.dp),
                                        verticalArrangement = Arrangement.spacedBy(10.dp)) {
                                        DeviceIcon(DeviceGlyph.Display, color = MaterialTheme.colorScheme.primary)
                                        Text("Connect your first device", style = MaterialTheme.typography.titleLarge)
                                        Text("Ask the host owner to authorize this phone, then add the host’s address and certificate.",
                                            color = MaterialTheme.colorScheme.onSurfaceVariant)
                                        Button(onClick = {
                                            pair(draft.takeIf { it.address.isNotBlank() } ?: HostDevice("", "", ""))
                                        }) { Text("Add device") }
                                        TextButton(onClick = share) { Text("Share my certificate") }
                                    }
                                }
                            } else DeviceList(devices, highlightFirst = true, open = ::show)
                        }
                        DevicesPage.Activity -> {
                            Text("Recent connections", style = MaterialTheme.typography.titleLarge)
                            if (devices.isEmpty()) Text("Devices appear here after their first successful connection.")
                            else DeviceList(devices, highlightFirst = false, open = ::show)
                        }
                        DevicesPage.Settings -> {
                            Text("Connection", style = MaterialTheme.typography.titleSmall)
                            SettingsGroup {
                                DeviceRow("Connection Doctor", "Review the last session", DeviceGlyph.Pulse, enabled = doctor != null) {
                                    doctor?.invoke()
                                }
                            }
                            Text("Security", style = MaterialTheme.typography.titleSmall)
                            SettingsGroup {
                                DeviceRow("Trusted devices", null, DeviceGlyph.Shield) { page = DevicesPage.Devices }
                                DeviceDivider()
                                DeviceRow("Share my certificate", "Authorize this phone on a host", DeviceGlyph.Display, action = share)
                            }
                            Text("Appearance", style = MaterialTheme.typography.titleSmall)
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
                            Text("Quick actions", style = MaterialTheme.typography.titleSmall)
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
                                    page = DevicesPage.Settings
                                }
                            }
                            Text("Devices", style = MaterialTheme.typography.titleSmall)
                            if (result.isEmpty()) Text("No devices found.", color = MaterialTheme.colorScheme.onSurfaceVariant)
                            else DeviceList(result, highlightFirst = false, open = ::show)
                        }
                        DevicesPage.Detail -> selected?.let { device ->
                            Column(
                                Modifier.fillMaxWidth().padding(vertical = if (narrow) 6.dp else 12.dp),
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                DeviceIcon(DeviceGlyph.Display, Modifier.size(if (narrow) 54.dp else 88.dp),
                                    MaterialTheme.colorScheme.onSurfaceVariant)
                                Text(
                                    device.title, textAlign = TextAlign.Center,
                                    style = if (narrow) MaterialTheme.typography.headlineSmall else MaterialTheme.typography.headlineLarge,
                                )
                                Text(device.address, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center)
                            }
                            ConnectionActions(device, form = false, connect = { workspace, path -> connect(device, workspace, path) })
                            DeviceDivider()
                            DeviceRow("Device settings", "Review address and certificate", DeviceGlyph.Settings) { pair(device) }
                            TextButton(onClick = { forgetIndex = selectedIndex }) { Text("Forget device") }
                        }
                        DevicesPage.Pair -> {
                            if (manualPair) {
                                PairFields(name, { name = it }, address, { address = it }, certificate, { certificate = it })
                                val device = HostDevice(name.trim(), address.trim(), certificate.trim())
                                ConnectionActions(device, form = true, connect = { workspace, path -> connect(device, workspace, path) })
                                TextButton(onClick = { manualPair = false }) { Text("Use a connection link") }
                            } else {
                                LinkPairing(openLanLink, { manualPair = true }, share)
                            }
                        }
                    }
                }
            }

            if (page in primaryPages) NavigationBar(
                modifier = Modifier.fillMaxWidth(),
                windowInsets = androidx.compose.foundation.layout.WindowInsets(0, 0, 0, 0),
                containerColor = MaterialTheme.colorScheme.surfaceContainer,
            ) {
                for (item in primaryPages) NavigationBarItem(
                    selected = page == item,
                    onClick = { page = item },
                    icon = { DeviceIcon(item.glyph) },
                    label = { Text(item.label) },
                    colors = NavigationBarItemDefaults.colors(
                        selectedIconColor = MaterialTheme.colorScheme.primary,
                        selectedTextColor = MaterialTheme.colorScheme.primary,
                        indicatorColor = Color.Transparent,
                    ),
                )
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
                    page = DevicesPage.Devices
                    forget(device)
                }) { Text("Forget") }
            },
            dismissButton = { TextButton(onClick = { forgetIndex = -1 }) { Text("Cancel") } },
        )
    }
}
