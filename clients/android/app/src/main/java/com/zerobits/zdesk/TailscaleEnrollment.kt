package com.zerobits.zdesk

import android.content.ContentResolver
import android.net.Uri
import android.system.Os
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.nio.ByteBuffer
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

private const val MAX_ENROLLMENT_BYTES = 16 * 1024
private const val OWNER_READ_WRITE = 0x180

internal data class TailscaleAvailability(
    val included: Boolean,
    val configured: Boolean,
    val importing: Boolean,
) {
    val requiresSignIn: Boolean get() = included && !configured
}

internal class InvalidTailscaleEnrollment : IOException()

internal suspend fun signInToTailscale(config: File, onBrowserUrl: (Uri) -> Unit): Boolean =
    withContext(Dispatchers.IO) {
        val handle = NativeCore.startTailscaleLogin(config.absolutePath)
        if (handle <= 0) return@withContext false
        try {
            withTimeoutOrNull(240_000) {
                var offered: Uri? = null
                var status = NativeCore.pollTailscaleLogin(handle)
                while (status == "waiting" || status.startsWith("https://")) {
                    if (status != "waiting") {
                        val uri = Uri.parse(status)
                        if (uri.scheme != "https" || uri.encodedAuthority != "login.tailscale.com" ||
                            uri.encodedPath?.startsWith("/a/") != true
                        ) return@withTimeoutOrNull false
                        if (uri != offered) {
                            offered = uri
                            withContext(Dispatchers.Main) { onBrowserUrl(uri) }
                        }
                    }
                    delay(1_000)
                    status = NativeCore.pollTailscaleLogin(handle)
                }
                status == "ready"
            } ?: false
        } finally {
            NativeCore.cancelTailscaleLogin(handle)
        }
    }

internal fun installTailscaleEnrollment(resolver: ContentResolver, source: Uri, destination: File) {
    val contents = ByteArray(MAX_ENROLLMENT_BYTES + 1)
    try {
        val input = resolver.openInputStream(source) ?: throw IOException()
        val length = input.use {
            var offset = 0
            while (offset < contents.size) {
                val read = it.read(contents, offset, contents.size - offset)
                if (read == -1) break
                if (read == 0) throw IOException()
                offset += read
            }
            offset
        }
        if (length == 0 || length > MAX_ENROLLMENT_BYTES) throw InvalidTailscaleEnrollment()
        val json = try {
            Charsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(contents, 0, length)).toString()
        } catch (_: java.nio.charset.CharacterCodingException) {
            throw InvalidTailscaleEnrollment()
        }
        if (!NativeCore.validateTailscaleEnrollment(json)) throw InvalidTailscaleEnrollment()

        val temporary = File.createTempFile("tailscale-", ".tmp", destination.parentFile)
        try {
            FileOutputStream(temporary).use { output ->
                Os.fchmod(output.fd, OWNER_READ_WRITE)
                output.write(contents, 0, length)
                output.fd.sync()
            }
            Os.rename(temporary.absolutePath, destination.absolutePath)
        } finally {
            temporary.delete()
        }
    } finally {
        contents.fill(0)
    }
}

internal fun isTailnetEndpoint(address: String): Boolean {
    val endpoint = address.trim()
    val delimiter = endpoint.lastIndexOf(':')
    if (delimiter < 0) return false
    val port = endpoint.substring(delimiter + 1).toIntOrNull() ?: return false
    if (port !in 1..65535) return false
    val octets = endpoint.substring(0, delimiter).split('.')
    if (octets.size != 4 || octets.any { octet ->
        octet.isEmpty() || octet.length > 3 || octet.any { it !in '0'..'9' } ||
            (octet.length > 1 && octet.startsWith('0')) || octet.toInt() !in 0..255
    }) return false
    return octets[0] == "100" && octets[1].toInt() in 64..127
}
