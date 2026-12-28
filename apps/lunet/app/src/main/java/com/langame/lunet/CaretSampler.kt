package com.langame.lunet

import android.graphics.Bitmap
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.SystemClock
import android.view.PixelCopy
import android.view.SurfaceView
import kotlin.math.roundToInt

/**
 * Observe the underlying video buffer, never the whole Android window or the IME.
 * One request at a time, with a reusable downsampled buffer. No pixels leave the process.
 */
internal class CaretSampler(
    private val picture: SurfaceView,
    private val position: () -> CaretHit?,
    private val found: (CaretHit) -> Unit,
) {
    private val main = Handler(Looper.getMainLooper())
    private val thread = HandlerThread("LunetCaret", android.os.Process.THREAD_PRIORITY_BACKGROUND)
    private val worker = Handler(thread.apply { start() }.looper)
    private val detector = CaretDetector()
    private var bitmap: Bitmap? = null
    private var pixels = IntArray(0)
    private var closed = false
    private var lastEdit = -1000L
    private val sample = Runnable { capture() }

    init { main.post(sample) }

    fun edited() { lastEdit = SystemClock.uptimeMillis() }

    fun close() {
        closed = true
        main.removeCallbacks(sample)
        // An in-flight copy retains its destination until completion. Never recycle it underneath the GPU.
        thread.quitSafely()
    }

    private fun capture() {
        if (closed) return
        val surface = picture.holder.surface
        val w = picture.width
        val h = picture.height
        if (!picture.isShown || !surface.isValid || w < 1 || h < 1) {
            main.postDelayed(sample, 450L)
            return
        }
        val ratio = minOf(1f, 960f / maxOf(w, h))
        val width = (w * ratio).roundToInt().coerceAtLeast(1)
        val height = (h * ratio).roundToInt().coerceAtLeast(1)
        val hint = position()
        val typing = SystemClock.uptimeMillis() - lastEdit < 820L
        worker.post {
            val image = bitmap?.takeIf { it.width == width && it.height == height }
                ?: Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888).also {
                    bitmap = it
                    pixels = IntArray(width * height)
                }
            try {
                PixelCopy.request(surface, image, { status ->
                    if (status == PixelCopy.SUCCESS) {
                        image.getPixels(pixels, 0, width, 0, 0, width, height)
                        val hit = detector.detect(pixels, width, height, hint?.x, hint?.y, typing)
                        complete(hit, 230L)
                    } else {
                        detector.reset()
                        complete(null, 800L)
                    }
                }, worker)
            } catch (_: IllegalArgumentException) {
                // Surface destruction can race the request.
                detector.reset()
                complete(null, 800L)
            }
        }
    }

    private fun complete(hit: CaretHit?, delay: Long) {
        main.post {
            if (!closed) {
                if (hit != null) found(hit)
                main.postDelayed(sample, delay)
            }
        }
    }
}
