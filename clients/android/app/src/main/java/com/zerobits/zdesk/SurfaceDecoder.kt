package com.zerobits.zdesk

import android.media.MediaCodec
import android.media.MediaCodecList
import android.media.MediaFormat
import android.os.Build
import android.os.SystemClock
import android.util.Log
import android.view.Surface
import java.nio.ByteBuffer
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

internal data class VideoPlayback(
    val rendered: Long = 0,
    val fps: Int? = null,
    val decodeMs: Long? = null,
)

internal class SurfaceDecoder : AutoCloseable {
    private val executor = Executors.newSingleThreadExecutor { work ->
        Thread(work, "zdesk-decoder")
    }
    private var active: AtomicBoolean? = null

    fun attach(
        surface: Surface,
        handle: Long,
        width: Int,
        height: Int,
        onRendered: (String, VideoPlayback) -> Unit,
        onError: (String) -> Unit,
    ) {
        detach()
        val running = AtomicBoolean(true)
        active = running
        executor.execute {
            try {
                if (BuildConfig.DEBUG && Build.MODEL.contains("WayDroid", ignoreCase = true)) {
                    decodeSoftware(surface, running, handle, width, height, onRendered)
                    return@execute
                }
                val firstFrame = ByteBuffer.allocateDirect(2 * 1024 * 1024)
                val firstMetadata = firstKeyframe(running, handle, firstFrame) ?: return@execute
                val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, width, height)
                val codec = if (width > 1920 || height > 1080) {
                    format.setInteger(MediaFormat.KEY_FRAME_RATE, 30)
                    val name = MediaCodecList(MediaCodecList.REGULAR_CODECS).findDecoderForFormat(format)
                    checkNotNull(name) { "The Android decoder cannot display ${width}×${height}." }
                    MediaCodec.createByCodecName(name)
                } else {
                    MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
                }
                try {
                    format.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, firstFrame.capacity())
                    firstFrame.limit(frameSize(firstMetadata))
                    format.setByteBuffer("csd-0", parameterSet(firstFrame, 7))
                    format.setByteBuffer("csd-1", parameterSet(firstFrame, 8))
                    if (Build.VERSION.SDK_INT >= 30 && codec.codecInfo
                            .getCapabilitiesForType(MediaFormat.MIMETYPE_VIDEO_AVC)
                            .isFeatureSupported(android.media.MediaCodecInfo.CodecCapabilities.FEATURE_LowLatency)
                    ) {
                        format.setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
                    }
                    if (BuildConfig.DEBUG) Log.i("ZDesk", "Configuring decoder ${codec.name}")
                    codec.configure(format, surface, null, 0)
                    if (BuildConfig.DEBUG) Log.i("ZDesk", "Starting decoder ${codec.name}")
                    codec.start()
                    try {
                        decode(codec, running, handle, firstFrame, firstMetadata, onRendered)
                    } finally {
                        codec.stop()
                    }
                } finally {
                    codec.release()
                }
            } catch (error: Exception) {
                if (running.get() && surface.isValid) {
                    if (BuildConfig.DEBUG) Log.w("ZDesk", "Decoder failed", error)
                    onError(error.localizedMessage ?: "Video decoder failed")
                }
            }
        }
    }

    fun detach() {
        active?.set(false)
        active = null
    }

    override fun close() {
        detach()
        executor.shutdown()
    }

    private fun decodeSoftware(surface: Surface, running: AtomicBoolean, handle: Long,
        width: Int, height: Int, onRendered: (String, VideoPlayback) -> Unit) {
        val window = NativeCore.openWindow(surface, width, height)
        check(window != 0L) { "Could not open native rendering surface" }
        try {
            val decoder = NativeCore.openSoftwareDecoder()
            check(decoder != 0L) { "Could not open OpenH264 decoder" }
            val started = SystemClock.elapsedRealtime()
            var rendered = 0L
            val samples = PlaybackSamples(started)
            var lastOutput = started
            try {
                while (running.get()) {
                    val result = NativeCore.softwareFrame(handle, decoder, window)
                    if (result == -1 || !running.get() || !surface.isValid) break
                    check(result >= 0) { "Software rendering failed ($result)" }
                    val now = SystemClock.elapsedRealtime()
                    if (result == 1) {
                        rendered += 1
                        lastOutput = now
                        if (rendered == 1L) Log.i("ZDesk", "Surface rendering codec=OpenH264 firstOutputMs=${now - started}")
                    }
                    samples.sample(now, rendered)?.let { onRendered("OpenH264", it) }
                    check(now - lastOutput < 65_000) { "No H.264 output received" }
                }
            } finally {
                NativeCore.closeSoftwareDecoder(decoder)
                Log.i("ZDesk", "Surface decoder stopped rendered=$rendered elapsedMs=${SystemClock.elapsedRealtime() - started}")
            }
        } finally {
            NativeCore.closeWindow(window)
        }
    }

    private fun firstKeyframe(running: AtomicBoolean, handle: Long, target: ByteBuffer): Long? {
        val start = SystemClock.elapsedRealtime()
        while (running.get()) {
            val metadata = NativeCore.frame(handle, target, 40)
            if (metadata == -1L) return null
            check(metadata != -2L) { "Encoded keyframe exceeds decoder limit" }
            if (metadata > 0 && metadata and (1L shl 22) != 0L) return metadata
            check(SystemClock.elapsedRealtime() - start < 65_000) { "No H.264 keyframe received" }
        }
        return null
    }

    private fun frameSize(metadata: Long) = (metadata and ((1L shl 22) - 1)).toInt()

    private fun parameterSet(frame: ByteBuffer, kind: Int): ByteBuffer {
        val limit = frame.limit()
        var start = -1
        var end = limit
        for (index in 0 until limit - 3) {
            if (frame[index] != 0.toByte() || frame[index + 1] != 0.toByte() || frame[index + 2] != 1.toByte()) continue
            if (start >= 0) {
                end = if (index > 0 && frame[index - 1] == 0.toByte()) index - 1 else index
                break
            }
            if (frame[index + 3].toInt() and 31 == kind) start = index + 3
        }
        check(start in 0 until end) { "Missing H.264 parameter set $kind" }
        val result = ByteBuffer.allocate(4 + end - start)
        result.putInt(1)
        result.put(frame.duplicate().apply { position(start); limit(end) })
        result.flip()
        return result
    }

    private fun decode(
        codec: MediaCodec, running: AtomicBoolean, handle: Long,
        firstFrame: ByteBuffer, firstMetadata: Long, onRendered: (String, VideoPlayback) -> Unit,
    ) {
        val info = MediaCodec.BufferInfo()
        val started = SystemClock.elapsedRealtime()
        var rendered = 0L
        val samples = PlaybackSamples(started)
        var decodeMs: Long? = null
        var input = -1
        var firstPending = true
        val watchdog = VideoDecoderWatchdog()
        while (running.get()) {
            if (input < 0) input = codec.dequeueInputBuffer(0)
            var hasWork = input < 0
            if (input >= 0) {
                val target = checkNotNull(codec.getInputBuffer(input))
                val metadata = if (firstPending) {
                    target.put(firstFrame)
                    firstPending = false
                    firstMetadata
                } else {
                    NativeCore.frame(handle, target, 15)
                }
                if (metadata == -1L) break
                check(metadata != -2L) { "Encoded frame exceeds decoder input buffer" }
                if (metadata > 0) {
                    val flags = if (metadata and (1L shl 22) != 0L) MediaCodec.BUFFER_FLAG_KEY_FRAME else 0
                    val timestamp = MediaTiming.timeUs(metadata, 23, System.nanoTime() / 1_000)
                    codec.queueInputBuffer(input, 0, frameSize(metadata), timestamp, flags)
                    input = -1
                    hasWork = true
                }
            }
            var output = codec.dequeueOutputBuffer(info, if (input < 0) 5_000 else 0)
            if (BuildConfig.DEBUG && output == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) Log.i("ZDesk", "Decoder output format ${codec.outputFormat}")
            val producedOutput = output >= 0
            if (producedOutput) {
                var newestTimestamp = info.presentationTimeUs
                while (true) {
                    val next = codec.dequeueOutputBuffer(info, 0)
                    if (next < 0) break
                    codec.releaseOutputBuffer(output, false)
                    output = next
                    newestTimestamp = info.presentationTimeUs
                }
                val presentAt = System.nanoTime()
                val delayUs = MediaTiming.delayUs(handle, newestTimestamp)
                decodeMs = if (delayUs == null) ((presentAt / 1_000 - newestTimestamp) / 1_000).coerceAtLeast(0) else null
                codec.releaseOutputBuffer(output, presentAt + (delayUs ?: 0) * 1_000L)
                rendered += 1
                if (BuildConfig.DEBUG && rendered == 1L) {
                    Log.i("ZDesk", "Surface rendering codec=${codec.name} firstOutputMs=${SystemClock.elapsedRealtime() - started}")
                }
            }
            val now = SystemClock.elapsedRealtime()
            samples.sample(now, rendered, decodeMs)?.let { onRendered(codec.name, it) }
            check(!watchdog.stalled(now, hasWork, producedOutput)) {
                "Decoder stopped producing video"
            }
        }
        if (BuildConfig.DEBUG) {
            Log.i("ZDesk", "Surface decoder stopped rendered=$rendered elapsedMs=${SystemClock.elapsedRealtime() - started}")
        }
    }

    private class PlaybackSamples(private var reportedAt: Long) {
        private var reportedFrames = 0L

        fun sample(now: Long, rendered: Long, decodeMs: Long? = null): VideoPlayback? {
            val interval = now - reportedAt
            val first = reportedFrames == 0L && rendered > 0
            if (!first && interval < 1_000) return null
            val count = rendered - reportedFrames
            val fps = if (first) null else ((count * 1_000 + interval / 2) / interval).toInt()
            reportedAt = now
            reportedFrames = rendered
            return VideoPlayback(rendered, fps, decodeMs.takeIf { count > 0 })
        }
    }
}
