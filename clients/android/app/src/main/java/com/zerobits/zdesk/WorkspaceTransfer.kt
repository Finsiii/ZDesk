package com.zerobits.zdesk

import android.content.Context
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import android.util.Base64
import android.webkit.MimeTypeMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.io.RandomAccessFile
import java.security.MessageDigest

internal class WorkspaceTransfer private constructor(
    private val context: Context,
    private val uploadSource: Uri?,
    private val downloadFolder: Uri?,
    private var remote: String,
    private val downloadName: String?,
) : AutoCloseable {
    private enum class Phase { Prepare, Start, Data, Finish, Cancel, Done }

    private val digest = MessageDigest.getInstance("SHA-256")
    private var phase = if (uploadSource == null) Phase.Start else Phase.Prepare
    private var size = 0L
    private var offset = 0L
    private var hash = ""
    private var uploadChunk: ByteArray? = null
    private var staged: File? = null
    private var message = ""
    @Volatile private var cancelRequested = false
    @Volatile private var disposed = false

    var uploaded = false
        private set
    var downloadedUri: Uri? = null
        private set
    val finished get() = phase == Phase.Done
    val cancellable get() = !cancelRequested && phase !in listOf(Phase.Finish, Phase.Cancel, Phase.Done)
    val progress get() = if (size == 0L) 0f else offset.toFloat() / size
    val status get() = message.ifEmpty {
        when (phase) {
            Phase.Prepare -> "Preparing upload…"
            Phase.Finish -> "Verifying transfer…"
            else -> if (uploadSource != null) "Uploading…" else "Downloading…"
        }
    }

    fun cancel() { if (cancellable) cancelRequested = true }

    suspend fun next(): JSONObject? = withContext(Dispatchers.IO) {
        if (cancelRequested && !finished) fail("Transfer cancelled.")
        try {
            if (phase == Phase.Prepare) prepareUpload()
            when (phase) {
                Phase.Start -> if (uploadSource == null) {
                    command("download_start").put("path", remote)
                } else {
                    command("upload_start").put("path", remote).put("size", size).put("sha256", hash)
                }
                Phase.Data -> if (uploadSource == null) {
                    command("download_chunk").put("offset", offset)
                } else if (offset == size) {
                    phase = Phase.Finish
                    command("upload_finish")
                } else {
                    val bytes = uploadChunk ?: readUploadChunk()
                    command("upload_chunk").put("offset", offset).put("data", Base64.encodeToString(bytes, Base64.NO_WRAP))
                }
                Phase.Finish -> command("upload_finish")
                Phase.Cancel -> command("cancel_transfer")
                Phase.Prepare, Phase.Done -> null
            }
        } catch (error: CancellationException) {
            throw error
        } catch (_: Exception) {
            fail(if (cancelRequested) "Transfer cancelled." else "Could not read the selected file.")
            command("cancel_transfer")
        }
    }

    suspend fun reply(op: String, data: JSONObject) = withContext(Dispatchers.IO) {
        if (op == "cancel_transfer") {
            phase = Phase.Done
            return@withContext
        }
        if (cancelRequested && phase != Phase.Finish) {
            fail("Transfer cancelled.")
            return@withContext
        }
        if (!data.optBoolean("ok")) {
            fail(data.optString("error", "File transfer failed."))
            return@withContext
        }
        try {
            when (op) {
                "download_start" -> acceptDownload(data)
                "download_chunk" -> writeDownload(data)
                "upload_start" -> phase = Phase.Data
                "upload_chunk" -> {
                    val next = data.optLong("offset", -1)
                    val length = uploadChunk?.size ?: 0
                    if (length == 0 || next != offset + length) throw IOException("Unexpected upload offset")
                    uploadChunk = null
                    offset = next
                }
                "upload_finish" -> {
                    uploaded = data.optLong("size", -1) == size && data.optString("sha256") == hash
                    phase = Phase.Done
                    message = if (uploaded) "Upload verified and saved." else "The host did not confirm the upload digest."
                }
            }
        } catch (error: CancellationException) {
            throw error
        } catch (_: Exception) {
            fail("The file transfer could not be verified or saved.")
        }
    }

    private suspend fun prepareUpload() {
        val uri = checkNotNull(uploadSource)
        val resolver = context.contentResolver
        val name = resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
            if (it.moveToFirst()) it.getString(0) else null
        }
        if (name == null || name.isEmpty() || name == "." || name == ".." ||
            name.toByteArray(Charsets.UTF_8).size > 255 || '/' in name || '\\' in name || '\u0000' in name
        ) {
            fail("The selected document needs a valid filename.")
            return
        }
        remote = if (remote.isEmpty()) name else "$remote/$name"
        val temp = createStaged()
        val source = resolver.openInputStream(uri) ?: throw IOException("Document could not be opened")
        source.use { input ->
            temp.outputStream().use { output ->
                val block = ByteArray(128 * 1024)
                while (true) {
                    ensureTransferActive()
                    val count = input.read(block)
                    if (count < 0) break
                    if (size + count > MAX_FILE_BYTES) {
                        fail("File exceeds the 64 MiB transfer limit.")
                        return
                    }
                    output.write(block, 0, count)
                    digest.update(block, 0, count)
                    size += count
                }
            }
        }
        hash = digest.digest().hex()
        phase = Phase.Start
    }

    private fun readUploadChunk(): ByteArray {
        val chunk = ByteArray(minOf(size - offset, CHUNK_BYTES.toLong()).toInt())
        RandomAccessFile(checkNotNull(staged), "r").use { file ->
            file.seek(offset)
            file.readFully(chunk)
        }
        uploadChunk = chunk
        return chunk
    }

    private fun acceptDownload(data: JSONObject) {
        size = data.optLong("size", -1)
        hash = data.optString("sha256").lowercase()
        if (size !in 0..MAX_FILE_BYTES || !SHA256.matches(hash)) throw IOException("Invalid download size or digest")
        createStaged()
        phase = Phase.Data
    }

    private suspend fun writeDownload(data: JSONObject) {
        val encoded = data.getString("data")
        if (encoded.length > 10924 || !BASE64.matches(encoded)) throw IOException("Invalid encoded chunk")
        val bytes = Base64.decode(encoded, Base64.NO_WRAP)
        val next = data.optLong("offset", -1)
        val done = data.getBoolean("done")
        if (bytes.size > CHUNK_BYTES || next != offset + bytes.size || next > size ||
            (bytes.isEmpty() && !done) || done != (next == size)
        ) throw IOException("Unexpected download chunk")
        checkNotNull(staged).appendBytes(bytes)
        digest.update(bytes)
        offset = next
        if (!done) return
        if (digest.digest().hex() != hash) throw IOException("Wrong download digest")
        phase = Phase.Finish
        downloadedUri = publishDownload()
        phase = Phase.Done
        message = "Download verified and saved."
    }

    private suspend fun publishDownload(): Uri {
        val tree = checkNotNull(downloadFolder)
        val resolver = context.contentResolver
        val parent = DocumentsContract.buildDocumentUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree))
        val name = checkNotNull(downloadName)
        val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase())
            ?: "application/octet-stream"
        val uri = DocumentsContract.createDocument(resolver, parent, mime, name)
            ?: throw IOException("Could not create the download")
        var complete = false
        try {
            val output = resolver.openOutputStream(uri, "w") ?: throw IOException("Could not write the download")
            checkNotNull(staged).inputStream().use { input ->
                output.use { stream -> copyDownload(input, stream) }
            }
            complete = true
        } finally {
            if (!complete) runCatching { DocumentsContract.deleteDocument(resolver, uri) }
        }
        return uri
    }

    private suspend fun copyDownload(input: InputStream, output: OutputStream) {
        val block = ByteArray(128 * 1024)
        while (true) {
            ensureTransferActive()
            val count = input.read(block)
            if (count < 0) return
            output.write(block, 0, count)
        }
    }

    private suspend fun ensureTransferActive() {
        currentCoroutineContext().ensureActive()
        if (disposed || cancelRequested) throw IOException("File transfer cancelled")
    }

    private fun fail(reason: String) {
        message = reason
        phase = Phase.Cancel
    }

    @Synchronized
    private fun createStaged(): File {
        if (disposed) throw IOException("File transfer closed")
        return File.createTempFile("zdesk-transfer-", ".tmp", context.cacheDir).also { staged = it }
    }

    @Synchronized
    override fun close() {
        disposed = true
        staged?.delete()
    }

    companion object {
        private const val CHUNK_BYTES = 8 * 1024
        private const val MAX_FILE_BYTES = 64L * 1024 * 1024
        private val SHA256 = Regex("[0-9a-f]{64}")
        private val BASE64 = Regex("[A-Za-z0-9+/]*={0,2}")

        fun upload(context: Context, source: Uri, parent: String) =
            WorkspaceTransfer(context.applicationContext, source, null, parent, null)

        fun download(context: Context, folder: Uri, remote: String, name: String) =
            WorkspaceTransfer(context.applicationContext, null, folder, remote, name)

        private fun command(op: String) = JSONObject().put("op", op)
        private fun ByteArray.hex() = joinToString("") { "%02x".format(it) }
    }
}
