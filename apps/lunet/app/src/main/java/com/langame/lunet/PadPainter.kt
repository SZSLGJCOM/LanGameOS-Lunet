package com.langame.lunet

import android.graphics.Canvas
import android.graphics.Color
import android.graphics.DashPathEffect
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.graphics.Typeface
import android.view.MotionEvent
import kotlin.math.min

/** One set of vector controls for the live overlay, layout editor and sharing previews. */
internal class PadPainter {
    private val ink = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
    }
    private val type = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textAlign = Paint.Align.CENTER
        typeface = Typeface.DEFAULT_BOLD
        setShadowLayer(2f, 0f, 0f, LunetStyle.background)
    }
    private val frame = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        pathEffect = DashPathEffect(floatArrayOf(12f, 8f), 0f)
    }
    private val bounds = RectF()
    private val arrow = Path()
    private val crossPath = Path()
    private var lastCross: PadCross? = null
    private var skin = PadSkin.MONO
    private var alpha = 255

    fun preview(canvas: Canvas, controls: List<PadControl>, width: Int, height: Int, skin: PadSkin,
        opacity: Float, labels: Map<Int, String>) {
        draw(canvas, PadTouchLayout(controls, width, height), skin, opacity, labels, null, false, emptyList())
    }

    fun draw(canvas: Canvas, geometry: PadTouchLayout, skin: PadSkin, opacity: Float, labels: Map<Int, String>,
        pad: PadTouch?, editing: Boolean, editGroup: List<PadControl>) {
        this.skin = skin
        alpha = (opacity.coerceIn(.1f, 1f) * 255f).toInt()
        val cross = geometry.cross
        if (cross != null) drawCross(canvas, cross)
        for (target in geometry.targets) {
            if (target.radius <= 0f) continue
            val pressed = pad?.pressed(target) == true
            val c = target.control
            when {
                c.kind == PadKind.Stick -> drawStick(canvas, target, pressed, pad)
                cross != null && target in cross.arms -> drawArm(canvas, target, pressed, labels[c.keyCode])
                else -> drawButton(canvas, target, pressed, labels[c.keyCode])
            }
            if (editing) {
                val margin = .12f * target.radius
                val w = target.halfWidth + margin
                val h = target.halfHeight + margin
                frame.color = if (editGroup.any { it.id == c.id }) LunetStyle.accentStrong else LunetStyle.muted
                frame.strokeWidth = min(4f, margin)
                canvas.drawRoundRect(target.x - w, target.y - h, target.x + w, target.y + h, margin, margin, frame)
            }
        }
    }

    private fun paint(color: Int, strength: Float = 1f, stroke: Float = 0f): Paint {
        ink.style = if (stroke > 0) Paint.Style.STROKE else Paint.Style.FILL
        ink.strokeWidth = stroke
        ink.color = color
        ink.alpha = (strength * alpha).toInt()
        return ink
    }

    private fun accent(bind: String) = when (skin) {
        PadSkin.MONO -> LunetStyle.accentStrong
        PadSkin.ARCADE -> LunetStyle.secondary
        PadSkin.XBOX -> when (bind) {
            "A" -> 0xff79ef98.toInt()
            "B" -> 0xffff7977.toInt()
            "X" -> 0xff70c6ff.toInt()
            "Y" -> 0xffffd662.toInt()
            else -> LunetStyle.accent
        }
    }

    private fun label(canvas: Canvas, text: String, x: Float, y: Float, size: Float, width: Float, color: Int) {
        if (text.isEmpty()) return
        type.textSize = size
        val measured = type.measureText(text)
        if (measured > width) type.textSize *= width / measured
        type.color = color
        type.alpha = alpha
        canvas.drawText(text, x, y - (type.ascent() + type.descent()) / 2f, type)
    }

    private val fillStrength: Float get() = when (skin) {
        PadSkin.MONO -> .62f
        PadSkin.XBOX -> .82f
        PadSkin.ARCADE -> 1f
    }

    private fun drawButton(canvas: Canvas, target: PadTarget, pressed: Boolean, override: String?) {
        val c = target.control
        val bind = target.bind
        val text = override ?: c.shortLabel
        val face = bind == "A" || bind == "B" || bind == "X" || bind == "Y"
        val color = accent(bind)
        val arcade = skin == PadSkin.ARCADE && face
        val r = target.radius
        val x = target.x
        val y = target.y
        val w = target.halfWidth
        val h = target.halfHeight
        val corner = if (target.shoulder) h * .45f else h
        bounds.set(x - w, y - h, x + w, y + h)
        val edge = if (pressed || arcade) color else LunetStyle.foreground
        // A dark outer keyline keeps a fine white outline visible over bright game scenes.
        canvas.drawRoundRect(bounds, corner, corner, paint(Color.BLACK, .70f, .095f * r))
        canvas.drawRoundRect(bounds, corner, corner,
            if (pressed) paint(color) else paint(LunetStyle.background, fillStrength))
        canvas.drawRoundRect(bounds, corner, corner, paint(edge, if (pressed) 1f else .85f, r * .048f))
        if (arcade) {
            canvas.drawCircle(x, y, r * .82f, paint(if (pressed) LunetStyle.accentStrong else color))
            bounds.inset(.26f * r, .26f * r)
            canvas.drawArc(bounds, 214f, 62f, false, paint(Color.WHITE, .7f, .06f * r))
        }
        val glyph = when {
            pressed || arcade -> LunetStyle.onAccent
            face || c.kind == PadKind.Menu -> color
            else -> LunetStyle.foreground
        }
        val size = if (face) r * 1.08f else h * .84f
        label(canvas, text, x, y, size, w * (if (arcade) 1.28f else 1.64f), glyph)
    }

    private fun drawStick(canvas: Canvas, target: PadTarget, pressed: Boolean, pad: PadTouch?) {
        val r = target.radius
        val x = target.x
        val y = target.y
        val color = if (pressed) accent(target.bind) else LunetStyle.foreground
        canvas.drawCircle(x, y, r, paint(LunetStyle.background, fillStrength * .60f))
        canvas.drawCircle(x, y, r, paint(Color.BLACK, .70f, r * .047f))
        canvas.drawCircle(x, y, r, paint(color, .85f, r * .023f))
        for (sign in -1..1 step 2) {
            val ticks = paint(color, .80f, r * .022f)
            canvas.drawLine(x, y + sign * r * .82f, x, y + sign * r * .90f, ticks)
            canvas.drawLine(x + sign * r * .82f, y, x + sign * r * .90f, y, ticks)
        }
        val kx = x + (pad?.knobX(target) ?: 0f) * r * .56f
        val ky = y + (pad?.knobY(target) ?: 0f) * r * .56f
        val fill = if (pressed) LunetStyle.accentStrong else LunetStyle.secondary
        canvas.drawCircle(kx, ky, r * .43f, paint(LunetStyle.background))
        if (skin != PadSkin.MONO || pressed) canvas.drawCircle(kx, ky, r * .40f, paint(fill))
        canvas.drawCircle(kx, ky, r * .43f, paint(color, .90f, r * .027f))
        val letter = if (target.control.axisX == MotionEvent.AXIS_X) "L" else "R"
        label(canvas, letter, kx, ky, r * .35f, .70f * r,
            if (skin == PadSkin.MONO && !pressed) LunetStyle.foreground else LunetStyle.onAccent)
    }

    private fun drawCross(canvas: Canvas, cross: PadCross) {
        val width = min(cross.arms[0].radius, cross.arms[1].radius)
        val height = min(cross.arms[2].radius, cross.arms[3].radius)
        val r = min(width, height)
        if (cross !== lastCross) {
            lastCross = cross
            crossPath.rewind()
            val corner = .34f * r
            crossPath.addRoundRect(cross.x - width, cross.y - cross.ry, cross.x + width, cross.y + cross.ry,
                corner, corner, Path.Direction.CW)
            val horizontal = Path().apply {
                addRoundRect(cross.x - cross.rx, cross.y - height, cross.x + cross.rx, cross.y + height,
                    corner, corner, Path.Direction.CW)
            }
            crossPath.op(horizontal, Path.Op.UNION)
        }
        canvas.drawPath(crossPath, paint(LunetStyle.background, fillStrength))
        canvas.drawPath(crossPath, paint(Color.BLACK, .65f, r * .10f))
        canvas.drawPath(crossPath, paint(LunetStyle.foreground, .85f, r * .05f))
        canvas.drawCircle(cross.x, cross.y, r * .24f, paint(LunetStyle.secondary, .48f))
    }

    private fun drawArm(canvas: Canvas, target: PadTarget, pressed: Boolean, override: String?) {
        val x = target.x
        val y = target.y
        val r = target.radius
        if (pressed) {
            val d = r * .91f
            canvas.drawRoundRect(x - d, y - d, x + d, y + d, .26f * r, .26f * r, paint(accent(target.bind)))
        }
        val color = if (pressed) LunetStyle.onAccent else LunetStyle.foreground
        val text = override ?: target.control.label
        val rotation = when (text) {
            "↑" -> 0f
            "→" -> 90f
            "↓" -> 180f
            "←" -> 270f
            else -> return label(canvas, text, x, y, .86f * r, 1.62f * r, color)
        }
        arrow.rewind()
        arrow.moveTo(x - .35f * r, y + .14f * r)
        arrow.lineTo(x, y - .20f * r)
        arrow.lineTo(x + .35f * r, y + .14f * r)
        val restore = canvas.save()
        canvas.rotate(rotation, x, y)
        canvas.drawPath(arrow, paint(color, 1f, .14f * r))
        canvas.restoreToCount(restore)
    }
}
