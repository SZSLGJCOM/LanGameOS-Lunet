package com.langame.lunet

import android.app.Activity
import android.graphics.Bitmap
import android.os.Handler
import android.os.Looper
import android.view.PixelCopy
import android.view.Surface
import android.widget.Toast
import java.util.Locale

/** Opt-in, one outstanding copy of the stream's own video surface. No display
 * capture permission, uploaded pixels, generated input or background service. */
internal class StreamResponseProbe private constructor(
    private val activity: Activity,
    private val player: StreamVideoPlayer,
    private val surface: Surface,
    private val current: () -> Boolean,
    private val run: StreamResponse,
) : Runnable {
    private val main = Handler(Looper.getMainLooper())
    private val bitmap = Bitmap.createBitmap(100, 10, Bitmap.Config.ARGB_8888)
    private val tiles = IntArray(5)
    private var started = false
    private var deadline = System.nanoTime() + 8_000_000_000L

    private fun active(): Boolean {
        if (player.response.get() === run && !activity.isDestroyed && !activity.isFinishing &&
            surface.isValid && current() && player.hasPresentedFrame()) return true
        stop()
        return false
    }

    private fun stop(message: String? = null) {
        bitmap.recycle()
        if (player.response.compareAndSet(run, null) && message != null) tell(activity, message)
    }

    override fun run() {
        if (!active()) return
        val requested = System.nanoTime()
        if (requested >= deadline) {
            if (!started) return stop(uiText(R.string.stream_response_target_missing))
            run.finish()
            bitmap.recycle()
            tell(activity, uiText(R.string.stream_response_test_complete, HomeUiText.pictureSettings))
            return
        }
        try {
            PixelCopy.request(surface, bitmap, { code ->
                val received = System.nanoTime()
                if (!active()) return@request
                if (code != PixelCopy.SUCCESS) return@request stop(uiText(R.string.stream_response_read_failed))
                for (i in tiles.indices) tiles[i] = bitmap.getPixel(30 + 10 * i, 5)
                val marker = StreamResponse.classify(tiles)
                if (started && marker == StreamResponse.Marker.UNKNOWN)
                    return@request stop(uiText(R.string.stream_response_target_lost))
                run.observe(marker, requested, received)
                if (!started && run.ready(received)) {
                    started = true
                    deadline = received + 30_000_000_000L
                    tell(activity, uiText(R.string.stream_response_target_found))
                }
                main.postDelayed(this, 8L)
            }, main)
        } catch (_: IllegalArgumentException) {
            stop(uiText(R.string.stream_response_changed))
        }
    }

    companion object {
        private fun tell(activity: Activity, message: String) =
            Toast.makeText(activity, message, Toast.LENGTH_LONG).show()

        private fun describe(report: StreamResponse.Report): String {
            fun ms(n: Double) = String.format(Locale.ROOT, "%.1f ms", n)
            val counts = uiText(R.string.stream_response_matched, report.pairs, report.presses)
            return when {
                report.pairs != report.presses -> uiText(R.string.stream_response_unmatched, counts)
                report.p50Ms == null -> uiText(R.string.stream_response_too_few, counts)
                else -> uiText(R.string.stream_response_summary, counts, ms(report.p50Ms)) +
                    (report.p95Ms?.let(::ms) ?: uiText(R.string.stream_response_p95_requirement))
            }
        }

        fun addTo(sheet: LunetSheet, activity: Activity, player: StreamVideoPlayer, surface: Surface, current: () -> Boolean) {
            val previous = player.response.get()
            val result = previous?.result
            if (previous != null && result == null) {
                sheet.action(uiText(R.string.stream_response_stop), description = uiText(R.string.stream_response_stop_hint)) {
                    player.response.compareAndSet(previous, null)
                }
                return
            }
            if (result != null) sheet.text(uiText(R.string.stream_response_measure_scope) + describe(result) +
                uiText(R.string.stream_response_measure_overhead))
            val busy = player.currentCheck()?.let { it.report == null } == true
            sheet.action(uiText(R.string.stream_response_measure), enabled = current() && !busy && player.hasPresentedFrame(),
                description = uiText(R.string.stream_response_requirements)) {
                LunetSheet(activity, uiText(R.string.stream_response_measure))
                    .text(uiText(R.string.stream_response_prepare))
                    .text(uiText(R.string.stream_response_instructions))
                    .action(uiText(R.string.stream_response_start)) {
                        val next = StreamResponse()
                        if (current() && player.hasPresentedFrame() && player.response.compareAndSet(previous, next)) {
                            StreamResponseProbe(activity, player, surface, current, next).run()
                        } else tell(activity, uiText(R.string.stream_response_invalidated))
                    }
                    .action(uiText(R.string.action_cancel)) {}.show()
            }
        }
    }
}
