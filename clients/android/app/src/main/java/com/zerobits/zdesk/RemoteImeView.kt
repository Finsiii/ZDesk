package com.zerobits.zdesk

import android.content.Context
import android.text.InputType
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager

internal class RemoteImeView(
    context: Context,
    private val sendKey: (Int, Int) -> Unit,
    type: (String) -> Unit,
    unsupported: () -> Unit,
) : View(context) {
    private val ime = context.getSystemService(InputMethodManager::class.java)
    private val edits = RemoteImeEdits(::press, type, unsupported)
    private var requested = false

    init {
        isFocusable = false
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    fun showKeyboard(open: Boolean) {
        if (requested == open) return
        requested = open
        if (open) {
            isFocusableInTouchMode = true
            requestFocus()
            showWhenFocused()
        } else {
            ime.hideSoftInputFromWindow(windowToken, 0)
            clearFocus()
            isFocusableInTouchMode = false
            isFocusable = false
            edits.finish()
        }
    }

    override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
        super.onWindowFocusChanged(hasWindowFocus)
        if (hasWindowFocus && requested) showWhenFocused()
    }

    private fun showWhenFocused() {
        post {
            if (requested && hasFocus() && hasWindowFocus()) {
                ime.showSoftInput(this, InputMethodManager.SHOW_IMPLICIT)
            }
        }
    }

    override fun onCheckIsTextEditor(): Boolean = requested

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection? {
        if (!requested) return null
        outAttrs.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        outAttrs.imeOptions = EditorInfo.IME_ACTION_NONE or EditorInfo.IME_FLAG_NO_FULLSCREEN or
            EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
        outAttrs.initialSelStart = 0
        outAttrs.initialSelEnd = 0
        return object : BaseInputConnection(this, true) {
            override fun commitText(text: CharSequence, newCursorPosition: Int): Boolean = edit {
                edits.replace(text, composingEdit = false)
            }

            override fun setComposingText(text: CharSequence, newCursorPosition: Int): Boolean = edit {
                edits.replace(text, composingEdit = true)
            }

            override fun finishComposingText(): Boolean = edit(edits::finish)

            override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean = edit {
                edits.delete(beforeLength, afterLength)
            }

            override fun deleteSurroundingTextInCodePoints(beforeLength: Int, afterLength: Int): Boolean =
                deleteSurroundingText(beforeLength, afterLength)

            override fun performEditorAction(actionCode: Int): Boolean = edit {
                edits.finish()
                press(28)
            }

            override fun sendKeyEvent(event: KeyEvent): Boolean {
                val key = RemoteKeyboard.physical(event) ?: return super.sendKeyEvent(event)
                return edit {
                    edits.finish()
                    when (event.action) {
                        KeyEvent.ACTION_DOWN -> sendKey(key, 1)
                        KeyEvent.ACTION_UP -> sendKey(key, 0)
                    }
                }
            }
        }
    }

    private inline fun edit(action: () -> Unit): Boolean {
        if (!requested) return false
        action()
        return true
    }

    private fun press(code: Int) {
        sendKey(code, 1)
        sendKey(code, 0)
    }
}
