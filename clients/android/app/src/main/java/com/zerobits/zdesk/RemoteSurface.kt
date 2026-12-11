package com.zerobits.zdesk

import android.content.Context
import android.view.GestureDetector
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.widget.FrameLayout
import kotlin.math.abs
import kotlin.math.roundToInt

internal class RemoteSurface(
    context: Context,
    private val decoder: SurfaceDecoder,
    private val handle: Long,
    private val width: Int,
    private val height: Int,
    onRendered: (String, Long) -> Unit,
    onError: (String) -> Unit,
) : FrameLayout(context) {
    private val surface = SurfaceView(context)
    var trackpad = false
    var sensitivity = 1.25f
    var control = false
    private var zoom = 1f
    private var lastX = 0f
    private var lastY = 0f
    private var focusX = 0f
    private var focusY = 0f
    private var lastMotion = 0L
    private var dragging = false
    private var multiTouch = false
    private var didMove = false
    private var fractionalX = 0f
    private var fractionalY = 0f

    private val scaleDetector = ScaleGestureDetector(context, object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
        override fun onScaleBegin(detector: ScaleGestureDetector): Boolean {
            focusX = detector.focusX
            focusY = detector.focusY
            return true
        }

        override fun onScale(detector: ScaleGestureDetector): Boolean {
            val before = zoom
            zoom = (zoom * detector.scaleFactor).coerceIn(1f, 4f)
            val ratio = zoom / before
            val cx = widthPx() / 2f
            val cy = heightPx() / 2f
            surface.translationX = detector.focusX - cx - (focusX - cx - surface.translationX) * ratio
            surface.translationY = detector.focusY - cy - (focusY - cy - surface.translationY) * ratio
            focusX = detector.focusX
            focusY = detector.focusY
            constrainViewport()
            return true
        }
    })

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
        val px = ((event.x - widthPx() / 2f - surface.translationX) / zoom + widthPx() / 2f) / widthPx()
        val py = ((event.y - heightPx() / 2f - surface.translationY) / zoom + heightPx() / 2f) / heightPx()
        send(ABSOLUTE, (px.coerceIn(0f, 1f) * 65535).roundToInt(), (py.coerceIn(0f, 1f) * 65535).roundToInt())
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
        if (event.pointerCount > 1) {
            releaseDrag()
            multiTouch = true
        }
        scaleDetector.onTouchEvent(event)
        gestureDetector.onTouchEvent(event)
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                multiTouch = false
                didMove = false
                lastX = event.x
                lastY = event.y
                fractionalX = 0f
                fractionalY = 0f
                if (!trackpad) {
                    absolute(event)
                    send(LEFT, 1)
                    dragging = true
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
                    absolute(event)
                }
                lastX = event.x
                lastY = event.y
            }
            MotionEvent.ACTION_UP -> {
                if (trackpad && !didMove && !multiTouch && !dragging) {
                    send(LEFT, 1)
                    send(LEFT, 0)
                    performClick()
                }
                releaseDrag()
            }
            MotionEvent.ACTION_CANCEL -> {
                releaseDrag()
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
