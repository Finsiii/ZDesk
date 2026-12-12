package com.zerobits.zdesk

internal class RemoteTouchContacts {
    var canceled = false
        private set
    private var readyAt: Long? = null

    fun reset() {
        canceled = false
        readyAt = null
    }

    fun canMovePair(count: Int, pointerAdded: Boolean, time: Long): Boolean {
        if (count > 2) canceled = true
        if (canceled) return false
        if (count < 2) {
            readyAt = null
            return false
        }
        if (pointerAdded || readyAt == null) readyAt = time + PAIR_SETTLE_MS
        return time >= checkNotNull(readyAt)
    }

    private companion object {
        const val PAIR_SETTLE_MS = 60L
    }
}
