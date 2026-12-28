package com.langame.lunet

import android.content.Context
import android.graphics.Canvas
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Shader
import android.view.View

/** Distinct silhouettes for unplayed games, with separate lighting for the CRT and home backdrop. */
internal enum class ArcadeMotif(val horizon: Int, val dusk: Int) {
    City(0xffa2a2a2.toInt(), 0xff666666.toInt()),
    Orbit(0xff666666.toInt(), 0xff484848.toInt()),
    Moon(0xff747474.toInt(), 0xff525252.toInt()),
    Summit(0xff969696.toInt(), 0xff606060.toInt()),
    Gem(0xff545454.toInt(), 0xff404040.toInt()),
    Speed(0xff686868.toInt(), 0xff565656.toInt());

    companion object {
        fun forSeed(seed: Int) = entries[(seed ushr 6) % entries.size]
    }
}

internal class ArcadeCabinetArt(context: Context, tileKey: String) : View(context) {
    private val ink = Paint(Paint.ANTI_ALIAS_FLAG).apply { strokeJoin = Paint.Join.ROUND }
    private val path = Path()
    private val seed = tileKey.hashCode()
    private val accent = LunetStyle.accent.toLong()
    private val motif = ArcadeMotif.forSeed(seed)
    private val sky = LinearGradient(0f, 0f, 0f, 64f, LunetStyle.panel, motif.horizon, Shader.TileMode.CLAMP)

    init { importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO }

    override fun onDraw(canvas: Canvas) {
        if (width == 0 || height == 0) return
        val radius = dp(HomeWall.CARD_RADIUS_DP).toFloat()
        path.reset()
        path.addRoundRect(0f, 0f, width.toFloat(), height.toFloat(), radius, radius, Path.Direction.CW)
        canvas.clipPath(path)
        screen(canvas, width.toFloat(), height.toFloat())
    }

    private fun screen(canvas: Canvas, w: Float, h: Float) {
        // Keep the sun circular on wide cards. Extend the horizon, never stretch the artwork.
        val scale = h / 76f
        canvas.scale(scale, scale)
        val span = w / scale
        ink.shader = sky
        canvas.drawRect(0f, 0f, span, 76f, ink)
        ink.shader = null
        for (i in 0..(span / 8f).toInt()) {
            val x = i * 8f + (i * 5 % 7)
            val y = ((i * 17 + (seed ushr 4)) % 31).toFloat()
            canvas.drawRect(x, y, x + 2f, y + 2f, fill(0xcaffffff))
        }
        // A few distinct silhouettes make games without a preview recognizable even in a narrow rail.
        if (motif != ArcadeMotif.City && motif != ArcadeMotif.Moon) {
            drawEmblem(canvas, span)
            return
        }
        val city = motif == ArcadeMotif.City
        val sun = span * if (city) 0.59f else 0.36f
        if (city) {
            canvas.drawCircle(sun, 32f, 19f, fill(0xffeeeeee))
            for (y in 33..49 step 5) canvas.drawRect(sun - 19, y.toFloat(), sun + 19, y + 2f, fill(0xff999999))
        } else {
            canvas.drawCircle(sun, 26f, 15f, fill(0xfff3f3f3))
            canvas.drawCircle(sun + 5, 22f, 12f, fill(0xff383838))
            canvas.drawCircle(sun + 26, 14f, 4f, fill(accent))
        }
        canvas.save()
        canvas.scale(span / 112f, 1f)
        polygon(canvas, 0xff424242, 0,45, 22,23, 46,45, 54,39, 65,48, 95,24, 112,40, 112,76, 0,76)
        polygon(canvas, 0xff141414, 0,30, 30,54, 38,49, 49,55, 69,55, 83,43, 87,47, 112,29, 112,76, 0,76)
        canvas.restore()
        if (!city) {
            for (i in 0..8) {
                val x = sun + (i * 7 % 13) - 5f
                canvas.drawRect(x - i, 56f + i * 2, x + i + 3f, 57f + i * 2, fill(accent))
            }
            return
        }
        for (i in 0..(span / 8f).toInt()) {
            val x = i * 8f
            val y = 47f - (i * 5 + (seed ushr 2)) % 11
            canvas.drawRect(x, y, x + 8f, 55f, fill(0xff141414))
            canvas.drawRect(x + 2, y + 2, x + 4, y + 4, fill(0xffbcbcbc))
        }
        val lines = (span / 52f).toInt() + 1
        for (i in -lines..lines) canvas.drawLine(span / 2 + i * 5, 55f, span / 2 + i * 26, 76f, fill(accent))
        for (y in listOf(55f, 59f, 65f, 74f)) canvas.drawLine(0f, y, span, y, ink)
    }

    private fun drawEmblem(canvas: Canvas, span: Float) {
        val save = canvas.save()
        canvas.translate(span / 2, if (span < 80) 28f else 36f)
        when (motif) {
            ArcadeMotif.Orbit -> {
                canvas.rotate(-23f)
                canvas.drawCircle(0f, 0f, 17f, fill(0xff7e7e7e))
                canvas.drawCircle(2f, -4f, 14f, fill(0xffbcbcbc))
                canvas.drawOval(-32f, -3f, 32f, 4f, fill(0xfff5f5f5))
                canvas.drawCircle(23f, -11f, 3f, fill(0xffe6e6e6))
            }
            ArcadeMotif.Summit -> {
                canvas.drawCircle(14f, -5f, 11f, fill(0xffeeeeee))
                canvas.save()
                canvas.scale(span / 100, 1f)
                polygon(canvas, 0xff494949, -50,9, -31,-3, -10,12, 24,-6, 50,16, 50,45, -50,45)
                canvas.restore()
                polygon(canvas, 0xff191919, -48,38, -3,-17, 41,38)
                polygon(canvas, 0xff747474, -3,-17, 41,38, 20,38, -1,8)
                polygon(canvas, 0xfff5f5f5, -17,0, -3,-17, 10,-1, 2,-5, -3,1, -6,-5)
            }
            ArcadeMotif.Gem -> {
                polygon(canvas, 0xffacacac, -19,-5, -10,-15, 10,-15, 19,-5, 0,17)
                polygon(canvas, 0xffd4d4d4, -19,-5, -10,-15, 0,-5)
                polygon(canvas, 0xff797979, -19,-5, 0,-5, 0,17)
                polygon(canvas, 0xff565656, 19,-5, 8,-5, 0,17)
                polygon(canvas, 0xfff3f3f3, -10,-15, 9,-15, 0,-5)
                polygon(canvas, 0xffffffff, 14,-22, 16,-16, 22,-14, 16,-12, 14,-6, 12,-12, 6,-14, 12,-16)
            }
            ArcadeMotif.Speed -> {
                canvas.skew(-0.28f, 0f)
                canvas.drawRect(-span, 20f, span, 49f, fill(0xff1d1d1d))
                for (i in 0..2) {
                    val x = i * 14 - 19
                    polygon(canvas, when (i) { 0 -> 0xff888888; 1 -> 0xffbbbbbb; else -> 0xffeeeeee },
                        x,-14, x+9,-14, x+17,0, x+9,14, x,14, x+8,0)
                }
            }
            ArcadeMotif.Moon, ArcadeMotif.City -> Unit
        }
        canvas.restoreToCount(save)
    }

    private fun fill(color: Long) = ink.apply { this.color = color.toInt(); strokeWidth = 1f }

    private fun polygon(canvas: Canvas, color: Long, vararg coords: Int) {
        path.reset()
        path.moveTo(coords[0].toFloat(), coords[1].toFloat())
        for (i in 2 until coords.size step 2) path.lineTo(coords[i].toFloat(), coords[i + 1].toFloat())
        path.close()
        canvas.drawPath(path, fill(color))
    }
}
