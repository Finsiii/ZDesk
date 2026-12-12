package com.zerobits.zdesk

import android.view.KeyEvent

internal object RemoteKeyboard {
    private val letters = intArrayOf(30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45, 21, 44)
    private val punctuation = mapOf(
        ' ' to 57, '-' to 12, '=' to 13, '[' to 26, ']' to 27, '\\' to 43,
        ';' to 39, '\'' to 40, '`' to 41, ',' to 51, '.' to 52, '/' to 53, '\n' to 28, '\t' to 15,
    )
    private const val UNSHIFTED = "1234567890-=[]\\;',./`"
    private const val SHIFTED = "!@#$%^&*()_+{}|:\"<>?~"

    fun sendText(text: String, shiftHeld: Boolean, send: (Int, Int) -> Unit): Boolean {
        var allSupported = true
        for (character in text.take(64)) {
            val shifted = SHIFTED.indexOf(character)
            val base = if (shifted >= 0) UNSHIFTED[shifted] else character.lowercaseChar()
            val evdev = when (base) {
                in 'a'..'z' -> letters[base - 'a']
                in '1'..'9' -> base - '1' + 2
                '0' -> 11
                else -> punctuation[base]
            }
            if (evdev == null) {
                allSupported = false
                continue
            }
            val shift = !shiftHeld && (shifted >= 0 || character in 'A'..'Z')
            if (shift) send(42, 1)
            send(evdev, 1)
            send(evdev, 0)
            if (shift) send(42, 0)
        }
        return allSupported
    }

    fun physical(event: KeyEvent): Int? {
        if (event.keyCode == KeyEvent.KEYCODE_BACK) return null
        if (event.scanCode in 1..247) return event.scanCode
        return when (event.keyCode) {
            in KeyEvent.KEYCODE_A..KeyEvent.KEYCODE_Z -> letters[event.keyCode - KeyEvent.KEYCODE_A]
            in KeyEvent.KEYCODE_1..KeyEvent.KEYCODE_9 -> event.keyCode - KeyEvent.KEYCODE_1 + 2
            KeyEvent.KEYCODE_0 -> 11
            KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> 28
            KeyEvent.KEYCODE_DEL -> 14
            KeyEvent.KEYCODE_FORWARD_DEL -> 111
            KeyEvent.KEYCODE_TAB -> 15
            KeyEvent.KEYCODE_ESCAPE -> 1
            KeyEvent.KEYCODE_SPACE -> 57
            KeyEvent.KEYCODE_DPAD_UP -> 103
            KeyEvent.KEYCODE_DPAD_DOWN -> 108
            KeyEvent.KEYCODE_DPAD_LEFT -> 105
            KeyEvent.KEYCODE_DPAD_RIGHT -> 106
            KeyEvent.KEYCODE_SHIFT_LEFT -> 42
            KeyEvent.KEYCODE_SHIFT_RIGHT -> 54
            KeyEvent.KEYCODE_CTRL_LEFT -> 29
            KeyEvent.KEYCODE_CTRL_RIGHT -> 97
            KeyEvent.KEYCODE_ALT_LEFT -> 56
            KeyEvent.KEYCODE_ALT_RIGHT -> 100
            KeyEvent.KEYCODE_META_LEFT -> 125
            KeyEvent.KEYCODE_META_RIGHT -> 126
            in KeyEvent.KEYCODE_F1..KeyEvent.KEYCODE_F10 -> event.keyCode - KeyEvent.KEYCODE_F1 + 59
            KeyEvent.KEYCODE_F11 -> 87
            KeyEvent.KEYCODE_F12 -> 88
            else -> null
        }
    }
}
