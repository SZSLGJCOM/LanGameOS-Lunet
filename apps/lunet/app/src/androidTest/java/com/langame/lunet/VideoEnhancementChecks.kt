package com.langame.lunet

import android.app.Instrumentation
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Paint
import android.hardware.DataSpace
import android.os.Handler
import android.os.HandlerThread
import android.view.PixelCopy
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.widget.FrameLayout
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.math.abs

/** Real OES/GLES/Surface pixel checks. Canvas supplies known source pixels; no hardware decoder,
 * network, physical scanout or frame-rate qualification is claimed by this fixture. */
internal fun verifyVideoEnhancement(instrumentation: Instrumentation): String {
    val target = VideoTarget("video/avc", 64, 64, 60, 1)
    check(!VideoEnhancement.OFF.enabledFor(target))
    check(VideoEnhancement.SHARPEN.enabledFor(target))
    check(!VideoEnhancement.SHARPEN.enabledFor(target.copy(mediaProfile = HDR_PROFILE)))
    val activity = launchProbeActivity(instrumentation)
    lateinit var container: FrameLayout
    val callbacks = HandlerThread("lunet-enhancement-fixture").apply { start() }
    val handler = Handler(callbacks.looper)
    val preferences = activity.getSharedPreferences("playback", 0)
    val previous = preferences.getString("enhancement", null)
    try {
        preferences.edit().putString("enhancement", VideoEnhancement.SHARPEN.name).commit()
        check(PlaybackPreferences(activity).enhancement == VideoEnhancement.SHARPEN)
        preferences.edit().putString("enhancement", "unknown").commit()
        check(PlaybackPreferences(activity).enhancement == VideoEnhancement.OFF)
        val playback = PlaybackPreferences(activity)
        instrumentation.onMainChecked("Open spatial sharpening preferences") { playback.show(activity) {} }
        clickLunetDialog(instrumentation, "空间锐化 · 关闭")
        clickLunetDialog(instrumentation, "清晰增强")
        check(playback.enhancement == VideoEnhancement.SHARPEN)
        instrumentation.onMainChecked("Create enhancement fixture stage") {
            container = FrameLayout(activity)
            activity.setContentView(container)
        }
        repeat(3) { generation ->
            val created = CountDownLatch(1)
            val destroyed = CountDownLatch(1)
            lateinit var view: SurfaceView
            instrumentation.onMainChecked("Create enhancement fixture Surface") {
                view = SurfaceView(activity)
                view.holder.addCallback(object : SurfaceHolder.Callback {
                    override fun surfaceCreated(holder: SurfaceHolder) = Unit
                    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) { created.countDown() }
                    override fun surfaceDestroyed(holder: SurfaceHolder) { destroyed.countDown() }
                })
                container.addView(view, FrameLayout.LayoutParams(64, 64))
            }
            check(created.await(5, TimeUnit.SECONDS)) { "Fixture Surface never became available" }
            val renderer = EnhancedVideoSurface.create(view.holder.surface, target, VideoEnhancement.SHARPEN, handler)
            try {
                if (generation == 0) verifyEnhancementColorOnCurrentContext()
                check(!renderer.presentLatest()) { "No input must not fabricate a frame" }
                val canvas = renderer.decoderSurface.lockCanvas(null)
                try {
                    // Software Canvas leaves UNKNOWN on this device. This fixture owns its
                    // sRGB Color.rgb pixels, so tag the producer explicitly before queuing.
                    // The separate queued fixture verifies UNKNOWN is still rejected.
                    check(NativeBridge.configureEnhancementOutputSrgb(renderer.decoderSurface) == DataSpace.DATASPACE_SRGB)
                    val paint = Paint().apply { isAntiAlias = false }
                    // Flat fields stay exact; a modest gray step exposes the actual sharpening pass.
                    canvas.drawColor(Color.rgb(102, 102, 102))
                    paint.color = Color.rgb(153, 153, 153); canvas.drawRect(32f, 0f, 64f, 64f, paint)
                    paint.color = Color.RED; canvas.drawRect(0f, 0f, 16f, 16f, paint)
                    paint.color = Color.GREEN; canvas.drawRect(48f, 48f, 64f, 64f, paint)
                } finally { renderer.decoderSurface.unlockCanvasAndPost(canvas) }
                val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(3)
                while (!renderer.presentLatest()) {
                    check(System.nanoTime() < deadline) { "OES input was never submitted" }
                    Thread.sleep(2)
                }
                check(renderer.submittedFrames == 1L)
                check(!renderer.presentLatest()) { "No new source must not duplicate submissions" }
                val bitmap = Bitmap.createBitmap(64, 64, Bitmap.Config.ARGB_8888)
                try {
                    val copied = CountDownLatch(1)
                    var status = -1
                    PixelCopy.request(view, bitmap, { status = it; copied.countDown() }, handler)
                    check(copied.await(3, TimeUnit.SECONDS) && status == PixelCopy.SUCCESS) { "Window pixels unavailable: $status" }
                    fun red(x: Int, y: Int) = Color.red(bitmap.getPixel(x, y))
                    check(abs(red(20, 32) - 102) <= 2 && abs(red(44, 32) - 153) <= 2) { "Sharpening changed a flat field" }
                    check(red(31, 32) < red(20, 32) && red(32, 32) > red(44, 32)) { "Actual pixels do not show spatial sharpening" }
                    check(Color.red(bitmap.getPixel(8, 8)) > 245 && Color.green(bitmap.getPixel(56, 56)) > 245) { "OES transform changed orientation" }
                    if (generation == 0) {
                        checkNotNull(activity.getExternalFilesDir(null)).resolve("lunet-spatial-sharpening.png").outputStream().use {
                            check(bitmap.compress(Bitmap.CompressFormat.PNG, 100, it))
                        }
                    }
                } finally { bitmap.recycle() }
            } finally {
                renderer.close()
                instrumentation.onMainChecked("Destroy enhancement fixture Surface") { container.removeView(view) }
                check(destroyed.await(5, TimeUnit.SECONDS)) { "Fixture Surface was not destroyed" }
            }
        }
        return "Real OES→GLES→Surface pixels: flat-field preservation, gray-edge sharpening, orientation, no duplicate frame, and 3 renderer/output-Surface release/recreate cycles passed. Actual non-encoding framebuffer/sRGB shader checks passed for sRGB, SMPTE170M and linear inputs; unknown/P3/HDR metadata and API29–32 rejected. Production settings interaction, preference persistence/unknown fallback and HDR/off bypass passed. Fixture pixels only; no decoder, network, physical scanout or performance claim.\n"
    } finally {
        preferences.edit().apply { if (previous == null) remove("enhancement") else putString("enhancement", previous) }.commit()
        callbacks.quitSafely(); callbacks.join(1_000)
        check(!callbacks.isAlive) { "Enhancement fixture callback thread retained" }
        instrumentation.onMainChecked("Close enhancement fixture") { activity.finish() }
    }
}
