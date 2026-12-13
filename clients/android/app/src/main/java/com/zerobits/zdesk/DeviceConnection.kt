package com.zerobits.zdesk

import android.content.ClipboardManager
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.material3.Button
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import org.json.JSONObject

internal fun readLanLink(value: String): HostDevice? {
    if (value.length > 12 * 1024) return null
    val parsed = NativeCore.readLanLink(value) ?: return null
    val json = JSONObject(parsed)
    return HostDevice("", json.getString("address"), json.getString("certificate"))
}

@Composable
internal fun PairingButton(
    tailscale: TailscaleAvailability,
    pairing: Boolean,
    scanQr: () -> Unit,
    signInTailscale: () -> Unit,
) {
    Button(
        onClick = if (tailscale.requiresSignIn) signInTailscale else scanQr,
        enabled = !pairing && !tailscale.importing,
        shape = MaterialTheme.shapes.medium,
        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
    ) {
        Text(when {
            pairing -> "Pairing…"
            tailscale.requiresSignIn -> "Sign in to Tailscale"
            else -> "Scan QR"
        })
    }
}

@Composable
internal fun PairingOptions(
    scanQr: () -> Unit,
    scanQrImage: () -> Unit,
    pairing: Boolean,
    tailscale: TailscaleAvailability,
    signInTailscale: () -> Unit,
    importTailscale: () -> Unit,
    openLink: (String) -> Unit,
    manual: () -> Unit,
    share: () -> Unit,
) {
    val clipboard = LocalContext.current.getSystemService(ClipboardManager::class.java)
    val enabled = !pairing && !tailscale.importing
    Text(if (tailscale.requiresSignIn) "Sign in to your laptop’s tailnet before scanning its QR code."
        else "Scan the pairing QR code shown by your Linux host.")
    PairingButton(tailscale, pairing, scanQr, signInTailscale)
    if (tailscale.requiresSignIn) {
        TextButton(onClick = importTailscale, enabled = enabled) { Text("Import Tailscale configuration") }
    } else {
        OutlinedButton(onClick = scanQrImage, enabled = enabled, modifier = Modifier.fillMaxWidth()) {
            Text("Scan QR image")
        }
    }
    TextButton(
        enabled = enabled,
        onClick = {
            val clip = clipboard.primaryClip
            val value = clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString().orEmpty()
            openLink(value)
        },
    ) { Text("Paste connection link") }
    TextButton(onClick = share, enabled = enabled) { Text("Share my certificate") }
    TextButton(onClick = manual, enabled = enabled) { Text("Enter address and certificate manually") }
}

@Composable
internal fun LanLinkConfirmation(device: HostDevice?, dismiss: () -> Unit, connect: () -> Unit) {
    AlertDialog(
        onDismissRequest = dismiss,
        title = { Text(if (device == null) "Invalid connection link" else "Connect over LAN") },
        text = {
            Text(if (device == null) "Copy the full ZDesk connection link from the Linux host."
                else "Connect to ${device.address}? Use a link you received from the host owner.")
        },
        confirmButton = {
            if (device == null) TextButton(onClick = dismiss) { Text("OK") }
            else Button(onClick = connect) { Text("Connect") }
        },
        dismissButton = if (device != null) ({ TextButton(onClick = dismiss) { Text("Cancel") } }) else null,
    )
}

@Composable
internal fun PairFields(
    name: String, setName: (String) -> Unit,
    address: String, setAddress: (String) -> Unit,
    certificate: String, setCertificate: (String) -> Unit,
) {
    var pasteError by rememberSaveable { mutableStateOf(false) }
    val clipboard = LocalContext.current.getSystemService(ClipboardManager::class.java)
    val focus = LocalFocusManager.current
    val endpointFields: @Composable () -> Unit = {
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            OutlinedTextField(
                name, { setName(it.take(60)) }, label = { Text("Device name (optional)") },
                singleLine = true, modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                address, { setAddress(it.take(100)) }, label = { Text("Host or rendezvous address") },
                placeholder = { Text("192.168.1.10:47950") }, singleLine = true, modifier = Modifier.fillMaxWidth(),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
            )
        }
    }
    val trustFields: @Composable () -> Unit = {
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            OutlinedTextField(
                certificate, { setCertificate(it.take(16384)); pasteError = false },
                label = { Text("Host certificate or connection profile") },
                supportingText = {
                    Text(if (pasteError) "The clipboard needs certificate or profile text (up to 16,384 characters)."
                         else "Use the public certificate or profile provided by the host owner.")
                },
                isError = pasteError, minLines = 2, maxLines = 4, modifier = Modifier.fillMaxWidth(),
                keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, imeAction = ImeAction.Done),
                keyboardActions = KeyboardActions(onDone = { focus.clearFocus() }),
            )
            TextButton(onClick = {
                val item = clipboard.primaryClip?.takeIf { it.itemCount != 0 }?.getItemAt(0)
                val text = item?.text?.toString()?.trim().orEmpty()
                pasteError = text.isEmpty() || text.length > 16384
                if (!pasteError) {
                    setCertificate(text)
                    focus.clearFocus()
                }
            }) { Text("Paste certificate or profile") }
        }
    }
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        if (maxWidth >= 600.dp) Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
            Box(Modifier.weight(1f)) { endpointFields() }
            Box(Modifier.weight(1f)) { trustFields() }
        } else Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            endpointFields()
            trustFields()
        }
    }
}

@Composable
internal fun ConnectionActions(
    device: HostDevice,
    form: Boolean,
    tailscale: TailscaleAvailability,
    signInTailscale: () -> Unit,
    importTailscale: () -> Unit,
    connect: (WorkspacePage?, ConnectionPath) -> Unit,
) {
    val imported = device.certificate.trimStart().startsWith('{')
    val tailnetEndpoint = isTailnetEndpoint(device.address)
    var selectedPath by rememberSaveable(imported) { mutableStateOf<ConnectionPath?>(null) }
    val selection = selectedPath ?: when {
        imported -> ConnectionPath.Rendezvous
        tailnetEndpoint -> ConnectionPath.Tailscale
        form && device.address.isBlank() && tailscale.included -> ConnectionPath.Tailscale
        else -> ConnectionPath.Lan
    }
    var menuOpen by remember { mutableStateOf(false) }
    val focus = LocalFocusManager.current
    val problem = when {
        selection == ConnectionPath.Tailscale && !tailscale.included -> "Install the ZDesk build with Tailscale support."
        selection == ConnectionPath.Tailscale && tailscale.importing -> "Setting up Tailscale…"
        selection == ConnectionPath.Tailscale && !tailscale.configured -> "Sign in to the same tailnet as your host."
        selection == ConnectionPath.Tailscale && (!tailnetEndpoint || imported) ->
            "Enter a Tailscale IPv4 address and port with the host’s public certificate."
        selection == ConnectionPath.Lan && tailnetEndpoint -> "Select Tailscale for this address."
        selection == ConnectionPath.Lan && imported -> "Native LAN uses the host’s public certificate."
        selection == ConnectionPath.Rendezvous && !imported -> "Paste the connection profile from your self-hosted server."
        else -> null
    }
    val enabled = !tailscale.importing && problem == null && device.address.isNotBlank() && device.certificate.isNotBlank()
    Box {
        OutlinedButton(
            onClick = { focus.clearFocus(); menuOpen = true },
            modifier = Modifier.fillMaxWidth(), shape = MaterialTheme.shapes.large,
        ) {
            Text("Connection path", Modifier.weight(1f))
            Text(selection.label, color = MaterialTheme.colorScheme.primary, textAlign = TextAlign.End)
        }
        DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
            for (path in ConnectionPath.entries) {
                if (path == ConnectionPath.Rendezvous && !imported && !form) continue
                if (path == ConnectionPath.Tailscale && !tailscale.included) continue
                DropdownMenuItem(
                    text = { Text(path.label) },
                    onClick = { selectedPath = path; menuOpen = false },
                )
            }
        }
    }
    problem?.let { Text(it, color = MaterialTheme.colorScheme.onSurfaceVariant) }
    if (selection == ConnectionPath.Tailscale && tailscale.included && !tailscale.configured) {
        OutlinedButton(
            onClick = signInTailscale, enabled = !tailscale.importing,
            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
        ) { Text("Sign in to Tailscale") }
        TextButton(onClick = importTailscale, enabled = !tailscale.importing) {
            Text("Import Tailscale configuration")
        }
    }

    Button(
        onClick = { connect(null, selection) }, enabled = enabled, shape = MaterialTheme.shapes.large,
        modifier = Modifier.fillMaxWidth().heightIn(min = 54.dp),
    ) {
        DeviceIcon(DeviceGlyph.Play, Modifier.size(20.dp), color = LocalContentColor.current)
        Text("Connect", Modifier.padding(start = 10.dp), style = MaterialTheme.typography.titleMedium)
    }
    if (form) {
        OutlinedButton(onClick = { connect(WorkspacePage.Metrics, selection) }, enabled = enabled,
            modifier = Modifier.fillMaxWidth()) { Text("Open workspace") }
    } else Column {
        DeviceDivider()
        DeviceRow("Remote desktop", "Access the desktop remotely", DeviceGlyph.Display, enabled = enabled) {
            connect(null, selection)
        }
        DeviceDivider()
        DeviceRow("Terminal", "Open a remote shell", DeviceGlyph.Terminal, enabled = enabled) {
            connect(WorkspacePage.Terminal, selection)
        }
        DeviceDivider()
        DeviceRow("Files", "Browse and transfer files", DeviceGlyph.Folder, enabled = enabled) {
            connect(WorkspacePage.Files, selection)
        }
        DeviceDivider()
        DeviceRow("System monitor", "Read CPU and memory usage", DeviceGlyph.Pulse, enabled = enabled) {
            connect(WorkspacePage.Metrics, selection)
        }
    }
}
