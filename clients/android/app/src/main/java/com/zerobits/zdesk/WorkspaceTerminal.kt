package com.zerobits.zdesk

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Typeface
import android.text.InputType
import android.util.TypedValue
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.accessibility.AccessibilityNodeInfo
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.widget.TextView
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import org.json.JSONObject

@Composable
internal fun WorkspaceTerminal(
    active: Boolean,
    profiles: List<String>,
    defaultShell: String,
    shell: String,
    view: String,
    screen: String?,
    historyRows: Int,
    typing: Boolean,
    open: (String) -> Unit,
    close: () -> Unit,
    resize: (IntSize) -> Unit,
    scroll: (Int) -> Unit,
    live: () -> Unit,
    type: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    var selected by remember(defaultShell) { mutableStateOf("default") }
    var pickShell by remember { mutableStateOf(false) }
    var control by remember(active) { mutableStateOf(false) }
    var alt by remember(active) { mutableStateOf(false) }
    var extraKeys by remember(active) { mutableStateOf(false) }
    var terminal by remember { mutableStateOf<TerminalViewport?>(null) }
    val compactHeight = LocalConfiguration.current.screenHeightDp <= 480
    val frame = remember(screen) { screen?.let(TerminalFrame::read) }
    fun input(value: String) {
        val char = value.firstOrNull()
        var result = value
        if (control && char != null) {
            control = false
            val upper = char.uppercaseChar()
            if (upper in '@'..'_') {
                result = (upper.code and 31).toChar().toString() + value.drop(1)
            }
        }
        if (alt && char != null) {
            alt = false
            result = "\u001b" + result
        }
        type(result)
    }

    Column(modifier.background(TerminalColors.background)) {
        if (!active) Row(
            Modifier.fillMaxWidth().heightIn(min = 44.dp)
                .background(MaterialTheme.colorScheme.surface).padding(horizontal = 8.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
                Box {
                    TextButton(onClick = { pickShell = true }, enabled = profiles.isNotEmpty()) {
                        Text(when {
                            selected != "default" -> shellLabel(selected)
                            defaultShell.isBlank() -> "Host default"
                            else -> "Host default · ${shellLabel(defaultShell)}"
                        })
                    }
                    DropdownMenu(expanded = pickShell, onDismissRequest = { pickShell = false }) {
                        DropdownMenuItem(text = { Text("Host default") }, onClick = {
                            selected = "default"
                            pickShell = false
                        })
                        for (profile in profiles) DropdownMenuItem(text = { Text(shellLabel(profile)) }, onClick = {
                            selected = profile
                            pickShell = false
                        })
                    }
                }
                Button(onClick = { open(selected) }) { Text("Open terminal") }
        }

        Box(Modifier.weight(1f).fillMaxWidth()) {
            AndroidView(
                modifier = Modifier.fillMaxSize(),
                factory = { TerminalViewport(it, resize, scroll).also { viewport -> terminal = viewport } },
                onRelease = { it.closeKeyboard() },
                update = { it.update(active, view, frame, ::input) },
            )
            if (!active && view.isBlank()) {
                Text(
                    "Select a shell to start",
                    Modifier.align(Alignment.Center).padding(16.dp),
                    style = MaterialTheme.typography.bodyMedium,
                    color = Color(TERMINAL_MUTED),
                )
            }
        }

        if (active) {
            val arrows = if (frame?.applicationCursor == true) "\u001bO" else "\u001b["
            Column(Modifier.fillMaxWidth().background(TerminalColors.keys)) {
                HorizontalDivider(color = TerminalColors.edge)
                if (!typing) Row(
                    Modifier.fillMaxWidth().padding(start = 14.dp, end = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        shellLabel(shell.ifBlank { defaultShell }),
                        modifier = Modifier.weight(1f),
                        style = MaterialTheme.typography.labelMedium,
                        color = Color(TERMINAL_MUTED),
                    )
                    if (historyRows > 0) TerminalKey("Live") { live() }
                    SessionIconButton(SessionGlyph.Keyboard, "Show keyboard", Color(TERMINAL_FOREGROUND)) {
                        terminal?.openKeyboard()
                    }
                    Box {
                        SessionIconButton(SessionGlyph.More, "Terminal options", Color(TERMINAL_FOREGROUND)) { pickShell = true }
                        DropdownMenu(expanded = pickShell, onDismissRequest = { pickShell = false }) {
                            DropdownMenuItem(text = { Text("Close terminal") }, onClick = {
                                pickShell = false
                                close()
                            })
                        }
                    }
                }
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    TerminalKey("Esc", Modifier.weight(1f)) { input("\u001b") }
                    TerminalKey("Ctrl", Modifier.weight(1f), selected = control) { control = !control }
                    TerminalKey("Tab", Modifier.weight(1f)) { input("\t") }
                    for ((label, sequence) in terminalArrows) {
                        TerminalKey(label, Modifier.weight(1f)) { input(arrows + sequence) }
                    }
                    TerminalKey("Keys", Modifier.weight(1.2f), selected = extraKeys && !typing) {
                        if (typing) terminal?.closeKeyboard()
                        extraKeys = if (typing) true else !extraKeys
                    }
                }
                if (extraKeys && !typing) {
                    Column(Modifier.heightIn(max = if (compactHeight) 88.dp else 192.dp)
                        .verticalScroll(rememberScrollState())) {
                        HorizontalDivider(color = TerminalColors.edge)
                        Row(Modifier.fillMaxWidth()) {
                            TerminalKey("Alt", Modifier.weight(1f), selected = alt) { alt = !alt }
                            TerminalKey("Older", Modifier.weight(1f)) { scroll(10) }
                            TerminalKey("Newer", Modifier.weight(1f)) { scroll(-10) }
                            TerminalKey("Enter", Modifier.weight(1f)) { input("\r") }
                        }
                        for (row in terminalExtraKeys) {
                            Row(Modifier.fillMaxWidth()) {
                                for ((label, sequence) in row) {
                                    TerminalKey(label, Modifier.weight(1f)) { input(sequence) }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun TerminalKey(label: String, modifier: Modifier = Modifier, selected: Boolean? = null, press: () -> Unit) {
    TextButton(
        onClick = press,
        modifier = modifier.heightIn(min = 44.dp).semantics {
            if (selected != null) this.selected = selected
        },
        contentPadding = PaddingValues(horizontal = 3.dp, vertical = 6.dp),
    ) {
        Text(
            label,
            color = if (selected == true) TerminalColors.selection else Color(TERMINAL_FOREGROUND),
            maxLines = 1,
        )
    }
}

private val terminalArrows = listOf("←" to "D", "↑" to "A", "↓" to "B", "→" to "C")
private val terminalExtraKeys = listOf(
    listOf("Home" to "\u001b[H", "PgUp" to "\u001b[5~", "PgDn" to "\u001b[6~",
        "End" to "\u001b[F", "Ins" to "\u001b[2~", "Del" to "\u001b[3~"),
    listOf("|", "~", "$", "`", "{", "}").map { it to it },
    listOf("F1" to "\u001bOP", "F2" to "\u001bOQ", "F3" to "\u001bOR",
        "F4" to "\u001bOS", "F5" to "\u001b[15~", "F6" to "\u001b[17~"),
    listOf("F7" to "\u001b[18~", "F8" to "\u001b[19~", "F9" to "\u001b[20~",
        "F10" to "\u001b[21~", "F11" to "\u001b[23~", "F12" to "\u001b[24~"),
)

private fun shellLabel(id: String): String = when (id) {
    "fish" -> "Fish"
    "zsh" -> "Zsh"
    "bash" -> "Bash"
    "sh" -> "POSIX sh"
    else -> id.ifBlank { "Shell" }
}

private const val TERMINAL_BACKGROUND = 0xff11141a.toInt()
private const val TERMINAL_FOREGROUND = 0xffe6edf3.toInt()
private const val TERMINAL_MUTED = 0xff9ba8ba.toInt()
private const val TERMINAL_CURSOR = 0xff89b9ff.toInt()

internal object TerminalColors {
    val background = Color(TERMINAL_BACKGROUND)
    val keys = Color(0xff20242f)
    val edge = Color(0xff333a4a)
    val selection = Color(0xffa8b8ff)
}

private data class TerminalRun(
    val column: Int, val text: String, val foreground: Int?, val background: Int?, val flags: Int, val width: Int,
)

private data class TerminalFrame(
    val lines: List<List<TerminalRun>>, val cursor: Pair<Int, Int>?, val applicationCursor: Boolean,
) {
    fun plainText(): String = lines.joinToString("\n") { line ->
        buildString {
            var column = 0
            for (run in line) {
                repeat((run.column - column).coerceAtLeast(0)) { append(' ') }
                append(run.text)
                column = run.column + run.width
            }
        }.trimEnd()
    }.trimEnd()

    companion object {
        fun read(json: String): TerminalFrame? = runCatching {
            val data = JSONObject(json)
            val cols = data.getInt("cols").coerceIn(1, 180)
            val rows = data.getJSONArray("lines")
            val lines = List(minOf(rows.length(), 80)) { row ->
                val runs = rows.getJSONArray(row)
                buildList {
                    for (index in 0 until minOf(runs.length(), cols)) {
                        val run = runs.getJSONArray(index)
                        val col = run.getInt(0)
                        val width = run.getInt(5)
                        if (col in 0 until cols && width in 1..(cols - col)) add(TerminalRun(
                            col, run.getString(1),
                            if (run.isNull(2)) null else run.getInt(2) or 0xff000000.toInt(),
                            if (run.isNull(3)) null else run.getInt(3) or 0xff000000.toInt(),
                            run.getInt(4), width,
                        ))
                    }
                }
            }
            val cursor = data.optJSONArray("cursor")
            TerminalFrame(lines, cursor?.let { it.getInt(0) to it.getInt(1) }, data.optBoolean("application_cursor"))
        }.getOrNull()
    }
}

private class TerminalViewport(
    context: Context, private val resize: (IntSize) -> Unit, private val scroll: (Int) -> Unit,
) : View(context) {
    private val keyboard = context.getSystemService(InputMethodManager::class.java)
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.SUBPIXEL_TEXT_FLAG).apply {
        textSize = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, 13f, resources.displayMetrics)
        typeface = Typeface.MONOSPACE
    }
    private val padding = 10 * resources.displayMetrics.density
    private val cellWidth = paint.measureText("M")
    private val rowHeight = paint.fontSpacing * 1.12f
    private val baseline = -paint.ascent() + (rowHeight - paint.fontSpacing) / 2
    private val touchSlop = ViewConfiguration.get(context).scaledTouchSlop
    private var touchY = 0f
    private var dragging = false
    private var frame: TerminalFrame? = null
    private var view = ""
    private var active = false
    private var type: (String) -> Unit = {}
    private var composing = ""

    init {
        isFocusableInTouchMode = true
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_YES
        setOnClickListener { openKeyboard() }
    }

    fun update(active: Boolean, text: String, nextFrame: TerminalFrame?, type: (String) -> Unit) {
        this.type = type
        if (this.active && !active) closeKeyboard()
        this.active = active
        if (view != text || frame != nextFrame) {
            view = text
            frame = nextFrame
            invalidate()
        }
    }

    fun openKeyboard() {
        if (!active) return
        requestFocus()
        post { if (active && hasFocus()) keyboard.showSoftInput(this, InputMethodManager.SHOW_IMPLICIT) }
    }

    fun closeKeyboard() {
        composing = ""
        keyboard.hideSoftInputFromWindow(windowToken, 0)
        clearFocus()
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (!active) return super.onTouchEvent(event)
        return when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                touchY = event.y
                dragging = false
                true
            }
            MotionEvent.ACTION_MOVE -> {
                val delta = event.y - touchY
                if (dragging || kotlin.math.abs(delta) >= touchSlop) {
                    dragging = true
                    val rows = (delta / rowHeight).toInt()
                    if (rows != 0) {
                        scroll(rows)
                        touchY += rows * rowHeight
                    }
                }
                true
            }
            MotionEvent.ACTION_UP -> {
                if (!dragging) performClick()
                true
            }
            MotionEvent.ACTION_CANCEL -> true
            else -> super.onTouchEvent(event)
        }
    }

    override fun onInitializeAccessibilityNodeInfo(info: AccessibilityNodeInfo) {
        super.onInitializeAccessibilityNodeInfo(info)
        info.className = TextView::class.java.name
        info.contentDescription = "Terminal display"
        info.text = view.ifEmpty { frame?.plainText().orEmpty() }
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        resize(IntSize(
            ((w - 2 * padding) / cellWidth).toInt().coerceIn(1, 180),
            ((h - 2 * padding) / rowHeight).toInt().coerceIn(1, 80),
        ))
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        canvas.save()
        canvas.clipRect(padding, padding, (width - padding).coerceAtLeast(padding), (height - padding).coerceAtLeast(padding))
        val current = frame
        if (current == null) {
            paint.color = TERMINAL_FOREGROUND
            for ((row, line) in view.lineSequence().withIndex()) {
                canvas.drawText(line, padding, padding + row * rowHeight + baseline, paint)
            }
        } else {
            for ((row, runs) in current.lines.withIndex()) {
                val y = padding + row * rowHeight
                for (run in runs) {
                    val x = padding + run.column * cellWidth
                    val fg = run.foreground ?: TERMINAL_FOREGROUND
                    val bg = run.background ?: TERMINAL_BACKGROUND
                    val inverse = run.flags and 8 != 0
                    val background = if (inverse) fg else bg
                    if (background != TERMINAL_BACKGROUND) {
                        paint.color = background
                        canvas.drawRect(x, y, x + run.width * cellWidth, y + rowHeight, paint)
                    }
                    paint.color = if (inverse) bg else fg
                    if (run.flags and 16 != 0) paint.alpha = 160
                    paint.isFakeBoldText = run.flags and 1 != 0
                    paint.textSkewX = if (run.flags and 2 != 0) -.2f else 0f
                    paint.isUnderlineText = run.flags and 4 != 0
                    canvas.drawText(run.text, x, y + baseline, paint)
                }
            }
            current.cursor?.let { (row, col) ->
                val x = padding + col * cellWidth
                val bottom = padding + (row + 1) * rowHeight
                paint.color = TERMINAL_CURSOR
                canvas.drawRect(x, bottom - 2 * resources.displayMetrics.density, x + cellWidth, bottom, paint)
            }
        }
        paint.isFakeBoldText = false
        paint.textSkewX = 0f
        paint.isUnderlineText = false
        canvas.restore()
    }

    override fun onCheckIsTextEditor() = active

    override fun onCreateInputConnection(attrs: EditorInfo): InputConnection? {
        if (!active) return null
        attrs.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        attrs.imeOptions = EditorInfo.IME_ACTION_GO or EditorInfo.IME_FLAG_NO_FULLSCREEN or
            EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
        attrs.actionLabel = "Enter"
        attrs.actionId = EditorInfo.IME_ACTION_GO
        return object : BaseInputConnection(this, true) {
            override fun commitText(text: CharSequence, newCursorPosition: Int): Boolean {
                if (text.toString() == "\n") {
                    composing = ""
                    type("\r")
                } else {
                    replaceComposition(text.toString(), false)
                }
                return true
            }
            override fun setComposingText(text: CharSequence, newCursorPosition: Int): Boolean {
                replaceComposition(text.toString(), true)
                return true
            }
            override fun finishComposingText(): Boolean {
                composing = ""
                return true
            }
            override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
                val count = beforeLength.coerceIn(0, 128)
                type("\u007f".repeat(count) + "\u001b[3~".repeat(afterLength.coerceIn(0, 128)))
                val remaining = (composing.codePointCount(0, composing.length) - count).coerceAtLeast(0)
                composing = composing.take(composing.offsetByCodePoints(0, remaining))
                return true
            }
            override fun deleteSurroundingTextInCodePoints(beforeLength: Int, afterLength: Int): Boolean =
                deleteSurroundingText(beforeLength, afterLength)
            override fun performEditorAction(editorAction: Int): Boolean {
                if (editorAction != EditorInfo.IME_ACTION_GO && editorAction != EditorInfo.IME_NULL) return false
                composing = ""
                type("\r")
                return true
            }
            override fun sendKeyEvent(event: KeyEvent): Boolean =
                (event.action == KeyEvent.ACTION_UP && terminalKey(event) != null) ||
                    (event.action == KeyEvent.ACTION_DOWN && onKeyDown(event.keyCode, event)) ||
                    super.sendKeyEvent(event)
        }
    }

    private fun replaceComposition(value: String, composingEdit: Boolean) {
        if (!active) return
        val common = composing.commonPrefixWith(value).length
        val backspaces = composing.codePointCount(common, composing.length).coerceAtMost(128)
        type("\u007f".repeat(backspaces) + value.substring(common))
        composing = if (composingEdit) value else ""
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        if (!active) return super.onKeyDown(keyCode, event)
        val key = terminalKey(event) ?: return super.onKeyDown(keyCode, event)
        composing = ""
        type(key)
        return true
    }

    private fun terminalKey(event: KeyEvent): String? {
        val arrows = if (frame?.applicationCursor == true) "\u001bO" else "\u001b["
        return when (event.keyCode) {
            KeyEvent.KEYCODE_BACK -> null
            KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> "\r"
            KeyEvent.KEYCODE_DEL -> "\u007f"
            KeyEvent.KEYCODE_FORWARD_DEL -> "\u001b[3~"
            KeyEvent.KEYCODE_ESCAPE -> "\u001b"
            KeyEvent.KEYCODE_TAB -> if (event.isShiftPressed) "\u001b[Z" else "\t"
            KeyEvent.KEYCODE_DPAD_UP -> arrows + "A"
            KeyEvent.KEYCODE_DPAD_DOWN -> arrows + "B"
            KeyEvent.KEYCODE_DPAD_RIGHT -> arrows + "C"
            KeyEvent.KEYCODE_DPAD_LEFT -> arrows + "D"
            KeyEvent.KEYCODE_MOVE_HOME -> arrows + "H"
            KeyEvent.KEYCODE_MOVE_END -> arrows + "F"
            KeyEvent.KEYCODE_PAGE_UP -> "\u001b[5~"
            KeyEvent.KEYCODE_PAGE_DOWN -> "\u001b[6~"
            in KeyEvent.KEYCODE_F1..KeyEvent.KEYCODE_F4 ->
                "\u001bO" + ('P' + (event.keyCode - KeyEvent.KEYCODE_F1))
            in KeyEvent.KEYCODE_F5..KeyEvent.KEYCODE_F12 ->
                "\u001b[${intArrayOf(15, 17, 18, 19, 20, 21, 23, 24)[event.keyCode - KeyEvent.KEYCODE_F5]}~"
            else -> {
                val character = event.getUnicodeChar(event.metaState and KeyEvent.META_ALT_MASK.inv())
                if (character > 0) {
                    (if (event.isAltPressed) "\u001b" else "") + String(Character.toChars(character))
                } else null
            }
        }
    }
}
