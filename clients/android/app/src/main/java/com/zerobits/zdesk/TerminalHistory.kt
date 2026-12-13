package com.zerobits.zdesk

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import org.json.JSONObject

internal data class TerminalArchive(val epoch: Long, val end: Long, val rows: List<TerminalHistoryLine>)

internal class TerminalHistory {
    private var first = 0L
    private var end = 0L
    private var epoch = 0L
    private var supported = false
    private var waitingForFrame = false
    private val cache = HashMap<Long, TerminalHistoryLine>()
    var archive: TerminalArchive? by mutableStateOf(null)
        private set

    val before: Long?
        get() = archive?.let { (end - it.rows.size).takeIf { id -> id > first && !waitingForFrame } }

    fun observeFrame(data: JSONObject) {
        if (!data.has("history_end") || data.optBoolean("alternate_screen")) return
        val nextEnd = data.optLong("history_end")
        val nextFirst = data.optLong("history_start")
        val nextEpoch = data.optLong("history_epoch")
        if (nextFirst < 0L || nextEnd < nextFirst || nextEnd - nextFirst > 400L) return
        if (!supported || epoch != nextEpoch) cache.clear()
        if (!supported || first != nextFirst || end != nextEnd || epoch != nextEpoch) {
            supported = true
            first = nextFirst
            end = nextEnd
            epoch = nextEpoch
            cache.keys.removeAll { it < first || it >= end }
            publish()
        }
        waitingForFrame = false
    }

    fun readPage(data: JSONObject) {
        if (!supported || data.optLong("history_epoch") != epoch) {
            waitingForFrame = true
            return
        }
        val lines = data.optJSONArray("lines") ?: return
        val pageFirst = data.optLong("first", -1L)
        if (lines.length() !in 1..64 || pageFirst !in first until end ||
            pageFirst > end - lines.length()
        ) {
            waitingForFrame = true
            return
        }
        for (i in 0 until lines.length()) {
            val line = TerminalHistoryLine.read(lines.get(i)) ?: continue
            cache[pageFirst + i] = line
        }
        val previousCount = archive?.rows?.size
        publish()
        waitingForFrame = archive?.rows?.size == previousCount
    }

    fun reset() {
        supported = false
        waitingForFrame = false
        cache.clear()
        archive = null
    }

    private fun publish() {
        val newestFirst = ArrayList<TerminalHistoryLine>()
        for (id in (end - 1) downTo first) {
            newestFirst.add(cache[id] ?: break)
        }
        newestFirst.reverse()
        archive = TerminalArchive(epoch, end, newestFirst)
    }
}
