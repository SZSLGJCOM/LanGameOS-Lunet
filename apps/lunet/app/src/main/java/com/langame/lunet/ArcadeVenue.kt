package com.langame.lunet

import android.content.Context
import android.graphics.Canvas
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RadialGradient
import android.graphics.Shader
import android.graphics.Typeface
import android.view.Gravity
import android.view.View
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams as Row

/** One vanishing point for the overhead light rails, back wall, and tiled floor. */
internal class ArcadeVenue(context: Context, private val sign: Boolean = true) : FrameLayout(context) {
    private val ink = Paint(Paint.ANTI_ALIAS_FLAG)
    private val wall = LinearGradient(0f, 0f, 0f, 400f,
        intArrayOf(LunetStyle.background, 0xff191919.toInt(), 0xff2c2c2c.toInt(), LunetStyle.panel,
            0xff242424.toInt(), LunetStyle.background),
        floatArrayOf(0f, .19f, .44f, .66f, .675f, 1f), Shader.TileMode.CLAMP)
    private val haze = RadialGradient(0f, 206f, 262f, 0x1affffff, 0x00ffffff, Shader.TileMode.CLAMP)
    private val banner = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textAlign = Paint.Align.CENTER
        typeface = Typeface.create("sans-serif-black", Typeface.NORMAL)
        textSize = 26f
        letterSpacing = .08f
        textSkewX = -.18f
        strokeJoin = Paint.Join.ROUND
    }
    val content = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        isBaselineAligned = false
    }

    init {
        setWillNotDraw(false)
        addView(content, LayoutParams(-1, -1))
        setOnApplyWindowInsetsListener { _, insets ->
            val safe = insets.gamepadInsets()
            val gutter = dp(if (resources.configuration.screenWidthDp < 690) 14 else 24)
            content.setPadding(gutter + safe.left, dp(5) + safe.top,
                gutter + safe.right, maxOf(dp(10), safe.bottom))
            insets
        }
    }

    private fun color(argb: Long) = ink.apply { color = argb.toInt() }

    private fun Canvas.tube(x: Float, y: Float, ex: Float, ey: Float, tint: Int, size: Float) {
        ink.color = tint
        for (pass in 0..2) {
            ink.alpha = when (pass) { 0 -> 12; 1 -> 42; else -> 220 }
            ink.strokeWidth = when (pass) { 0 -> size * 7; 1 -> size * 3; else -> size }
            drawLine(x, y, ex, ey, ink)
        }
    }

    override fun onDraw(canvas: Canvas) = with(canvas) {
        if (height == 0 || width == 0) return@with
        save()
        val scale = this@ArcadeVenue.height / 400f
        val edge = this@ArcadeVenue.width / (2 * scale)
        translate(this@ArcadeVenue.width * .5f, 0f)
        scale(scale, scale)
        ink.alpha = 255
        ink.shader = wall
        drawRect(-edge, 0f, edge, 400f, ink)
        ink.shader = haze
        drawRect(-edge, 0f, edge, 298f, ink)
        ink.shader = null
        // Keep the wall lighting dimmer than the selected cabinet's rails.
        val rail = 0xff686868.toInt()
        for (side in 0..1) {
            save()
            if (side == 0) scale(-1f, 1f)
            for (i in 0..8) {
                ink.strokeWidth = 4f
                drawLine(i * 130f, 0f, i * 55f, 112f, color(0x99080808))
            }
            drawRect(0f, 90f, edge, 108f, color(0xff101010))
            drawRect(0f, 96f, edge, 99f, color(0xff383838))
            for (i in 0..(edge / 64).toInt()) {
                val x = i * 64f
                drawRect(x, 106f, x + 4, 266f, color(0x66080808))
                drawRect(x + 4, 106f, x + 5, 266f, color(0x22ffffff))
                for (j in 0..3) {
                    val y = 110f + 32 * j
                    drawRect(x + 6, y, x + 64, y + 2, color(0x33080808))
                }
                if (i % 3 == 1) {
                    drawRect(x - 7, 103f, x + 12, 260f, color(0xff141414))
                    tube(x + 2, 106f, x + 2, 225f, rail, 3.5f)
                }
            }
            tube(0f, 90f, edge, 90f, rail, 2.6f)
            tube(0f, 254f, edge, 254f, rail, 2.5f)
            // Perspective light banks and overhead joists.
            for (i in 1..3) {
                val x = 129f * i
                tube(x, 51f, x * .76f, 80f, if (i == 2) LunetStyle.muted else rail, 3.3f)
                tube(x + 12, 51f, x * .76f + 9, 80f, rail, 1.5f)
            }
            // Recessed speaker towers with perforated grilles.
            val column = edge - 74f
            drawRect(column, 105f, edge, 266f, color(0xff101010))
            drawRect(column + 5, 110f, edge - 5, 257f, color(0xff1d1d1d))
            for (speaker in 0..1) {
                val y = 149f + speaker * 69
                drawCircle(column + 37, y, 29f, color(0xff080808))
                drawCircle(column + 37, y, 25f, color(0xff3b3b3b))
                drawCircle(column + 37, y, 22f, color(0xff181818))
                drawCircle(column + 37, y, 10f, color(0xff101010))
                drawCircle(column + 37, y - 2, 7f, color(0xff383838))
            }
            tube(column + 1, 110f, column + 1, 255f, rail, 2.5f)
            restore()
        }
        // Glazed diamond tiles and a shadow below the controls.
        for (i in 0..7) {
            val y = 270f + 2.8f * i * i
            ink.strokeWidth = 1f
            drawLine(-edge, y, edge, y, color(0x1bffffff))
        }
        for (i in -18..18) {
            drawLine(i * 44f, 269f, i * 118f, 400f, color(0x1bffffff))
        }
        drawRect(-edge, 330f, edge, 400f, color(0x99080808))
        drawRect(-edge, 0f, edge, 48f, color(0x77080808))
        if (sign && resources.configuration.screenWidthDp >= 760 && edge > 316f && resources.configuration.fontScale < 1.3f) {
            val y = 35f
            for (i in 0..2) {
                tube(-105f + 6*i, y - 15f + i * 6, -69f, y - 15f + i * 6, LunetStyle.secondary, 2.4f)
                tube(70f, y - 15f + i * 6, 106f - 6*i, y - 15f + i * 6, LunetStyle.secondary, 2.4f)
            }
            banner.style = Paint.Style.STROKE
            banner.color = LunetStyle.accentSoft
            banner.strokeWidth = 9f
            drawText("ARCADE", 0f, y, banner)
            banner.color = 0xff686868.toInt()
            banner.strokeWidth = 3.5f
            drawText("ARCADE", 0f, y, banner)
            banner.style = Paint.Style.FILL
            banner.color = LunetStyle.foreground
            drawText("ARCADE", 0f, y, banner)
        }
        restore()
    }
}

internal fun LinearLayout.arcadeHeader(title: String, back: String, leave: () -> Unit): LinearLayout {
    val c = context
    val bar = LinearLayout(c).apply {
        gravity = Gravity.CENTER_VERTICAL
        addView(LunetStyle.icon(c, R.drawable.ic_back, back, leave), Row(dp(48), dp(48)))
        addView(LunetStyle.text(c, title, 20f).apply {
            isAccessibilityHeading = true
            typeface = Typeface.create(Typeface.DEFAULT, 750, false)
            setSingleLine()
            ellipsize = android.text.TextUtils.TruncateAt.END
        }, Row(0, -2, 1f).apply { marginStart = dp(12) })
    }
    addView(bar, Row(-1, -2))
    return bar
}

/** The selected screen displays the synchronized countdown, leaving the seat labels still. */
internal class ArcadeVersus(context: Context) : View(context) {
    private val ink = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        typeface = Typeface.create("sans-serif-black", Typeface.NORMAL)
        textAlign = Paint.Align.CENTER
        textSkewX = -.17f
        strokeJoin = Paint.Join.ROUND
    }
    private val bolt = Path().apply {
        moveTo(68f, 0f); lineTo(41f, 39f); lineTo(54f, 39f); lineTo(28f, 100f)
        lineTo(71f, 49f); lineTo(57f, 49f); lineTo(82f, 0f); close()
    }
    private val chrome = LinearGradient(0f, 29f, 0f, 68f,
        intArrayOf(0xffffffff.toInt(), LunetStyle.accent, LunetStyle.muted), null, Shader.TileMode.CLAMP)
    var countdown = 0
        set(value) {
            if (field == value) return
            field = value
            invalidate()
            if (value > 0 && isLaidOut && android.animation.ValueAnimator.areAnimatorsEnabled()) {
                scaleX = 1.18f
                scaleY = 1.18f
                animate().scaleX(1f).scaleY(1f).setDuration(220).start()
            }
        }
    init { importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO }

    override fun onDraw(canvas: Canvas) {
        val k = minOf(width, height) / 100f
        canvas.translate((width - k*100)/2, (height - k*100)/2)
        canvas.scale(k, k)
        ink.color = 0xff858585.toInt()
        canvas.drawPath(bolt, ink)
        val text = if (countdown == 0) "VS" else countdown.toString()
        ink.textSize = if (countdown == 0) 54f else 68f
        ink.style = Paint.Style.STROKE
        ink.strokeWidth = 7f
        ink.color = LunetStyle.background
        canvas.drawText(text, 47f, 70f, ink)
        ink.style = Paint.Style.FILL
        ink.color = 0xff585858.toInt()
        canvas.drawText(text, 47f, 70f, ink)
        ink.shader = chrome
        canvas.drawText(text, 47f, 67f, ink)
        ink.shader = null
    }
}
