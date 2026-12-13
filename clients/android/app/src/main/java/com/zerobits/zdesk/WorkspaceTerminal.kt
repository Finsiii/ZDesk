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
import org.json.JSONArray
import org.json.JSONObject
import kotlin.math.abs

@Composable
internal fun WorkspaceTerminal(
    active: Boolean,
    opening: Boolean,
    shell: String,
    view: String,
    firstRow: Int,
    screen: JSONObject?,
    historyRows: Int,
    archive: TerminalArchive?,
    alternateScreen: Boolean,
    typing: Boolean,
    open: () -> Unit,
    close: () -> Unit,
    resize: (IntSize) -> Unit,
    scroll: (Int, Int, Int) -> Unit,
    live: () -> Unit,
    type: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    var optionsOpen by remember(active) { mutableStateOf(false) }
    var control by remember(active) { mutableStateOf(false) }
    var alt by remember(active) { mutableStateOf(false) }
    var extraKeys by remember(active) { mutableStateOf(false) }
    var terminal by remember { mutableStateOf<TerminalViewport?>(null) }
    var readingHistory by remember(active) { mutableStateOf(false) }
    val compactHeight = LocalConfiguration.current.screenHeightDp <= 480
    val frame = remember(screen) { screen?.let(TerminalFrame::read) }
    fun input(value: String) {
        terminal?.returnToLive()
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
        Box(Modifier.weight(1f).fillMaxWidth()) {
            AndroidView(
                modifier = Modifier.fillMaxSize(),
                factory = {
                    TerminalViewport(it, resize, scroll) { readingHistory = it }.also { viewport -> terminal = viewport }
                },
                onRelease = {
                    it.returnToLive()
                    it.closeKeyboard()
                },
                update = { it.update(active, view, firstRow, frame, archive, alternateScreen, ::input) },
            )
            if (opening) {
                Text(
                    "Opening terminal…",
                    Modifier.align(Alignment.Center).padding(16.dp),
                    style = MaterialTheme.typography.bodyMedium,
                    color = Color(TERMINAL_MUTED),
                )
            }
        }

        if (!active && !opening) {
            Button(onClick = open, modifier = Modifier.align(Alignment.CenterHorizontally).padding(12.dp)) {
                Text("New terminal")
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
                        shellLabel(shell),
                        modifier = Modifier.weight(1f),
                        style = MaterialTheme.typography.labelMedium,
                        color = Color(TERMINAL_MUTED),
                    )
                    if (readingHistory || historyRows > 0) TerminalKey("Live") {
                        terminal?.returnToLive()
                        live()
                    }
                    SessionIconButton(SessionGlyph.Keyboard, "Show keyboard", Color(TERMINAL_FOREGROUND)) {
                        terminal?.openKeyboard()
                    }
                    Box {
                        SessionIconButton(SessionGlyph.More, "Terminal options", Color(TERMINAL_FOREGROUND)) { optionsOpen = true }
                        DropdownMenu(expanded = optionsOpen, onDismissRequest = { optionsOpen = false }) {
                            DropdownMenuItem(text = { Text("Close terminal") }, onClick = {
                                optionsOpen = false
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
                            TerminalKey("Older", Modifier.weight(1f)) { terminal?.scrollRows(1) }
                            TerminalKey("Newer", Modifier.weight(1f)) { terminal?.scrollRows(-1) }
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
    "zsh" -> "Zsh"
    "bash" -> "Bash"
    "sh" -> "POSIX sh"
    else -> id.ifBlank { "Shell" }
}

private const val TERMINAL_BACKGROUND = 0xff111111.toInt()
private const val TERMINAL_FOREGROUND = 0xffeeeeee.toInt()
private const val TERMINAL_MUTED = 0xffababab.toInt()
private const val TERMINAL_CURSOR = 0xfff5f5f5.toInt()

internal object TerminalColors {
    val background = Color(TERMINAL_BACKGROUND)
    val keys = Color(0xff222222)
    val edge = Color(0xff383838)
    val selection = Color(0xfff5f5f5)
}

internal data class TerminalRun(
    val column: Int, val text: String, val foreground: Int?, val background: Int?, val flags: Int, val width: Int,
)

internal data class TerminalHistoryLine(val runs: List<TerminalRun>, val plain: String? = null) {
    fun text() = plain ?: plainRuns(runs)

    companion object {
        fun read(value: Any): TerminalHistoryLine? = when (value) {
            is JSONArray -> runCatching { TerminalHistoryLine(readRuns(value, 180)) }.getOrNull()
            is String -> TerminalHistoryLine(emptyList(), value)
            else -> null
        }
    }
}

private fun readRuns(runs: JSONArray, cols: Int) = buildList {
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

private fun plainRuns(line: List<TerminalRun>) = buildString {
    var column = 0
    for (run in line) {
        repeat((run.column - column).coerceAtLeast(0)) { append(' ') }
        append(run.text)
        column = run.column + run.width
    }
}.trimEnd()

private data class TerminalFrame(
    val lines: List<List<TerminalRun>>, val cursor: Pair<Int, Int>?, val applicationCursor: Boolean,
) {
    fun plainText(): String = lines.joinToString("\n", transform = ::plainRuns).trimEnd()

    companion object {
        fun read(data: JSONObject): TerminalFrame? = runCatching {
            val cols = data.getInt("cols").coerceIn(1, 180)
            val rows = data.getJSONArray("lines")
            val lines = List(minOf(rows.length(), 80)) { row ->
                readRuns(rows.getJSONArray(row), cols)
            }
            val cursor = data.optJSONArray("cursor")
            TerminalFrame(lines, cursor?.let { it.getInt(0) to it.getInt(1) }, data.optBoolean("application_cursor"))
        }.getOrNull()
    }
}

private class TerminalViewport(
    context: Context, private val resize: (IntSize) -> Unit, private val scroll: (Int, Int, Int) -> Unit,
    private val historyChanged: (Boolean) -> Unit,
) : View(context) {
    private data class TerminalPage(val archive: TerminalArchive, val frame: TerminalFrame?, val text: String, val firstRow: Int)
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
    private var firstRow = 0
    private var archive: TerminalArchive? = null
    private var pinned: TerminalPage? = null
    private var historyOffsetRows = 0
    private var alternateScreen = false
    private var active = false
    private var type: (String) -> Unit = {}
    private var composing = ""

    init {
        isFocusableInTouchMode = true
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_YES
        setOnClickListener { openKeyboard() }
    }

    fun update(
        active: Boolean, text: String, firstRow: Int, nextFrame: TerminalFrame?,
        archive: TerminalArchive?, alternateScreen: Boolean, type: (String) -> Unit,
    ) {
        this.type = type
        this.alternateScreen = alternateScreen
        this.archive = archive
        val page = pinned
        if (!active || alternateScreen) {
            returnToLive()
        } else if (archive != null && page != null && archive.epoch == page.archive.epoch &&
            archive.end == page.archive.end && archive.rows.size > page.archive.rows.size
        ) {
            pinned = page.copy(archive = archive)
            invalidate()
        }
        if (this.active && !active) closeKeyboard()
        this.active = active
        if (view != text || frame != nextFrame || this.firstRow != firstRow) {
            view = text
            frame = nextFrame
            this.firstRow = firstRow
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

    fun returnToLive() {
        if (historyOffsetRows != 0) {
            historyOffsetRows = 0
            pinned = null
            historyChanged(false)
            invalidate()
        }
    }

    fun scrollRows(rows: Int, x: Float = width / 2f, y: Float = height / 2f) {
        if (archive == null || alternateScreen) {
            scroll(rows, ((x - padding) / cellWidth).toInt() + 1, ((y - padding) / rowHeight).toInt() + 1)
        } else {
            moveHistory(historyOffsetRows + rows)
        }
    }

    private fun moveHistory(offset: Int) {
        val page = pinned ?: archive?.takeIf { it.rows.isNotEmpty() }?.let {
            TerminalPage(it, frame, view, firstRow)
        } ?: return
        val next = offset.coerceIn(0, page.archive.rows.size)
        if (next == historyOffsetRows) return
        val wasReading = historyOffsetRows != 0
        historyOffsetRows = next
        val reading = next != 0
        pinned = page.takeIf { reading }
        if (reading != wasReading) historyChanged(reading)
        postInvalidateOnAnimation()
    }

    private fun dragTo(x: Float, y: Float) {
        val delta = y - touchY
        if (!dragging && abs(delta) < touchSlop) return
        dragging = true
        val rows = (delta / rowHeight).toInt()
        if (rows == 0) return
        scrollRows(rows, x, y)
        touchY += rows * rowHeight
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
                dragTo(event.x, event.y)
                true
            }
            MotionEvent.ACTION_UP -> {
                dragTo(event.x, event.y)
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
        val page = pinned
        info.text = if (page == null) {
            view.ifEmpty { frame?.plainText().orEmpty() }
        } else {
            val visibleRows = ((height - 2 * padding) / rowHeight).toInt().coerceAtLeast(1)
            val first = (page.archive.rows.size - historyOffsetRows)
                .coerceIn(0, page.archive.rows.size)
            val combined = page.archive.rows.asSequence().drop(first).map(TerminalHistoryLine::text) +
                page.text.ifEmpty { page.frame?.plainText().orEmpty() }.lineSequence()
            combined.take(visibleRows).joinToString("\n")
        }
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
        val page = pinned
        val historyOffset = historyOffsetRows * rowHeight
        val current = if (page == null) frame else page.frame
        if (page != null) {
            val lines = page.archive.rows
            val first = (lines.size - historyOffsetRows).coerceAtLeast(0)
            for (index in first until lines.size) {
                val y = padding + (index - lines.size) * rowHeight + historyOffset
                if (y >= height - padding) break
                val line = lines[index]
                val text = line.plain
                if (text == null) drawRuns(canvas, line.runs, y)
                else drawText(canvas, text, y)
            }
        }
        if (current == null) {
            val text = page?.text ?: view
            for ((row, line) in text.lineSequence().withIndex()) {
                val y = padding + ((page?.firstRow ?: firstRow) + row) * rowHeight + historyOffset
                if (y >= height - padding) break
                drawText(canvas, line, y)
            }
        } else {
            for ((row, runs) in current.lines.withIndex()) {
                val y = padding + row * rowHeight + historyOffset
                if (y >= height - padding) break
                drawRuns(canvas, runs, y)
            }
            current.cursor?.takeIf { page == null }?.let { (row, col) ->
                val x = padding + col * cellWidth
                val bottom = padding + (row + 1) * rowHeight
                paint.color = TERMINAL_CURSOR
                canvas.drawRect(x, bottom - 2 * resources.displayMetrics.density, x + cellWidth, bottom, paint)
            }
        }
        canvas.restore()
    }

    private fun drawText(canvas: Canvas, text: String, y: Float) {
        paint.color = TERMINAL_FOREGROUND
        canvas.drawText(text, padding, y + baseline, paint)
    }

    private fun drawRuns(canvas: Canvas, runs: List<TerminalRun>, y: Float) {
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
        paint.isFakeBoldText = false
        paint.textSkewX = 0f
        paint.isUnderlineText = false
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
