package com.langame.lunet

import android.graphics.Canvas
import android.graphics.Color
import android.graphics.ColorFilter
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PixelFormat
import android.graphics.Shader
import android.graphics.drawable.Drawable

/** Offline artwork for titles without a poster. The title is a native view above the dark foreground. */
internal class CoverDrawable(key: String) : Drawable() {
    private val seed = key.hashCode() * 0x9e3779b9.toInt()
    private val colors = palettes[(seed ushr 13) % palettes.size]
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val path = Path()
    private val scene = seed ushr 30
    private var opacity = 255

    override fun draw(canvas: Canvas) {
        val b = bounds
        if (b.isEmpty) return
        val scale = b.height() / 150f
        val width = b.width() / scale
        val saved = if (opacity == 255) canvas.save() else canvas.saveLayerAlpha(b.left.toFloat(), b.top.toFloat(),
            b.right.toFloat(), b.bottom.toFloat(), opacity)
        canvas.clipRect(b)
        canvas.translate(b.left.toFloat(), b.top.toFloat())
        canvas.scale(scale, scale)
        if (seed and 1 == 1) canvas.scale(-1f, 1f, width / 2f, 0f)
        paint.color = Color.WHITE
        paint.shader = colors.sky
        canvas.drawRect(0f, 0f, width, 150f, paint)
        paint.shader = null
        val anchor = if (scene == 3) 0.36f else 0.55f
        val x = width * (anchor + (seed ushr 5) % 13 / 100f)
        val y = (if (scene == 3) 56f else 37f) + (seed ushr 19) % 10
        val r = (if (scene == 0) 12f else 22f) + (seed ushr 2) % 6
        paint.color = 0x24ffffff
        canvas.drawCircle(x, y, r + 5, paint)
        paint.color = colors.light
        canvas.drawCircle(x, y, r, paint)
        when (scene) {
            0 -> {
                clouds(canvas, width)
                summit(canvas, width)
                ridge(canvas, width, 90f, 29f, colors.near, 7)
                river(canvas, width)
            }
            1 -> {
                planet(canvas, width, x, y, r)
                ridge(canvas, width, 78f, 34f, colors.far, 12)
                ridge(canvas, width, 91f, 26f, colors.near, 7)
            }
            2 -> {
                paint.shader = colors.sky
                for (i in 1..4) {
                    val line = y + i * 5f
                    canvas.drawRect(x - r, line, x + r, line + i * 0.7f, paint)
                }
                paint.shader = null
                skyline(canvas, width, 13, 47f, colors.far)
                skyline(canvas, width, 9, 63f, colors.near)
            }
            3 -> {
                clouds(canvas, width)
                ridge(canvas, width, 76f, 19f, colors.far, 10)
                lake(canvas, x, width)
            }
        }
        ridge(canvas, width, 119f, 31f, colors.base, 8)
        if (scene == 0 || scene == 3) pines(canvas, width)
        paint.shader = shade
        canvas.drawRect(0f, 62f, width, 150f, paint)
        paint.shader = null
        canvas.restoreToCount(saved)
    }

    private fun clouds(canvas: Canvas, width: Float) {
        paint.color = 0x62fff7dc
        for (i in 0..4) {
            val x = width * i / 5f
            val y = 21f + (seed ushr (i * 4)) % 36
            canvas.drawRect(x - 7f, y, x + 16f, y + 1.5f, paint)
            canvas.drawRect(x, y - 2f, x + 10f, y, paint)
            canvas.drawRect(x + 10f, y + 4f, x + 20f, y + 5f, paint)
        }
    }

    private fun planet(canvas: Canvas, width: Float, x: Float, y: Float, r: Float) {
        paint.color = colors.light
        for (i in 0..(width / 5f).toInt()) {
            val sx = 5f * i + (seed ushr (i % 20)) % 5
            val sy = 4f + ((seed ushr 11) + i * 31) % 53
            canvas.drawCircle(sx, sy, if (i % 4 == 0) 0.75f else 0.4f, paint)
        }
        canvas.drawCircle(width * 0.19f, 25f, 5f, paint)
        paint.color = colors.glow
        canvas.drawCircle(x + r * 0.15f, y - r * 0.12f, r * 0.8f, paint)
        paint.color = colors.light
        paint.style = Paint.Style.STROKE
        paint.strokeWidth = 1.8f
        val orbit = canvas.save()
        canvas.rotate(-26f, x, y)
        canvas.drawArc(x - r * 1.7f, y - 5f, x + r * 1.7f, y + 5f, -54f, 288f, false, paint)
        canvas.restoreToCount(orbit)
        paint.style = Paint.Style.FILL
    }

    private fun summit(canvas: Canvas, width: Float) {
        val x = width * (0.23f + (seed ushr 23) % 14 / 100f)
        val y = 29f + (seed ushr 8) % 16
        path.rewind()
        path.moveTo(0f, 60f)
        path.lineTo(x * 0.42f, 53f)
        path.lineTo(x, y)
        path.lineTo(width * 0.65f, 70f)
        path.lineTo(width * 0.87f, 51f)
        path.lineTo(width, 60f)
        path.lineTo(width, 96f)
        path.lineTo(0f, 96f)
        paint.color = colors.far
        canvas.drawPath(path, paint)
        path.rewind()
        path.moveTo(x, y)
        path.lineTo(width * 0.65f, 70f)
        path.lineTo(x + 10f, 55f)
        path.lineTo(x + 12f, 64f)
        path.lineTo(x - 3f, 52f)
        paint.color = colors.horizon
        canvas.drawPath(path, paint)
    }

    private fun lake(canvas: Canvas, sun: Float, width: Float) {
        paint.shader = colors.water
        canvas.drawRect(0f, 75f, width, 150f, paint)
        paint.shader = null
        paint.color = colors.light
        for (i in 0..7) {
            val x = sun + (seed ushr (i * 3)) % 8 - 4
            val y = 76f + i * 3f
            val span = 14f - 1.4f * i
            canvas.drawRect(x - span, y, x + span, y + 1.2f, paint)
        }
    }

    private fun pines(canvas: Canvas, width: Float) {
        paint.color = colors.base
        path.rewind()
        for (i in 0..6) {
            val x = width - i * 5f
            val y = 55f + i * 5f + (seed ushr (i * 3)) % 12
            for (tier in 0..3) {
                val top = y + tier * 5f
                val span = 3f + tier * 1.5f
                path.moveTo(x, top)
                path.lineTo(x + span, top + 12f)
                path.lineTo(x - span, top + 12f)
                path.close()
            }
            path.addRect(x - 1f, y + 24f, x + 1f, 128f, Path.Direction.CW)
        }
        canvas.drawPath(path, paint)
    }

    private fun skyline(canvas: Canvas, width: Float, count: Int, top: Float, tint: Int) {
        val step = width / count
        for (i in 0 until count) {
            val x = i * step
            val y = top + (seed ushr (i + count)) % 25
            paint.color = tint
            canvas.drawRect(x, y, x + step + 0.5f, 150f, paint)
            if (i % 3 == 1) {
                canvas.drawRect(x + step * 0.35f, y - 7f, x + step * 0.35f + 1f, y, paint)
                paint.color = colors.glow
                canvas.drawCircle(x + step * 0.35f + 0.5f, y - 7f, 0.9f, paint)
            }
            paint.color = colors.light
            for (window in 0..3) {
                if (seed ushr (i + window) and 1 == 0) continue
                val line = y + 4 + window * 4
                canvas.drawRect(x + 1.5f, line, x + step * 0.6f, line + 1f, paint)
            }
        }
    }

    private fun river(canvas: Canvas, width: Float) {
        paint.color = colors.horizon
        path.rewind()
        path.moveTo(width * 0.54f, 88f)
        path.lineTo(width * 0.68f, 88f)
        path.lineTo(width * 0.45f, 97f)
        path.lineTo(width * 0.79f, 102f)
        path.lineTo(width * 0.22f, 126f)
        path.lineTo(width * 0.09f, 119f)
        path.lineTo(width * 0.59f, 104f)
        path.lineTo(width * 0.31f, 98f)
        canvas.drawPath(path, paint)
    }

    private fun ridge(canvas: Canvas, width: Float, base: Float, height: Float, tint: Int, peaks: Int) {
        path.rewind()
        path.moveTo(0f, 150f)
        for (i in 0..peaks) {
            val t = i.toFloat() / peaks
            val edge = kotlin.math.abs(t - 0.56f) * 1.65f
            val noise = (seed ushr (i + peaks)) % 13 / 16f
            val y = base - height * edge * (0.5f + noise)
            path.lineTo(width * t, y)
        }
        path.lineTo(width, 150f)
        paint.color = tint
        canvas.drawPath(path, paint)
    }

    override fun setAlpha(alpha: Int) { opacity = alpha; invalidateSelf() }
    override fun setColorFilter(colorFilter: ColorFilter?) { paint.colorFilter = colorFilter; invalidateSelf() }
    @Deprecated("Deprecated in Java")
    override fun getOpacity() = if (opacity == 255) PixelFormat.OPAQUE else PixelFormat.TRANSLUCENT

    private class Palette(zenith: Int, glow: Int, horizon: Int, light: Int, far: Int, near: Int, base: Int) {
        val glow = glow or Color.BLACK
        val horizon = horizon or Color.BLACK
        val light = light or Color.BLACK
        val far = far or Color.BLACK
        val near = near or Color.BLACK
        val base = base or Color.BLACK
        val sky = LinearGradient(0f, 0f, 0f, 76f,
            intArrayOf(zenith or Color.BLACK, this.glow, this.horizon), null, Shader.TileMode.CLAMP)
        val water = LinearGradient(0f, 75f, 0f, 113f, this.glow, this.near, Shader.TileMode.CLAMP)
    }

    private companion object {
        val shade = LinearGradient(0f, 62f, 0f, 100f, 0x00060918, 0xcf060918.toInt(), Shader.TileMode.CLAMP)
        val palettes = arrayOf(
            Palette(0x241164, 0xd84283, 0xffae6b, 0xfff3bb, 0x893d91, 0x402877, 0x1b1545),
            Palette(0x082760, 0x008eac, 0x7df1c1, 0xfff6cb, 0x126f89, 0x154670, 0x0d233f),
            Palette(0x32136a, 0x7949e6, 0xff86ae, 0xffe6cf, 0x553bad, 0x242262, 0x141136),
            Palette(0x084293, 0x32bde2, 0xffd383, 0xfffada, 0x297e92, 0x0f575d, 0x122c42),
            Palette(0x670f52, 0xf14754, 0xffc354, 0xfff6be, 0xb32f55, 0x692055, 0x291539),
            Palette(0x0c2654, 0x1f64d8, 0x67eff7, 0xe7ffff, 0x3159ae, 0x263879, 0x101839),
            Palette(0x092f49, 0x0c947c, 0xd6ef80, 0xfff6bf, 0x147574, 0x09495c, 0x082334),
            Palette(0x202361, 0x964996, 0xff9055, 0xffed9f, 0x633674, 0x472354, 0x201633),
        )
    }
}
