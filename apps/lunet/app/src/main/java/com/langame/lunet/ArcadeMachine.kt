package com.langame.lunet

import android.animation.ValueAnimator
import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RadialGradient
import android.graphics.Shader
import android.graphics.Typeface
import android.text.TextPaint
import android.text.TextUtils
import android.widget.FrameLayout
import kotlin.math.min
import kotlin.math.roundToInt

/** The same two-seat cabinet on the floor and in the match. Only the CRT loads game art. */
internal class ArcadeMachine(
    context: Context,
    game: ArcadeGame?,
    id: String,
    private val title: String,
    private val wide: Boolean = false,
) : FrameLayout(context) {
    private val screen = if (game == null) ArcadeCabinetArt(context, id) else ArcadePreview(context, game)
    private val countdown = if (wide) ArcadeVersus(context) else null
    private val span = if (wide) 384f else 232f
    private val radius = if (wide) 111f else 72f
    // In the hall the smaller seated characters reach a lower control deck.
    private val deckDrop = if (wide) 0f else 12f
    private val ink = TextPaint(Paint.ANTI_ALIAS_FLAG).apply {
        textAlign = Paint.Align.CENTER
        typeface = Typeface.create("sans-serif-black", Typeface.NORMAL)
    }
    private val rail = Path()
    private val stripe = Path()
    private val trim get() = if (wide || isSelected) LunetStyle.accent else 0xff828282.toInt()
    private val light = RadialGradient(0f, 0f, 116f, 0x55ffffff, 0x00ffffff, Shader.TileMode.CLAMP)
    private val panel = LinearGradient(0f, 0f, 0f, 250f, intArrayOf(0xff888888.toInt(),
        0xff404040.toInt(), 0xff1d1d1d.toInt(), 0xff484848.toInt(), 0xff191919.toInt()),
        floatArrayOf(0f, .15f, .6f, .74f, 1f), Shader.TileMode.CLAMP)
    private val marquee: String
    private val marqueeSize: Float
    private var unit = 1f
    private var players = 0
    private var canJoin = false
    private var status: String? = null
    private var statusColor = LunetStyle.accent
    private var landing: ValueAnimator? = null
    private var entering = 0
    private var progress = 1f

    init {
        setWillNotDraw(false)
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_YES
        addView(screen)
        countdown?.let { addView(it); it.visibility = GONE }
        ink.textSize = 20f
        marqueeSize = (20f * 148f / ink.measureText(title).coerceAtLeast(1f)).coerceIn(13f, 20f)
        ink.textSize = marqueeSize
        marquee = TextUtils.ellipsize(title, ink, 148f, TextUtils.TruncateAt.END).toString()
    }

    fun showListing(occupancy: ArcadeOccupancy) {
        val open = occupancy == ArcadeOccupancy.OPEN
        status = if (open) null else context.getString(occupancy.label)
        statusColor = if (occupancy == ArcadeOccupancy.PLAYING) LunetStyle.accent else LunetStyle.muted
        occupy(one = true, two = !open, available = open)
        invalidate()
    }

    fun occupy(one: Boolean, two: Boolean, available: Boolean, seconds: Int = 0) {
        val next = (if (one) 1 else 0) or (if (two) 2 else 0)
        countdown?.let {
            it.visibility = if (seconds > 0) VISIBLE else GONE
            it.countdown = seconds
        }
        screen.alpha = if (seconds > 0) .23f else 1f
        if (canJoin != available) { canJoin = available; invalidate() }
        if (next == players) return
        landing?.cancel()
        entering = next and players.inv()
        players = next
        progress = 1f
        if (wide && entering != 0 && isLaidOut && ValueAnimator.areAnimatorsEnabled()) {
            landing = ValueAnimator.ofFloat(0f, 1f).apply {
                duration = 320
                interpolator = android.view.animation.DecelerateInterpolator(1.6f)
                addUpdateListener { progress = it.animatedValue as Float; invalidate() }
                start()
            }
        }
        invalidate()
    }

    override fun onDetachedFromWindow() {
        landing?.cancel()
        progress = 1f
        super.onDetachedFromWindow()
    }

    override fun onMeasure(wSpec: Int, hSpec: Int) {
        val w = MeasureSpec.getSize(wSpec)
        val h = MeasureSpec.getSize(hSpec)
        setMeasuredDimension(w, h)
        unit = min(w / span, h / 300f)
        val sw = MeasureSpec.makeMeasureSpec((136f * unit).roundToInt(), MeasureSpec.EXACTLY)
        val sh = MeasureSpec.makeMeasureSpec((98f * unit).roundToInt(), MeasureSpec.EXACTLY)
        for (i in 0 until childCount) getChildAt(i).measure(sw, sh)
    }

    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        val x = (width - screen.measuredWidth) / 2
        val y = height - (246f * unit).roundToInt()
        for (i in 0 until childCount) getChildAt(i).layout(x, y, x + screen.measuredWidth, y + screen.measuredHeight)
    }

    private fun paint(color: Int): Paint {
        ink.color = color
        return ink
    }

    private fun Canvas.local() {
        translate(this@ArcadeMachine.width * .5f, this@ArcadeMachine.height - 300f * unit)
        scale(unit, unit)
    }

    override fun onDraw(canvas: Canvas) = with(canvas) {
        save()
        local()
        // Pool of light on the floor, rubber feet, and backlit side rails.
        save()
        translate(0f, 255f)
        scale(1f, .27f)
        ink.alpha = if (wide || isSelected) 255 else 90
        ink.shader = light
        drawCircle(0f, 0f, 116f, ink)
        ink.shader = null
        restore()
        drawOval(-105f, 237f, 105f, 268f, paint(0xc6000000.toInt()))
        drawRoundRect(-82f, 115f, 82f, 251f, 7f, 7f, paint(LunetStyle.background))
        drawRoundRect(-89f, 11f, 89f, 192f, 7f, 7f, ink)
        ink.shader = panel
        drawRoundRect(-85f, 10f, 85f, 191f, 5f, 5f, ink)
        ink.shader = null
        drawRect(-78f, 187f, 78f, 244f, paint(LunetStyle.border))
        drawRect(-74f, 191f, 74f, 239f, paint(LunetStyle.panel))
        drawRoundRect(-73f, 48f, 73f, 158f, 10f, 10f, paint(Color.BLACK))
        val coinDrop = deckDrop * .5f
        drawRoundRect(-26f, 198f + coinDrop, 26f, 235f, 4f, 4f, paint(0xff4c4c4c.toInt()))
        drawRoundRect(-24f, 200f + coinDrop, 24f, 234f, 3f, 3f, paint(LunetStyle.background))
        for (side in 0..1) {
            save()
            if (side == 1) scale(-1f, 1f)
            drawRect(79f, 31f, 83f, 162f, paint(trim))
            drawRect(75f, 192f, 78f, 241f, ink)
            translate(0f, coinDrop)
            for (i in 0..2) drawRect(48f, 201f + i * 7f, 69f, 204f + i * 7f, paint(0xff464646.toInt()))
            drawRoundRect(5f, 207f, 18f, 224f, 2f, 2f, paint(0xffa0a0a0.toInt()))
            drawRect(10f, 209f, 13f, 220f, paint(0xff272727.toInt()))
            drawRect(5f, 207f, 18f, 209f, paint(LunetStyle.accentStrong))
            restore()
        }
        // Illuminated game marquee with a double lip and slanted end stripes.
        drawRoundRect(-99f, 5f, 99f, 47f, 7f, 7f, paint(LunetStyle.background))
        drawRoundRect(-96f, 7f, 96f, 43f, 5f, 5f, paint(trim))
        drawRoundRect(-92f, 10f, 92f, 40f, 4f, 4f, paint(LunetStyle.panel))
        for (side in 0..1) {
            save()
            if (side == 1) scale(-1f, 1f)
            stripe.rewind()
            stripe.moveTo(76f, 39f); stripe.lineTo(84f, 11f)
            stripe.lineTo(92f, 11f); stripe.lineTo(92f, 39f); stripe.close()
            drawPath(stripe, paint(trim))
            drawLine(78f, 11f, 70f, 39f, ink.apply { strokeWidth = 2f })
            restore()
        }
        drawRect(-89f, 8f, 89f, 10f, paint(0x99ffffff.toInt()))
        ink.textSize = marqueeSize
        ink.textSkewX = -.1f
        drawText(marquee, -1f, 26f - (ink.ascent() + ink.descent()) / 2, paint(Color.WHITE))
        ink.textSkewX = 0f
        restore()
    }

    override fun dispatchDraw(canvas: Canvas) {
        super.dispatchDraw(canvas)
        if (unit <= 0f) return
        canvas.save()
        canvas.local()
        status?.let { label ->
            // A backlit strip inside the CRT leaves the game marquee and both stools clear.
            ink.textSize = 18f
            val half = (ink.measureText(label) * .5f + 19f).coerceAtMost(65f)
            canvas.drawRoundRect(-half, 58f, half, 87f, 5f, 5f, paint(0xf0080808.toInt()))
            canvas.drawRoundRect(-half, 58f, half, 60f, 1f, 1f, paint(statusColor))
            canvas.drawCircle(12f - half, 73f, 4f, ink)
            canvas.drawText(label, 7f, 73f - (ink.ascent() + ink.descent()) / 2, paint(Color.WHITE))
        }
        canvas.save()
        canvas.translate(0f, deckDrop)
        rail.rewind()
        rail.moveTo(-90f, 158f - deckDrop); rail.lineTo(90f, 158f - deckDrop)
        rail.lineTo(104f, 180f); rail.lineTo(104f, 194f)
        rail.lineTo(-104f, 194f); rail.lineTo(-104f, 180f); rail.close()
        canvas.drawPath(rail, paint(LunetStyle.background))
        canvas.drawRect(-101f, 182f, 101f, 187f, paint(trim))
        canvas.drawRect(-100f, 187f, 100f, 191f, paint(LunetStyle.border))
        canvas.drawRect(-88f, 160f - deckDrop, 88f, 179f, paint(0xff535353.toInt()))
        for (seat in 1..2) drawPad(canvas, seat)
        canvas.restore()
        for (seat in 1..2) drawSeat(canvas, seat)
        canvas.restore()
    }

    private fun drawPad(canvas: Canvas, seat: Int) = with(canvas) {
        val side = if (seat == 1) -1f else 1f
        val color = arcadeSeatColor(seat)
        for (i in 0..5) {
            val bx = side * (8f + 11f * (i % 3))
            val by = 165f + 8 * (i / 3) - (i % 3)
            drawOval(bx - 5, by - 2, bx + 5, by + 5, paint(LunetStyle.panel))
            drawOval(bx - 5, by - 3, bx + 5, by + 2, paint(if (i < 3) color else 0xff868686.toInt()))
        }
    }

    private fun drawSeat(canvas: Canvas, seat: Int) = with(canvas) {
        val x = if (seat == 1) -radius else radius
        val color = arcadeSeatColor(seat)
        save()
        translate(x, 0f)
        val seated = players and seat != 0
        val p = when {
            !seated -> 0f
            entering and seat != 0 -> progress
            else -> 1f
        }
        save()
        if (!wide) scale(.75f, 1f)
        drawOval(-46f, 274f, 46f, 299f, paint(0x99000000.toInt()))
        drawOval(-32f, 273f, 32f, 292f, paint(LunetStyle.background))
        drawOval(-30f, 271f, 30f, 286f, paint(0xff767676.toInt()))
        drawOval(-26f, 273f, 26f, 284f, paint(0xff242424.toInt()))
        drawRect(-10f, 222f, 10f, 279f, paint(0xff1a1a1a.toInt()))
        drawRect(-7f, 222f, -1f, 280f, paint(LunetStyle.muted))
        drawRect(2f, 222f, 5f, 280f, paint(0xff505050.toInt()))
        drawOval(-24f, 246f, 24f, 257f, paint(LunetStyle.panel))
        drawOval(-23f, 245f, 23f, 253f, paint(0xff828282.toInt()))
        drawOval(-19f, 245f, 19f, 250f, paint(0xff2c2c2c.toInt()))
        translate(0f, 206f)
        drawRoundRect(-37f, 0f, 37f, 26f, 12f, 12f, paint(LunetStyle.background))
        drawRoundRect(-35f, 2f, 35f, 23f, 10f, 10f, paint(color))
        drawRoundRect(-35f, 4f, 35f, 20f, 9f, 9f, paint(0x76000000))
        drawOval(-35f, -11f, 35f, 13f, paint(color))
        drawOval(-29f, -9f, 29f, 9f, paint(0x26000000))
        if (seated) drawOval(-28f, -5f, 28f, 6f, paint(LunetStyle.background).apply { alpha = (150 * p).roundToInt() })
        restore()
        translate(0f, 206f)
        ArcadePlayerArt.draw(this, seat, wide, p)
        if (!seated) {
            ink.textSize = 16f
            drawText(if (seat == 1) "1P" else "2P", 0f, 6f, paint(LunetStyle.background))
            if (seat == 2 && canJoin) {
                drawCircle(0f, -31f, 18f, paint(LunetStyle.background))
                drawCircle(0f, -31f, 16f, paint(LunetStyle.accentStrong))
                drawRect(-9f, -33f, 9f, -29f, paint(LunetStyle.onAccent))
                drawRect(-2f, -40f, 2f, -22f, ink)
            }
        }
        restore()
    }
}
