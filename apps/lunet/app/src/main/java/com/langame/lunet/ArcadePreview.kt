package com.langame.lunet

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Rect
import android.os.Handler
import android.os.Looper
import android.util.AtomicFile
import android.util.Log
import android.util.LruCache
import android.view.PixelCopy
import android.view.SurfaceHolder
import android.view.ViewTreeObserver
import android.widget.ImageView
import java.io.File
import java.io.IOException
import java.util.concurrent.Executors
import kotlin.math.roundToInt

/** Match Frame.viewport in arcade/av.rs. The surface includes the presenter's #101014 bars.
 * The side and top samples distinguish its 4:3 and rotated 3:4 viewports without cropping
 * dark parts of a game to an arbitrary bounding box. */
internal fun cropArcadePreview(frame: Bitmap): Bitmap? {
    val w = frame.width
    val h = frame.height
    if (minOf(w, h) < 4) return null
    val wide = minOf(w, h * 4 / 3)
    val tall = minOf(h, w * 4 / 3)
    fun clear(x: Int, y: Int) = frame.getPixel(x, y) == 0xff101014.toInt()
    val x = (w - wide) / 2 + wide / 12
    val y = (h - tall) / 2 + tall / 12
    val sideBars = (2..6).all { clear(x, h * it / 8) && clear(w - x - 1, h * it / 8) }
    val topBars = (2..6).all { clear(w * it / 8, y) && clear(w * it / 8, h - y - 1) }
    if (sideBars && topBars && clear(w / 2, h / 2)) return null
    val portrait = if (w > h) sideBars else !topBars
    val width = if (portrait) tall * 3 / 4 else wide
    val height = if (portrait) tall else wide * 3 / 4
    return Bitmap.createBitmap(frame, (w - width) / 2, (h - height) / 2, width, height)
}

/** A boot self-test can leave only a few letters on an otherwise black screen. */
internal fun Bitmap.hasArcadePicture(): Boolean {
    var lit = 0
    for (row in 0 until 15) for (column in 0 until 20) {
        val pixel = getPixel((2 * column + 1) * width / 40, (2 * row + 1) * height / 30)
        if (maxOf(Color.red(pixel), Color.green(pixel), Color.blue(pixel)) >= 32) lit++
        if (lit >= 9) return true
    }
    return false
}

internal data class ArcadeArt(val poster: Bitmap?, val frame: Bitmap?) {
    val portrait get() = poster ?: frame
    val landscape get() = frame ?: poster
}

/** A disposable, local cover. Only the emulator surface is sampled, never the window or overlays. */
internal object ArcadePreviews {
    private var posters: ArcadePosters? = null
    private val main = Handler(Looper.getMainLooper())
    private val worker = Executors.newSingleThreadExecutor { Thread(it, "lunet-arcade-previews") }
    private val covers = object : LruCache<String, Bitmap>(8 * 1024 * 1024) {
        override fun sizeOf(key: String, value: Bitmap) = value.allocationByteCount
    }

    private fun file(context: Context, game: ArcadeGame) = File(context.cacheDir, "arcade-previews/${game.id}.jpg")

    fun capture(context: Context, game: ArcadeGame, holder: SurfaceHolder) {
        val surface = holder.surface
        val frame = holder.surfaceFrame
        if (!surface.isValid || frame.isEmpty) return
        val scale = minOf(1f, 640f / maxOf(frame.width(), frame.height()))
        val target = Bitmap.createBitmap((frame.width() * scale).roundToInt().coerceAtLeast(1),
            (frame.height() * scale).roundToInt().coerceAtLeast(1), Bitmap.Config.ARGB_8888)
        val app = context.applicationContext
        try {
            PixelCopy.request(surface, target, { result ->
                if (result == PixelCopy.SUCCESS) worker.execute {
                    val art = cropArcadePreview(target)?.takeIf { it.hasArcadePicture() } ?: return@execute
                    covers.put(game.id, art)
                    write(file(app, game), art)
                }
            }, main)
        } catch (_: IllegalArgumentException) {
            // A surface can disappear during a display change. Keep the previous preview.
        }
    }

    private fun write(path: File, bitmap: Bitmap) {
        val image = AtomicFile(path)
        try {
            val out = image.startWrite()
            if (bitmap.compress(Bitmap.CompressFormat.JPEG, 90, out)) image.finishWrite(out)
            else image.failWrite(out)
        } catch (e: IOException) {
            Log.w("ArcadePreviews", "Cannot cache arcade art", e)
        }
    }

    private fun store(context: Context) = posters ?: ArcadePosters(context.applicationContext).also { posters = it }

    fun peek(game: ArcadeGame) = ArcadeArt(
        covers.get(game.wallKey) ?: posters?.peek(game), covers.get(game.id)
    )

    /** All user cover reads and writes share the preview worker. */
    fun setCover(context: Context, game: ArcadeGame, uri: android.net.Uri?, done: (Boolean) -> Unit) {
        val app = context.applicationContext
        worker.execute {
            val file = ArcadeCoverFile(app.filesDir, game)
            val success = try {
                if (uri == null) {
                    file.clear()
                    covers.remove(game.wallKey)
                } else {
                    val source = android.graphics.ImageDecoder.createSource(app.contentResolver, uri)
                    covers.put(game.wallKey, file.replace(source))
                }
                true
            } catch (_: IOException) {
                false
            } catch (_: SecurityException) {
                false
            }
            main.post { done(success) }
        }
    }

    fun refresh(context: Context, entry: String, done: (Boolean) -> Unit) {
        store(context).load(entry, refresh = true) { done(it != null) }
    }

    fun trimMemory() {
        posters?.trimMemory()
        covers.evictAll()
    }

    /** Screenshots stay local and are never held up by a remote poster request. */
    fun load(context: Context, game: ArcadeGame, preferFrame: Boolean = false, ready: (ArcadeArt) -> Unit): AutoCloseable {
        val app = context.applicationContext
        val store = store(app)
        val initial = peek(game)
        var active = true
        var pending: AutoCloseable? = null
        ready(initial)
        worker.execute {
            val source = file(app, game)
            val frame = initial.frame ?: if (source.isFile) {
                BitmapFactory.decodeFile(source.path)?.takeIf { it.hasArcadePicture() }
            } else null
            val picked = if (preferFrame && frame != null) null else
                covers.get(game.wallKey) ?: ArcadeCoverFile(app.filesDir, game).read()?.also { covers.put(game.wallKey, it) }
            main.post {
                if (!active) return@post
                // A pause can supersede a queued disk read.
                val current = covers.get(game.id) ?: frame?.also { covers.put(game.id, it) }
                val art = ArcadeArt(picked ?: store.peek(game) ?: initial.poster, current)
                if (art != initial) ready(art)
                val entry = game.poster ?: return@post
                if (art.poster != null || preferFrame && current != null) return@post
                pending = store.load(entry) { image ->
                    if (active && image != null) ready(ArcadeArt(image, covers.get(game.id) ?: current))
                }
            }
        }
        return AutoCloseable {
            active = false
            pending?.close()
        }
    }
}

/** Only visible tiles subscribe to artwork. Cabinets show a player's own frame when available. */
internal class ArcadePreview(
    context: Context, private val game: ArcadeGame, private val card: Boolean = false,
) : ImageView(context) {
    private val placeholder = CoverDrawable(game.wallKey)
    private val viewport = Rect()
    private val scroll = ViewTreeObserver.OnScrollChangedListener { updateVisibility() }
    private var request: AutoCloseable? = null
    private var art: ArcadeArt? = null
    val hasPoster get() = art?.poster != null
    val artwork get() = art?.landscape
    var onLoaded: ((Bitmap) -> Unit)? = null
    var onPoster: ((Boolean) -> Unit)? = null
    init {
        scaleType = ScaleType.CENTER_CROP
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        background = LunetStyle.shape(context, LunetStyle.glass, HomeWall.CARD_RADIUS_DP, android.graphics.Color.TRANSPARENT)
        clipToOutline = true
    }

    private fun bind() {
        val image = art ?: return
        val bitmap = if (card) image.portrait else image.landscape
        when {
            bitmap == null -> setImageDrawable(null)
            card && image.poster != null -> showPoster(bitmap)
            else -> {
                scaleType = ScaleType.CENTER_CROP
                setImageBitmap(bitmap)
            }
        }
        onPoster?.invoke(hasPoster)
    }

    private fun release() {
        request?.close()
        request = null
        art = null
        setImageDrawable(null)
        onPoster?.invoke(false)
    }

    fun reload() {
        release()
        updateVisibility()
        invalidate()
    }

    private fun updateVisibility() {
        if (!isAttachedToWindow) return
        if (!getLocalVisibleRect(viewport)) {
            if (request != null) release()
        } else if (request == null) {
            request = ArcadePreviews.load(context, game, preferFrame = !card) { image ->
                art = image
                bind()
                image.landscape?.let { onLoaded?.invoke(it) }
            }
        }
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        viewTreeObserver.addOnScrollChangedListener(scroll)
    }

    override fun onDetachedFromWindow() {
        viewTreeObserver.removeOnScrollChangedListener(scroll)
        release()
        super.onDetachedFromWindow()
    }

    override fun onDraw(canvas: Canvas) {
        if (request == null) updateVisibility()
        if (drawable == null) {
            placeholder.setBounds(0, 0, width, height)
            placeholder.draw(canvas)
        } else super.onDraw(canvas)
    }
}
