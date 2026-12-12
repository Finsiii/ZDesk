package com.zerobits.zdesk

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.media.MediaCodec
import android.media.MediaFormat
import android.os.SystemClock
import android.util.Log
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.locks.LockSupport

internal class AudioPlayback : AutoCloseable {
    private val executor = Executors.newSingleThreadExecutor { work -> Thread(work, "zdesk-audio") }
    private var active: AtomicBoolean? = null
    @Volatile private var gain = 1f

    fun setGain(level: Float) { gain = level.coerceIn(0f, 1f) }

    fun attach(handle: Long, onFailure: () -> Unit) {
        detach()
        val running = AtomicBoolean(true)
        active = running
        executor.execute {
            try {
                play(handle, running)
            } catch (failure: Exception) {
                if (running.get()) {
                    Log.w("ZDesk", "Audio playback unavailable (${failure.javaClass.simpleName})")
                    onFailure()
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

    private fun play(handle: Long, running: AtomicBoolean) {
        if (!running.get()) return
        val codec = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_AUDIO_OPUS)
        try {
            codec.configure(opusFormat(), null, null, 0)
            codec.start()
            var track: AudioTrack? = null
            try {
                val info = MediaCodec.BufferInfo()
                var input = -1
                var currentGain = -1f
                var started = false
                var pcmTiming: PcmTiming? = null
                while (running.get()) {
                    if (input < 0) input = codec.dequeueInputBuffer(10_000)
                    if (input >= 0) {
                        val buffer = checkNotNull(codec.getInputBuffer(input))
                        buffer.clear()
                        val packet = NativeCore.audio(handle, buffer, 20)
                        if (!running.get()) break
                        check(packet >= 0) { "Audio stream ended" }
                        if (packet > 0) {
                            val bytes = (packet and AUDIO_LENGTH_MASK).toInt()
                            check(bytes in 1..MAX_OPUS_PACKET && bytes <= buffer.capacity())
                            val timestamp = MediaTiming.timeUs(packet, 11, packet ushr 11)
                            codec.queueInputBuffer(input, 0, bytes, timestamp, 0)
                            input = -1
                        }
                    }
                    var output = codec.dequeueOutputBuffer(info, 0)
                    while (output >= 0 && running.get()) {
                        try {
                            if (info.size > 0 && info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG == 0) {
                                val audio = track ?: outputTrack(codec.outputFormat).also { track = it }
                                val timing = pcmTiming ?: PcmTiming(audio).also { pcmTiming = it }
                                val value = gain
                                if (value != currentGain) {
                                    check(audio.setVolume(value) == AudioTrack.SUCCESS)
                                    currentGain = value
                                }
                                val buffer = checkNotNull(codec.getOutputBuffer(output))
                                buffer.limit(info.offset + info.size)
                                buffer.position(info.offset)
                                val timestamp = info.presentationTimeUs
                                timing.silenceBefore(MediaTiming.withoutFlag(timestamp), info.size, audio.underrunCount)?.let {
                                    queuePcm(audio, it, running)
                                }
                                val delay = MediaTiming.delayUs(handle, timestamp)
                                if (delay != null) waitForPlayout(delay, running)
                                val written = queuePcm(audio, buffer, running)
                                if (written > 0 && !started) {
                                    Log.i("ZDesk", "Audio playback started (MediaCodec and AudioTrack)")
                                    started = true
                                }
                            }
                        } finally {
                            codec.releaseOutputBuffer(output, false)
                        }
                        if (!running.get()) break
                        output = codec.dequeueOutputBuffer(info, 0)
                    }
                }
            } finally {
                track?.let {
                    runCatching {
                        it.pause()
                        it.flush()
                    }
                    it.release()
                }
                codec.stop()
            }
        } finally {
            codec.release()
        }
    }

    private class PcmTiming(track: AudioTrack) {
        private val bytesPerFrame = track.channelCount *
            if (track.audioFormat == AudioFormat.ENCODING_PCM_FLOAT) 4 else 2
        private var silence: ByteBuffer? = null
        private var endUs: Long? = null
        private var underruns = track.underrunCount

        fun silenceBefore(presentationUs: Long, size: Int, currentUnderruns: Int): ByteBuffer? {
            val gap = endUs?.let { presentationUs - it }
            val continuing = currentUnderruns == underruns
            underruns = currentUnderruns
            endUs = presentationUs + (size / bytesPerFrame) * 1_000_000L / SAMPLE_RATE
            if (!continuing || gap == null || gap !in 2_500L..100_000L) return null
            val buffer = silence ?: ByteBuffer.allocateDirect(SAMPLE_RATE / 10 * bytesPerFrame).also { silence = it }
            buffer.clear()
            buffer.limit((gap * SAMPLE_RATE / 1_000_000L).toInt() * bytesPerFrame)
            return buffer
        }
    }

    private fun waitForPlayout(delayUs: Int, running: AtomicBoolean) {
        val deadline = System.nanoTime() + delayUs * 1_000L
        while (running.get()) {
            val remaining = deadline - System.nanoTime()
            if (remaining <= 0) return
            LockSupport.parkNanos(minOf(remaining, 10_000_000L))
        }
    }

    private fun queuePcm(track: AudioTrack, buffer: ByteBuffer, running: AtomicBoolean): Int {
        val start = buffer.position()
        val deadline = SystemClock.elapsedRealtime() + OUTPUT_STALL_MS
        while (buffer.hasRemaining() && running.get()) {
            val written = track.write(buffer, buffer.remaining(), AudioTrack.WRITE_NON_BLOCKING)
            check(written >= 0) { "Audio output rejected decoded data" }
            check(!buffer.hasRemaining() || SystemClock.elapsedRealtime() < deadline) { "Audio output stalled" }
            if (written == 0) LockSupport.parkNanos(OUTPUT_RETRY_NS)
        }
        return buffer.position() - start
    }

    private fun opusFormat() = MediaFormat.createAudioFormat(MediaFormat.MIMETYPE_AUDIO_OPUS, SAMPLE_RATE, CHANNELS).apply {
        setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, MAX_OPUS_PACKET)
        setByteBuffer("csd-0", ByteBuffer.allocate(19).order(ByteOrder.LITTLE_ENDIAN).apply {
            put("OpusHead".toByteArray(Charsets.US_ASCII))
            put(1)
            put(CHANNELS.toByte())
            putShort(0)
            putInt(SAMPLE_RATE)
            putShort(0)
            put(0)
            flip()
        })
        setByteBuffer("csd-1", nanos(0))
        setByteBuffer("csd-2", nanos(80_000_000))
    }

    private fun nanos(value: Long) = ByteBuffer.allocate(Long.SIZE_BYTES).order(ByteOrder.nativeOrder()).apply {
        putLong(value)
        flip()
    }

    private fun outputTrack(format: MediaFormat): AudioTrack {
        val rate = format.getInteger(MediaFormat.KEY_SAMPLE_RATE)
        val channels = format.getInteger(MediaFormat.KEY_CHANNEL_COUNT)
        check(channels == CHANNELS && rate == SAMPLE_RATE) { "Unexpected Opus output format" }
        val encoding = if (format.containsKey(MediaFormat.KEY_PCM_ENCODING))
            format.getInteger(MediaFormat.KEY_PCM_ENCODING) else AudioFormat.ENCODING_PCM_16BIT
        val sampleSize = when (encoding) {
            AudioFormat.ENCODING_PCM_16BIT -> 2
            AudioFormat.ENCODING_PCM_FLOAT -> 4
            else -> error("Unsupported PCM encoding")
        }
        val stereo = AudioFormat.CHANNEL_OUT_STEREO
        val minimum = AudioTrack.getMinBufferSize(rate, stereo, encoding)
        check(minimum > 0) { "No stereo audio output available" }
        val track = AudioTrack.Builder()
            .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build())
            .setAudioFormat(AudioFormat.Builder().setSampleRate(rate).setChannelMask(stereo).setEncoding(encoding).build())
            .setTransferMode(AudioTrack.MODE_STREAM)
            .setBufferSizeInBytes(maxOf(minimum, rate * channels * sampleSize * 60 / 1000))
            .setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY)
            .build()
        try {
            check(track.state == AudioTrack.STATE_INITIALIZED)
            track.play()
            return track
        } catch (failure: Exception) {
            track.release()
            throw failure
        }
    }

    private companion object {
        const val SAMPLE_RATE = 48_000
        const val CHANNELS = 2
        const val MAX_OPUS_PACKET = 1275
        const val AUDIO_LENGTH_MASK = (1L shl 11) - 1
        const val OUTPUT_STALL_MS = 500L
        const val OUTPUT_RETRY_NS = 5_000_000L
    }
}
