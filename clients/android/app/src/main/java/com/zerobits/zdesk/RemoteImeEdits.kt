package com.zerobits.zdesk

internal class RemoteImeEdits(
    private val press: (Int) -> Unit,
    private val type: (String) -> Unit,
    private val unsupported: () -> Unit,
) {
    private var composing = ""

    fun replace(value: CharSequence, composingEdit: Boolean) {
        val next = value.take(MAX_EDIT).filter { it in ' '..'~' || it == '\n' || it == '\t' }.toString()
        if (value.length != next.length) unsupported()
        val common = composing.commonPrefixWith(next).length
        repeat(composing.length - common) { press(BACKSPACE) }
        if (common < next.length) type(next.substring(common))
        composing = if (composingEdit) next else ""
    }

    fun delete(before: Int, after: Int) {
        val backspaces = before.coerceIn(0, MAX_EDIT)
        repeat(backspaces) { press(BACKSPACE) }
        repeat(after.coerceIn(0, MAX_EDIT)) { press(DELETE) }
        composing = composing.dropLast(backspaces)
    }

    fun finish() {
        composing = ""
    }

    private companion object {
        const val MAX_EDIT = 64
        const val BACKSPACE = 14
        const val DELETE = 111
    }
}
