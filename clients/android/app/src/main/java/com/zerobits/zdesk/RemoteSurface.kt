package com.zerobits.zdesk

import android.content.Context
import android.util.Log
import android.view.GestureDetector
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.ViewConfiguration
import android.widget.FrameLayout
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.roundToInt

internal class RemoteSurface(
    context: Context,
    private val decoder: SurfaceDecoder,
    private val handle: Long,
    private val width: Int,
    private val height: Int,
    onRendered: (String, VideoPlayback) -> Unit,
    onError: (String) -> Unit,
    private val releaseShortcutModifiers: () -> Unit,
) : FrameLayout(context) {
    private val surface = SurfaceView(context)
    var trackpad = false
    var sensitivity = 1.25f
    var control = false
    private var zoom = 1f
    private var lastX = 0f
    private var lastY = 0f
    private var downX = 0f
    private var downY = 0f
    private var focusX = 0f
    private var focusY = 0f
    private var lastMotion = 0L
    private var dragging = false
    private var multiTouch = false
    private val contacts = RemoteTouchContacts()
    private var didMove = false
    private var fractionalX = 0f
    private var fractionalY = 0f
    private val gestureSlop = ViewConfiguration.get(context).scaledTouchSlop.toFloat()
    private val scrollStep = 24f * resources.displayMetrics.density
    private var pairGesture = PairGesture.Pending
    private var pairSpan = 0f
    private var wheelX = 0f
    private var wheelY = 0f

    private enum class PairGesture { Pending, Scroll, Pinch }

    private val gestureDetector = GestureDetector(context, object : GestureDetector.SimpleOnGestureListener() {
        override fun onDown(event: MotionEvent) = true

        override fun onLongPress(event: MotionEvent) {
            if (trackpad && !didMove && !multiTouch) {
                send(LEFT, 1)
                dragging = true
            }
        }
    })

    init {
        addView(surface, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        surface.holder.addCallback(object : SurfaceHolder.Callback {
            override fun surfaceCreated(holder: SurfaceHolder) = decoder.attach(holder.surface, handle, width, height, onRendered, onError)
            override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) = Unit
            override fun surfaceDestroyed(holder: SurfaceHolder) = decoder.detach()
        })
        isFocusableInTouchMode = true
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_YES
        contentDescription = "Remote desktop"
    }

    fun resetViewport() {
        zoom = 1f
        constrainViewport()
    }

    private fun constrainViewport() {
        val x = widthPx() * (zoom - 1f) / 2f
        val y = heightPx() * (zoom - 1f) / 2f
        surface.translationX = surface.translationX.coerceIn(-x, x)
        surface.translationY = surface.translationY.coerceIn(-y, y)
        surface.scaleX = zoom
        surface.scaleY = zoom
    }

    private fun widthPx() = super.getWidth().coerceAtLeast(1)
    private fun heightPx() = super.getHeight().coerceAtLeast(1)
    private fun send(kind: Int, a: Int = 0, b: Int = 0) {
        if (control) NativeCore.input(handle, kind, a, b)
    }

    private fun absolute(event: MotionEvent) {
        absolute(event.x, event.y)
    }

    private fun absolute(x: Float, y: Float) {
        val px = ((x - widthPx() / 2f - surface.translationX) / zoom + widthPx() / 2f) / widthPx()
        val py = ((y - heightPx() / 2f - surface.translationY) / zoom + heightPx() / 2f) / heightPx()
        send(ABSOLUTE, (px.coerceIn(0f, 1f) * 65535).roundToInt(), (py.coerceIn(0f, 1f) * 65535).roundToInt())
    }

    private fun pairMotion(event: MotionEvent) {
        val x = (event.getX(0) + event.getX(1)) / 2f
        val y = (event.getY(0) + event.getY(1)) / 2f
        val span = hypot(event.getX(0) - event.getX(1), event.getY(0) - event.getY(1))
        if (pairSpan == 0f || event.actionMasked == MotionEvent.ACTION_POINTER_DOWN) {
            focusX = x
            focusY = y
            pairSpan = span
            pairGesture = PairGesture.Pending
            return
        }
        if (event.actionMasked != MotionEvent.ACTION_MOVE) return

        val dx = x - focusX
        val dy = y - focusY
        if (pairGesture == PairGesture.Pending) {
            val translation = hypot(dx, dy)
            val changeInSpan = abs(span - pairSpan)
            pairGesture = when {
                changeInSpan > gestureSlop && changeInSpan > translation -> PairGesture.Pinch
                translation > gestureSlop -> PairGesture.Scroll
                else -> return
            }
            if (pairGesture == PairGesture.Scroll && control) {
                releaseShortcutModifiers()
                if (!trackpad) absolute(x, y)
            }
        }
        if (pairGesture == PairGesture.Pinch) {
            val before = zoom
            zoom = (zoom * (span / pairSpan)).coerceIn(1f, 4f)
            val ratio = zoom / before
            val cx = widthPx() / 2f
            val cy = heightPx() / 2f
            surface.translationX = x - cx - (focusX - cx - surface.translationX) * ratio
            surface.translationY = y - cy - (focusY - cy - surface.translationY) * ratio
            constrainViewport()
        } else {
            wheelX = (wheelX - dx / scrollStep).coerceIn(-8f, 8f)
            wheelY = (wheelY - dy / scrollStep).coerceIn(-8f, 8f)
            val horizontal = wheelX.toInt()
            val vertical = wheelY.toInt()
            if (horizontal != 0 || vertical != 0) {
                send(SCROLL, horizontal, vertical)
                wheelX -= horizontal
                wheelY -= vertical
            }
        }
        focusX = x
        focusY = y
        pairSpan = span
    }

    private fun releaseDrag() {
        if (dragging) send(LEFT, 0)
        dragging = false
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (event.isFromSource(android.view.InputDevice.SOURCE_MOUSE)) {
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP, MotionEvent.ACTION_MOVE -> absolute(event)
                MotionEvent.ACTION_CANCEL -> send(RELEASE)
            }
            return true
        }
        if (event.actionMasked == MotionEvent.ACTION_DOWN) contacts.reset()
        val previouslyCanceled = contacts.canceled
        val trackPair = contacts.canMovePair(
            event.pointerCount,
            event.actionMasked == MotionEvent.ACTION_POINTER_DOWN,
            event.eventTime,
        )
        if (!previouslyCanceled && contacts.canceled) {
            releaseShortcutModifiers()
            if (BuildConfig.DEBUG) Log.i("ZDesk", "Touch gesture with more than two fingers canceled")
        }
        if (event.pointerCount > 1) {
            releaseDrag()
            multiTouch = true
            if (event.pointerCount == 2 && !contacts.canceled &&
                (event.actionMasked != MotionEvent.ACTION_MOVE || trackPair)
            ) pairMotion(event)
            if (event.actionMasked == MotionEvent.ACTION_POINTER_UP || event.pointerCount > 2) {
                pairSpan = 0f
            }
        }
        gestureDetector.onTouchEvent(event)
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                multiTouch = false
                didMove = false
                pairSpan = 0f
                wheelX = 0f
                wheelY = 0f
                lastX = event.x
                lastY = event.y
                downX = event.x
                downY = event.y
                fractionalX = 0f
                fractionalY = 0f
                if (!trackpad) {
                    absolute(event)
                }
            }
            MotionEvent.ACTION_MOVE -> if (!multiTouch && event.eventTime - lastMotion >= 8) {
                lastMotion = event.eventTime
                val dx = event.x - lastX
                val dy = event.y - lastY
                if (abs(dx) + abs(dy) > 2f) didMove = true
                if (trackpad) {
                    fractionalX += dx * sensitivity
                    fractionalY += dy * sensitivity
                    val x = fractionalX.toInt().coerceIn(-2048, 2048)
                    val y = fractionalY.toInt().coerceIn(-2048, 2048)
                    fractionalX -= x
                    fractionalY -= y
                    if (x != 0 || y != 0) send(RELATIVE, x, y)
                } else {
                    if (!dragging && hypot(event.x - downX, event.y - downY) >= gestureSlop) {
                        send(LEFT, 1)
                        dragging = true
                    }
                    if (dragging) absolute(event)
                }
                lastX = event.x
                lastY = event.y
            }
            MotionEvent.ACTION_UP -> {
                if (!multiTouch && !dragging && (!trackpad || !didMove)) {
                    if (!trackpad) absolute(event)
                    send(LEFT, 1)
                    send(LEFT, 0)
                    performClick()
                }
                releaseDrag()
            }
            MotionEvent.ACTION_CANCEL -> {
                releaseDrag()
                releaseShortcutModifiers()
            }
        }
        return true
    }

    override fun performClick(): Boolean {
        super.performClick()
        return true
    }

    override fun onGenericMotionEvent(event: MotionEvent): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_HOVER_MOVE -> absolute(event)
            MotionEvent.ACTION_SCROLL -> send(
                SCROLL,
                event.getAxisValue(MotionEvent.AXIS_HSCROLL).roundToInt().coerceIn(-8, 8),
                -event.getAxisValue(MotionEvent.AXIS_VSCROLL).roundToInt().coerceIn(-8, 8),
            )
            MotionEvent.ACTION_BUTTON_PRESS, MotionEvent.ACTION_BUTTON_RELEASE -> {
                absolute(event)
                val button = when (event.actionButton) {
                    MotionEvent.BUTTON_PRIMARY -> LEFT
                    MotionEvent.BUTTON_SECONDARY -> RIGHT
                    MotionEvent.BUTTON_TERTIARY -> MIDDLE
                    else -> return super.onGenericMotionEvent(event)
                }
                send(button, if (event.actionMasked == MotionEvent.ACTION_BUTTON_PRESS) 1 else 0)
            }
            else -> return super.onGenericMotionEvent(event)
        }
        return true
    }
}
