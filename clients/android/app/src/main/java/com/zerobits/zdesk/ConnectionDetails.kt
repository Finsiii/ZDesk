package com.zerobits.zdesk

import org.json.JSONObject
import java.util.Locale

internal data class ConnectionDetails(
    val state: String = "connecting",
    val width: Int = 0,
    val height: Int = 0,
    val control: Boolean = false,
    val message: String = "",
    val frames: Long = 0,
    val dropped: Long = 0,
    val connectMs: Long = 0,
    val rttUs: Long = 0,
    val workspaceReplyMs: Long = 0,
    val workspaceTransport: String = "",
    val connectionType: String = "",
    val provider: String = "",
    val tailscalePath: String = "",
    val generation: Int = 0,
    val reconnectAttempt: Int = 0,
    val audio: Boolean = false,
    val hostStats: HostStats? = null,
    val access: WorkspaceAccess = WorkspaceAccess(),
) {
    val rttLabel: String
        get() = if (rttUs > 0) "RTT ${decimal(rttUs / 1000.0)} ms" else "RTT —"

    val slowNetwork: Boolean get() = rttUs >= 250_000

    val tailscalePathLabel: String?
        get() = when (tailscalePath) {
            "direct" -> "Direct P2P"
            "derp" -> "DERP relay"
            "peer_relay" -> "Peer relay"
            else -> null
        }

    fun report(decoder: String, rendered: Long, videoExpected: Boolean = true): String = buildString {
        when (state) {
            "reconnecting" -> appendLine(if (reconnectAttempt > 0) "Reconnecting · Attempt $reconnectAttempt" else "Reconnecting")
            "failed" -> appendLine("Connection failed")
            "closed" -> appendLine("Session ended")
        }
        when (provider) {
            "native_lan" -> appendLine("Provider · Native LAN")
            "rendezvous" -> appendLine("Provider · ZDesk Internet profile")
            "tailscale" -> appendLine("Provider · Tailscale")
        }
        when (connectionType) {
            "lan" -> appendLine("LAN session")
            "direct" -> appendLine("Direct Internet session")
            "relay" -> appendLine("TURN relay session")
            "tailscale" -> appendLine("Observed Tailscale path · ${tailscalePathLabel ?: "Unavailable"}")
        }
        if (connectMs > 0) appendLine("Connection setup · $connectMs ms")
        if (rttUs > 0) appendLine("Round-trip time · ${decimal(rttUs / 1000.0)} ms")
        if (!videoExpected) {
            appendLine("Workspace · No video")
            when (workspaceTransport) {
                "tls_stream" -> appendLine("Workspace transport · TLS over Tailscale")
                "webrtc" -> appendLine("Workspace transport · WebRTC")
            }
            if (workspaceReplyMs > 0) appendLine("Workspace response · $workspaceReplyMs ms")
        } else if (width > 0 && height > 0) {
            appendLine()
            appendLine("Session")
            appendLine("Video · H.264, $width × $height")
            if (decoder == "OpenH264" || androidCodecName.matches(decoder)) {
                appendLine("Decoder · $decoder")
            }
            appendLine("Received frames · $frames")
            appendLine("Dropped at client · $dropped")
            appendLine("Rendered frames · $rendered")
        }
        appendLine()
        if (!videoExpected) return@buildString
        if (hostStats == null) {
            appendLine("Host statistics unavailable")
        } else {
            appendLine("Host")
            when (hostStats.captureBackend) {
                "x11" -> appendLine("Capture · X11")
                "wayland-portal" -> appendLine("Capture · Wayland portal")
                "wayland-hyprland" -> appendLine("Capture · Wayland portal · Hyprland input")
            }
            if (hostStats.encoder in encoders) appendLine("Encoder · ${hostStats.encoder}")
            val profile = hostStats.profile.lowercase()
            if (profile in profiles) appendLine("Profile · ${profile.replaceFirstChar(Char::titlecase)}")
            appendLine("Video startup · ${hostStats.startupMs} ms")
            appendLine("Frame rate limit · ${hostStats.fpsLimit} FPS")
            appendLine("Encoder target · ${hostStats.targetKbps} kbit/s")
            appendLine("Sent frames · ${hostStats.frames}")
            appendLine("Skipped before encoding · ${hostStats.skippedFrames}")
            if (hostStats.elapsedMs > 0) {
                val rate = 8.0 * hostStats.bytes / hostStats.elapsedMs
                appendLine("Average H.264 payload · ${decimal(rate)} kbit/s")
            }
        }
        if (state == "connected" && frames == 0L) {
            appendLine()
            appendLine("If video stays blank, check the host’s screen sharing prompt and encoder.")
        }
        if (dropped > 0) {
            appendLine()
            appendLine("If video stutters, try lowering the host’s frame rate or resolution.")
        }
    }.trim()

    companion object {
        private val androidCodecName = Regex("(?:c2|OMX)\\.[A-Za-z0-9_.-]{1,96}")
        private val encoders = setOf("x264enc", "nvh264enc", "vah264enc")
        private val profiles = setOf("fixed", "eco", "balanced", "performance", "quality", "custom")

        fun parse(data: String?): ConnectionDetails {
            if (data == null) return ConnectionDetails(state = "closed")
            val json = JSONObject(data)
            val format = json.optJSONObject("format")
            return ConnectionDetails(
                state = json.optString("state"),
                width = format?.optInt("width") ?: 0,
                height = format?.optInt("height") ?: 0,
                control = json.optBoolean("control"),
                message = json.optString("message"),
                frames = json.optLong("frames"),
                dropped = json.optLong("dropped"),
                connectMs = json.optLong("connect_ms"),
                rttUs = json.optLong("rtt_us"),
                workspaceReplyMs = json.optLong("workspace_reply_ms"),
                workspaceTransport = json.optString("workspace_transport"),
                connectionType = json.optString("connection_type"),
                provider = json.optString("provider"),
                tailscalePath = json.optString("tailscale_path"),
                generation = json.optInt("generation"),
                reconnectAttempt = json.optInt("attempt"),
                audio = json.optBoolean("audio"),
                hostStats = json.optJSONObject("host_stats")?.let(HostStats::parse),
                access = WorkspaceAccess.parse(json.optJSONObject("access")),
            )
        }

        private fun decimal(value: Double) = String.format(Locale.ROOT, "%.1f", value)
    }
}

internal data class WorkspaceAccess(
    val metrics: Boolean = false,
    val files: Boolean = false,
    val filesReadOnly: Boolean = false,
    val terminal: Boolean = false,
    val clipboard: Boolean = false,
) {
    companion object {
        fun parse(json: JSONObject?) = WorkspaceAccess(
            metrics = json?.optBoolean("metrics") == true,
            files = json?.optBoolean("files") == true,
            filesReadOnly = json?.optBoolean("files_read_only") == true,
            terminal = json?.optBoolean("terminal") == true,
            clipboard = json?.optBoolean("clipboard") == true,
        )
    }
}

internal data class HostStats(
    val captureBackend: String,
    val encoder: String,
    val profile: String,
    val startupMs: Long,
    val fpsLimit: Int,
    val targetKbps: Long,
    val frames: Long,
    val skippedFrames: Long,
    val bytes: Long,
    val elapsedMs: Long,
) {
    companion object {
        fun parse(json: JSONObject) = HostStats(
            captureBackend = json.optString("capture_backend"),
            encoder = json.optString("encoder"),
            profile = json.optString("profile"),
            startupMs = json.optLong("startup_ms"),
            fpsLimit = json.optInt("fps_limit"),
            targetKbps = json.optLong("target_kbps"),
            frames = json.optLong("frames"),
            skippedFrames = json.optLong("skipped_frames"),
            bytes = json.optLong("bytes"),
            elapsedMs = json.optLong("elapsed_ms"),
        )
    }
}
