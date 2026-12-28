package com.langame.lunet

import android.animation.ValueAnimator
import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.ColorFilter
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PixelFormat
import android.graphics.RadialGradient
import android.graphics.Shader
import android.graphics.drawable.Drawable
import android.view.View
import kotlin.math.hypot

private fun light(radius: Float, top: Int, bottom: Int) =
    LinearGradient(-radius * 0.4f, -radius, radius * 0.4f, radius, top, bottom, Shader.TileMode.CLAMP)

/** The key face moves inside a fixed touch area. All keys share the same light as the thumb pad. */
internal class ArcadeKey : Drawable() {
    private val ink = Paint(Paint.ANTI_ALIAS_FLAG)
    private val face = light(42f, 0xf13e3e3e.toInt(), 0xe71d1d1d.toInt())
    private val rim = light(42f, 0x65ffffff, 0x24ffffff)
    private val overlay = light(42f, 0xf5252525.toInt(), 0xf6080808.toInt())
    private val pressed = light(42f, LunetStyle.accentStrong, LunetStyle.secondary)
    var overGame = false
        set(value) {
            if (field == value) return
            field = value
            invalidateSelf()
        }
    private var down = false
    private var focused = false
    private var opacity = 255
    private val release = ValueAnimator.ofFloat(0f, 1f).apply {
        duration = HomeMotion.FAST_MS
        addUpdateListener { invalidateSelf() }
    }

    override fun isStateful() = true

    override fun onStateChange(state: IntArray): Boolean {
        val nextDown = android.R.attr.state_pressed in state
        val nextFocus = android.R.attr.state_focused in state
        if (nextDown == down && nextFocus == focused) return false
        if (nextDown) release.cancel()
        if (down && !nextDown && (callback as? View)?.isShown == true && ValueAnimator.areAnimatorsEnabled()) {
            release.start()
        }
        down = nextDown
        focused = nextFocus
        invalidateSelf()
        return true
    }

    override fun draw(canvas: Canvas) {
        val save = canvas.save()
        canvas.translate(bounds.exactCenterX(), bounds.exactCenterY())
        val scale = minOf(bounds.width(), bounds.height()) / 100f
        canvas.scale(scale, scale)
        // The release ring remains visible outside the fingertip.
        if (down || release.isStarted) {
            val t = if (down) 0f else release.animatedFraction
            ink.style = Paint.Style.STROKE
            ink.strokeWidth = 10f - 8f * t
            ink.color = LunetStyle.accent
            ink.alpha = (opacity * (1f - t) * 0.38f).toInt()
            canvas.drawCircle(0f, 0f, 44f + 4f * t, ink)
        }
        val radius = if (down) 39f else 42f
        ink.style = Paint.Style.FILL
        ink.alpha = opacity
        ink.shader = when {
            down -> pressed
            overGame -> overlay
            else -> face
        }
        canvas.drawCircle(0f, 0f, radius, ink)
        ink.style = Paint.Style.STROKE
        ink.strokeWidth = when {
            down -> 4.5f
            focused -> 3.5f
            overGame -> 2f
            else -> 1.4f
        }
        ink.shader = if (down || focused || overGame) null else rim
        ink.color = if (down || focused) LunetStyle.accentStrong else LunetStyle.foreground
        ink.alpha = if (overGame && !down && !focused) opacity / 2 else opacity
        canvas.drawCircle(0f, 0f, radius, ink)
        ink.shader = null
        canvas.restoreToCount(save)
    }

    override fun setAlpha(alpha: Int) { opacity = alpha; invalidateSelf() }
    override fun setColorFilter(filter: ColorFilter?) { ink.colorFilter = filter; invalidateSelf() }
    @Deprecated("Deprecated in Android")
    override fun getOpacity() = PixelFormat.TRANSLUCENT
}

/** Finger motion drives the cap continuously. Only accepted directions light up the rim. */
internal class ArcadeStick(context: Context, changed: (Int, Boolean) -> Unit, haptic: (View) -> Unit) :
    ControllerDirectionPad(context, changed, haptic) {
    private val ink = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
    }
    private val field = RadialGradient(0f, 0f, 100f, 0x991a1a1a.toInt(), 0xe5323232.toInt(), Shader.TileMode.CLAMP)
    private val overlay = RadialGradient(0f, 0f, 100f, 0xb5080808.toInt(), 0xf5121212.toInt(), Shader.TileMode.CLAMP)
    private val cap = light(46f, 0xff727272.toInt(), LunetStyle.border)
    private val edge = light(46f, 0xa7ffffff.toInt(), 0x42ffffff)
    private val shadow = RadialGradient(0f, 5f, 58f, 0x8d000000.toInt(), Color.TRANSPARENT, Shader.TileMode.CLAMP)
    var overGame = false
        set(value) {
            if (field == value) return
            field = value
            invalidate()
        }
    private val chevron = Path().apply {
        moveTo(-9f, -82f)
        lineTo(0f, -89f)
        lineTo(9f, -82f)
    }
    private val clockwise = intArrayOf(10, 13, 11, 12)
    private var dx = 0f
    private var dy = 0f
    private var travel = 1f
    private val recenter = ValueAnimator.ofFloat(0f, 1f).apply {
        duration = HomeMotion.FAST_MS
        interpolator = HomeMotion.EASE.interpolator()
        addUpdateListener {
            travel = 1f - it.animatedFraction
            invalidate()
        }
    }

    override fun onThumbPosition(x: Float, y: Float, touching: Boolean) {
        if (!touching) {
            if (isShown && ValueAnimator.areAnimatorsEnabled() && (dx != 0f || dy != 0f)) {
                recenter.start()
            } else {
                centerCap()
            }
            return
        }
        if (recenter.isStarted) recenter.cancel()
        // Keep the 46-unit cap inside the chevrons even at full travel.
        val scale = 32f / maxOf(0.72f, hypot(x, y))
        dx = x * scale
        dy = y * scale
        travel = 1f
        invalidate()
    }

    fun centerCap() {
        recenter.cancel()
        dx = 0f
        dy = 0f
        invalidate()
    }

    override fun onDraw(canvas: Canvas) {
        val save = canvas.save()
        canvas.translate(width / 2f, height / 2f)
        val radius = width * 0.435f
        canvas.scale(radius / 100f, radius / 100f)
        ink.color = Color.WHITE
        ink.style = Paint.Style.FILL
        ink.shader = if (overGame) overlay else field
        canvas.drawCircle(0f, 0f, 100f, ink)
        drawCap(canvas)
        ink.style = Paint.Style.STROKE
        for (index in clockwise) {
            val active = index in directions
            ink.color = when {
                active -> LunetStyle.accentStrong
                overGame -> LunetStyle.secondary
                else -> LunetStyle.muted
            }
            ink.strokeWidth = 3.6f
            canvas.drawPath(chevron, ink)
            ink.strokeWidth = if (active) 5f else 1.8f
            if (!active) ink.color = if (overGame) 0x8bf3f3f3.toInt() else 0x48f3f3f3
            canvas.drawArc(-100f, -100f, 100f, 100f, -122f, 64f, false, ink)
            canvas.rotate(90f)
        }
        canvas.restoreToCount(save)
    }

    private fun drawCap(canvas: Canvas) {
        val save = canvas.save()
        canvas.translate(dx * travel, dy * travel)
        ink.style = Paint.Style.FILL
        ink.shader = shadow
        canvas.drawCircle(0f, 5f, 58f, ink)
        ink.shader = cap
        canvas.drawCircle(0f, 0f, 46f, ink)
        ink.style = Paint.Style.STROKE
        val neutral = directions.isEmpty()
        ink.strokeWidth = if (neutral) 2f else 3f
        ink.shader = if (neutral) edge else null
        ink.color = if (neutral) Color.WHITE else LunetStyle.accentStrong
        canvas.drawCircle(0f, 0f, 46f, ink)
        ink.shader = null
        ink.style = Paint.Style.FILL
        ink.color = if (neutral) LunetStyle.secondary else LunetStyle.accentStrong
        for (row in -1..1) for (col in -1..1) {
            canvas.drawCircle(col * 10f, row * 10f, 2.2f, ink)
        }
        canvas.restoreToCount(save)
    }
}
