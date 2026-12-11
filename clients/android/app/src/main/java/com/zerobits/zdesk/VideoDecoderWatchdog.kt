package com.zerobits.zdesk

internal class VideoDecoderWatchdog {
    private var lastWorkAt: Long? = null
    private var waitingSince: Long? = null

    fun stalled(now: Long, hasWork: Boolean, producedOutput: Boolean): Boolean {
        val lastWork = lastWorkAt
        if (producedOutput || lastWork == null || now - lastWork >= INPUT_IDLE_MS) {
            waitingSince = null
        }
        if (!hasWork) return false

        lastWorkAt = now
        val start = waitingSince ?: now.also { waitingSince = it }
        return now - start >= STALL_MS
    }

    private companion object {
        const val INPUT_IDLE_MS = 1_000L
        const val STALL_MS = 5_000L
    }
}
