package com.langame.lunet

import android.animation.ValueAnimator
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RadialGradient
import android.graphics.RectF
import android.graphics.Shader
import android.view.Gravity
import android.view.TextureView
import android.view.View
import android.widget.FrameLayout
import kotlin.math.abs
import kotlin.math.sqrt
import kotlin.random.Random

/** Art extends under the header and rail. Only the controls above this layer need safe insets. */
internal class HomeStage(context: Context) : FrameLayout(context) {
    private val still = StageImage(context)
    private val outgoing = StageImage(context).apply { alpha = 0f }
    val trailer = TextureView(context).apply {
        alpha = 0f
        isOpaque = false
        tag = "hero-video"
        visibility = GONE
    }
    private val shade = StageShade(context)
    private var gameKey: String? = null

    init {
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
        setBackgroundColor(LunetStyle.background)
        addView(still, LayoutParams(-1, -1))
        addView(outgoing, LayoutParams(-1, -1))
        addView(trailer, LayoutParams(-1, -1, Gravity.END or Gravity.CENTER_VERTICAL))
        addView(shade, LayoutParams(-1, -1))
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        super.onMeasure(widthMeasureSpec, heightMeasureSpec)
        if (trailer.visibility == GONE) return
        val w = minOf(measuredWidth, measuredHeight * 16 / 9)
        trailer.measure(MeasureSpec.makeMeasureSpec(w, MeasureSpec.EXACTLY),
            MeasureSpec.makeMeasureSpec(w * 9 / 16, MeasureSpec.EXACTLY))
    }

    /** Keep the same backdrop through status refreshes and controller / touch changes. */
    fun page(tab: SystemTab, library: Boolean, paired: Boolean) {
        gameKey = null
        trailer.visibility = GONE
        shade.level(when {
            library || tab == SystemTab.Linux -> 0.65f
            paired && tab == SystemTab.Stream -> 0.56f
            tab == SystemTab.Steam || tab == SystemTab.Epic -> 0.35f
            else -> 0f
        })
        // Finish any previous artwork transition before showing the page background.
        if (still.art != null || outgoing.art != null) {
            clearTransition()
            still.animate().cancel()
            still.art = null
            still.scaleX = 1f
            still.scaleY = 1f
        }
    }

    /** The wall can reveal the selected cover while its banner loads. Details show that cover separately. */
    fun game(card: WallCard, art: Bitmap?, usePortrait: Boolean = true) {
        trailer.visibility = if (card.steam != null) VISIBLE else GONE
        val sameGame = gameKey == card.key
        val current = still.art?.bitmap
        val banner = art?.takeIf { it.width > it.height }
        // A late portrait or a status refresh must never displace an already visible banner.
        if (sameGame && banner == null && current != null && current.width > current.height) return
        gameKey = card.key
        val backdrop = if (usePortrait) art else banner
        val arcadeId = card.arcade?.id
        shade.level(when {
            arcadeId != null && backdrop == null -> 0f
            backdrop == null -> 0.28f
            banner == null -> 0.16f
            else -> 0f
        })
        if (sameGame && current === backdrop) return
        val next = StageArt(card, backdrop)
        // Join the existing fade if a cover or banner arrives before the placeholder is visible.
        if (sameGame && backdrop != null && outgoing.alpha > 0.7f) {
            still.art = next
        } else {
            transition(next)
        }
    }

    private fun transition(next: StageArt) {
        val animate = isLaidOut && isShown && ValueAnimator.areAnimatorsEnabled()
        outgoing.animate().cancel()
        outgoing.art = if (animate) still.art else null
        // If navigation interrupts a zoom, fade the image at its current crop.
        outgoing.scaleX = still.scaleX
        outgoing.scaleY = still.scaleY
        outgoing.alpha = if (animate) 1f else 0f
        if (animate) {
            outgoing.animate().alpha(0f).setDuration(HomeMotion.HERO_CROSSFADE_MS)
                .setInterpolator(HomeMotion.GLIDE.interpolator()).withEndAction { outgoing.art = null }.start()
        }
        still.art = next
        still.animate().cancel()
        // One gentle settle on arrival. No perpetual wallpaper animation during navigation or play.
        val bitmap = next.bitmap
        val scale = if (bitmap != null && bitmap.width > bitmap.height && animate && trailer.alpha == 0f) {
            HomeMotion.MEDIA_SCALE
        } else 1f
        still.scaleX = scale
        still.scaleY = scale
        if (scale != 1f) still.animate().scaleX(1f).scaleY(1f).setDuration(HomeMotion.HERO_CROSSFADE_MS)
            .setInterpolator(HomeMotion.EASE.interpolator()).start()
    }

    fun video(visible: Boolean, fadeMs: Long) {
        trailer.animate().cancel()
        still.animate().cancel()
        if (visible) {
            trailer.scaleX = HomeMotion.MEDIA_SCALE
            trailer.scaleY = HomeMotion.MEDIA_SCALE
        }
        val scale = if (visible) 1f else HomeMotion.MEDIA_SCALE
        val target = if (visible) 1f else 0f
        if (fadeMs <= 0L || !ValueAnimator.areAnimatorsEnabled()) {
            trailer.alpha = target
            trailer.scaleX = scale
            trailer.scaleY = scale
            still.scaleX = 1f
            still.scaleY = 1f
            return
        }
        trailer.animate().alpha(target).scaleX(scale).scaleY(scale).setDuration(fadeMs)
            .setInterpolator(HomeMotion.EASE.interpolator()).start()
        val stillScale = if (visible) HomeMotion.MEDIA_SCALE else 1f
        still.animate().scaleX(stillScale).scaleY(stillScale).setDuration(fadeMs)
            .setInterpolator(HomeMotion.EASE.interpolator()).start()
    }

    fun trimMemory() {
        clearTransition()
    }

    private fun clearTransition() {
        outgoing.animate().cancel()
        outgoing.alpha = 0f
        outgoing.art = null
    }
}

private class StageArt(card: WallCard, val bitmap: Bitmap?) {
    val arcadeId = card.arcade?.id
    val cover = if (bitmap == null && arcadeId == null) CoverDrawable(card.key) else null
    val skyline = if (bitmap == null && arcadeId != null) ArcadeSkyline(arcadeId.hashCode()) else null
}

/** Two soft arcs behind the controls, with the left side kept quiet for titles and actions. */
private class StageImage(context: Context) : View(context) {
    var art: StageArt? = null
        set(value) { field = value; invalidate() }
    private val paint = Paint(Paint.FILTER_BITMAP_FLAG)
    private val dst = RectF()
    private val base = Paint()
    private val glow = Paint()
    private val coverEdge = Paint()
    private val frameEdge = Paint()

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        if (w <= 0 || h <= 0) return
        coverEdge.shader = LinearGradient(w * 0.50f, 0f, w * 0.75f, 0f,
            LunetStyle.background, LunetStyle.background and 0x00ffffff, Shader.TileMode.CLAMP)
        frameEdge.shader = LinearGradient(w * 0.34f, 0f, w * 0.56f, 0f,
            LunetStyle.background, LunetStyle.background and 0x00ffffff, Shader.TileMode.CLAMP)
        // Size from height to keep the arc above the shortcuts on both tablets and wide phones.
        base.shader = RadialGradient(w * 1.08f, h * 1.5f, h * 2f,
            HomePalette.backdrop,
            floatArrayOf(0f, 0.52f, 0.65f, 0.79f, 1f), Shader.TileMode.CLAMP)
        glow.shader = RadialGradient(w * 1.01f, h * 1.46f, h * 1.78f,
            HomePalette.rim,
            floatArrayOf(0f, 0.49f, 0.61f, 0.645f, 0.65f), Shader.TileMode.CLAMP)
    }

    override fun onDraw(canvas: Canvas) {
        val content = art
        if (content == null) {
            canvas.drawPaint(base)
            canvas.drawPaint(glow)
            return
        }
        content.skyline?.let { it.draw(canvas, width, height); return }
        content.cover?.let { cover ->
            // Keep the offline poster aligned with its tile and clear of the title.
            cover.setBounds(width * 34 / 100, 0, width, height)
            cover.draw(canvas)
            canvas.drawPaint(frameEdge)
            return
        }
        val art = requireNotNull(content.bitmap)
        // A 4:3 capture loses much of its height if stretched across an ultrawide phone.
        // Give it the right two thirds, a portrait the right half and banners the whole stage.
        val portrait = art.width <= art.height
        val span = when {
            portrait -> width * 0.5f
            content.arcadeId != null -> width * 0.67f
            else -> width.toFloat()
        }
        val scale = maxOf(span / art.width, height.toFloat() / art.height)
        val w = art.width * scale
        val h = art.height * scale
        // Steam banners tend to place their subject centrally. Leave it clear of the copy.
        val left = if (portrait || w < width) width - w else (width * 0.67f - w * 0.5f).coerceIn(width - w, 0f)
        val top = (height - h) * 0.38f
        dst.set(left, top, left + w, top + h)
        canvas.drawBitmap(art, null, dst, paint)
        if (portrait) canvas.drawPaint(coverEdge)
        else if (content.arcadeId != null && w < width) canvas.drawPaint(frameEdge)
    }
}

private class StageShade(context: Context) : View(context) {
    private val side = Paint()
    private val edges = Paint()
    private val dim = Paint().apply { color = LunetStyle.background }

    fun level(amount: Float) {
        dim.alpha = (amount * 255).toInt()
        invalidate()
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        if (w <= 0 || h <= 0) return
        side.shader = LinearGradient(0f, 0f, w.toFloat(), 0f,
            HomePalette.side,
            floatArrayOf(0f, 0.31f, 0.48f, 0.65f, 0.8f), Shader.TileMode.CLAMP)
        edges.shader = LinearGradient(0f, 0f, 0f, h.toFloat(),
            HomePalette.edges,
            floatArrayOf(0f, 0.14f, 0.28f, 0.46f, 0.72f, 1f), Shader.TileMode.CLAMP)
    }

    override fun onDraw(canvas: Canvas) {
        canvas.drawPaint(side)
        canvas.drawPaint(edges)
        if (dim.alpha != 0) canvas.drawPaint(dim)
    }
}

/** An original dusk scene for cabinets with no artwork. Build it once, in 180-line pixels. */
private class ArcadeSkyline(seed: Int) {
    private val ink = Paint()
    private val stars = Path()
    private val sun = Path()
    private val ridge = Path()
    private val city = Path()
    private val windows = Path()
    private val ripples = Path()
    private val sky = Paint()
    private val sunset = Paint()
    private val motif = ArcadeMotif.forSeed(seed)
    init {
        val random = Random(seed)
        val solid = motif == ArcadeMotif.Moon || motif == ArcadeMotif.Gem
        sky.shader = RadialGradient(0f, 84f, 136f,
            intArrayOf(motif.horizon, motif.dusk, 0xff292929.toInt(), LunetStyle.background),
            floatArrayOf(0f, 0.29f, 0.64f, 1f), Shader.TileMode.CLAMP)
        sunset.shader = LinearGradient(0f, 35f, 0f, 92f, LunetStyle.accentStrong, LunetStyle.muted, Shader.TileMode.CLAMP)
        repeat(76) {
            val x = random.nextInt(-133, 106).toFloat()
            val y = random.nextInt(13, 72).toFloat()
            if (x * x + (y - 64f) * (y - 64f) > 1100f) {
                stars.addRect(x, y, x + 1, y + 1, Path.Direction.CW)
                if (it % 9 == 0) {
                    stars.addRect(x - 1, y, x + 2, y + 1, Path.Direction.CW)
                    stars.addRect(x, y - 2, x + 1, y + 3, Path.Direction.CW)
                }
            }
        }
        for (y in -29..29) {
            if (!solid && y > 0 && y % 6 < 1 + y / 10) continue
            val w = if (motif == ArcadeMotif.Gem) (30 - abs(y)).toFloat()
                else sqrt((900 - y * y).toFloat()).toInt().toFloat()
            val offset = y + 7
            if (motif == ArcadeMotif.Moon && abs(offset) < 24) {
                val half = sqrt((576 - offset * offset).toFloat()).toInt().toFloat()
                if (9 - half > -w) sun.addRect(-w, y + 64f, minOf(w, 9 - half), y + 65f, Path.Direction.CW)
                if (9 + half < w) sun.addRect(9 + half, y + 64f, w, y + 65f, Path.Direction.CW)
            } else sun.addRect(-w, y + 64f, w, y + 65f, Path.Direction.CW)
        }
        // Stepped hills flank the sun. Keep the central valley clear for the reflection.
        var peak = 80
        for (x in -240..140 step 2) {
            peak = (peak + random.nextInt(-2, 3)).coerceIn(68, 84)
            val top = maxOf(peak, 100 - abs(x) / 2)
            ridge.addRect(x.toFloat(), top.toFloat(), x + 2f, 101f, Path.Direction.CW)
        }
        var x = -224
        while (x < 128) {
            val w = random.nextInt(3, 9)
            val tall = random.nextInt(5) == 0
            val h = if (tall) random.nextInt(18, 37) else random.nextInt(4, 19)
            val top = 101f - minOf(h, 3 + abs(x) / 2)
            city.addRect(x.toFloat(), top, x + w.toFloat(), 102f, Path.Direction.CW)
            if (tall) city.addRect(x + 1f, top - 5f, x + 2f, top, Path.Direction.CW)
            for (y in top.toInt() + 2 until 100 step 3) {
                if (random.nextBoolean()) windows.addRect(x + 1f, y.toFloat(), x + 2f, y + 1f, Path.Direction.CW)
            }
            x += w
        }
        repeat(44) {
            val y = random.nextInt(103, 143)
            val start = random.nextInt(84 - y, y - 84)
            ripples.addRect(start.toFloat(), y.toFloat(), start + random.nextInt(2, 15).toFloat(), y + 1f, Path.Direction.CW)
        }
    }

    fun draw(canvas: Canvas, width: Int, height: Int) {
        val save = canvas.save()
        canvas.translate(width * 0.73f, 0f)
        canvas.scale(height / 180f, height / 180f)
        canvas.drawPaint(sky)
        ink.color = 0xbfffffff.toInt()
        canvas.drawPath(stars, ink)
        canvas.drawPath(sun, sunset)
        if (motif == ArcadeMotif.Orbit) {
            canvas.save()
            canvas.rotate(-23f, 0f, 64f)
            ink.color = LunetStyle.accent
            canvas.drawOval(-57f, 60f, 57f, 68f, ink)
            canvas.restore()
        }
        ink.color = LunetStyle.border
        canvas.drawPath(ridge, ink)
        ink.color = LunetStyle.panel
        canvas.drawPath(city, ink)
        ink.color = LunetStyle.secondary
        canvas.drawPath(windows, ink)
        ink.color = 0xff202020.toInt()
        val span = width * 180f / height.coerceAtLeast(1)
        canvas.drawRect(-span, 102f, span, 180f, ink)
        ink.color = LunetStyle.secondary
        ink.alpha = 140
        canvas.drawPath(ripples, ink)
        canvas.restoreToCount(save)
    }
}
