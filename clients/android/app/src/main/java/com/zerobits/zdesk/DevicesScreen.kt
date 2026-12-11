package com.zerobits.zdesk

import android.content.ClipboardManager
import android.content.SharedPreferences
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.json.JSONArray
import org.json.JSONObject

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

@Composable
internal fun DevicesScreen(
    devices: List<HostDevice>,
    draft: HostDevice,
    retry: HostDevice?,
    notice: String,
    doctor: (() -> Unit)?,
    connect: (HostDevice, Boolean) -> Unit,
    share: () -> Unit,
    forget: (HostDevice) -> Unit,
) {
    var editing by rememberSaveable { mutableStateOf(false) }
    var name by rememberSaveable { mutableStateOf(draft.name) }
    var address by rememberSaveable { mutableStateOf(draft.address) }
    var certificate by rememberSaveable { mutableStateOf(draft.certificate) }
    var pasteError by rememberSaveable { mutableStateOf(false) }
    var forgetIndex by rememberSaveable { mutableStateOf(-1) }
    val clipboard = LocalContext.current.getSystemService(ClipboardManager::class.java)
    BackHandler(editing) { editing = false }

    Box(Modifier.fillMaxSize().safeDrawingPadding().imePadding(), contentAlignment = Alignment.TopCenter) {
        Column(
            Modifier.widthIn(max = 840.dp).fillMaxWidth().verticalScroll(rememberScrollState()).padding(20.dp),
            verticalArrangement = Arrangement.spacedBy(18.dp),
        ) {
            Text("ZDESK", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.primary)
            Text(if (editing) "Add a Linux host" else "Devices", style = MaterialTheme.typography.headlineLarge)
            if (notice.isNotBlank()) {
                Card(colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.errorContainer)) {
                    Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(notice, color = MaterialTheme.colorScheme.onErrorContainer)
                        if (retry != null && !editing) TextButton(onClick = {
                            name = retry.name
                            address = retry.address
                            certificate = retry.certificate
                            editing = true
                        }) { Text("Review connection") }
                        if (doctor != null) TextButton(onClick = doctor) { Text("Connection Doctor") }
                    }
                }
            }
            if (editing) {
                val endpointFields: @Composable () -> Unit = {
                    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        OutlinedTextField(
                            name, { name = it.take(60) }, label = { Text("Device name (optional)") },
                            singleLine = true, modifier = Modifier.fillMaxWidth(),
                        )
                        OutlinedTextField(
                            address, { address = it.take(100) }, label = { Text("Host or rendezvous address") },
                            placeholder = { Text("192.168.1.10:47950") },
                            singleLine = true, modifier = Modifier.fillMaxWidth(),
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
                        )
                    }
                }
                val trustFields: @Composable () -> Unit = {
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        OutlinedTextField(
                            certificate, { certificate = it.take(16384); pasteError = false },
                            label = { Text("Host certificate or connection profile") },
                            supportingText = {
                                Text(if (pasteError) "The clipboard needs certificate or profile text (up to 16,384 characters)."
                                     else "Use the public certificate or profile provided by the host owner.")
                            },
                            isError = pasteError, minLines = 2, maxLines = 4, modifier = Modifier.fillMaxWidth(),
                        )
                        TextButton(onClick = {
                            val item = clipboard.primaryClip?.takeIf { it.itemCount != 0 }?.getItemAt(0)
                            val text = item?.text?.toString()?.trim().orEmpty()
                            pasteError = text.isEmpty() || text.length > 16384
                            if (!pasteError) certificate = text
                        }) { Text("Paste certificate") }
                    }
                }
                BoxWithConstraints(Modifier.fillMaxWidth()) {
                    if (maxWidth >= 600.dp) {
                        Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                            Box(Modifier.weight(1f)) { endpointFields() }
                            Box(Modifier.weight(1f)) { trustFields() }
                        }
                    } else {
                        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                            endpointFields()
                            trustFields()
                        }
                    }
                }
                val device = HostDevice(name.trim(), address.trim(), certificate.trim())
                DeviceActions(device.address.isNotBlank() && device.certificate.isNotBlank()) {
                    connect(device, it)
                }
                TextButton(onClick = { editing = false }) { Text("Back to devices") }
            } else {
                if (devices.isEmpty()) {
                    Surface(
                        color = MaterialTheme.colorScheme.surfaceContainer,
                        shape = MaterialTheme.shapes.large,
                    ) {
                        Column(Modifier.fillMaxWidth().padding(20.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                            Text("Connect your first device", style = MaterialTheme.typography.titleLarge)
                            Text(
                                "Enter your Linux host’s address and certificate. The host owner must authorize this phone first.",
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            Button(onClick = { editing = true }) { Text("Add device") }
                        }
                    }
                } else {
                    devices.forEachIndexed { index, device ->
                        Card(colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainer)) {
                            Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                Text(device.name.ifBlank { "Linux host" }, style = MaterialTheme.typography.titleLarge)
                                Text(device.address, color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                                DeviceActions(true) { connect(device, it) }
                                TextButton(onClick = { forgetIndex = index }) { Text("Forget device") }
                            }
                        }
                    }
                    Button(onClick = { editing = true }) { Text("Add device") }
                }
                TextButton(onClick = share) { Text("Share my certificate") }
            }
        }
    }
    devices.getOrNull(forgetIndex)?.let { device ->
        AlertDialog(
            onDismissRequest = { forgetIndex = -1 },
            title = { Text("Forget this device?") },
            text = { Text("The address and certificate will be removed from this phone.") },
            confirmButton = { TextButton(onClick = { forgetIndex = -1; forget(device) }) { Text("Forget") } },
            dismissButton = { TextButton(onClick = { forgetIndex = -1 }) { Text("Cancel") } },
        )
    }
}

@Composable
private fun DeviceActions(enabled: Boolean, connect: (Boolean) -> Unit) {
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        if (maxWidth < 320.dp) {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Button(onClick = { connect(false) }, enabled = enabled, modifier = Modifier.fillMaxWidth()) { Text("Open desktop") }
                OutlinedButton(onClick = { connect(true) }, enabled = enabled, modifier = Modifier.fillMaxWidth()) { Text("Open workspace") }
            }
        } else {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(onClick = { connect(false) }, enabled = enabled, modifier = Modifier.weight(1f)) { Text("Open desktop") }
                OutlinedButton(onClick = { connect(true) }, enabled = enabled, modifier = Modifier.weight(1f)) { Text("Open workspace") }
            }
        }
    }
}
