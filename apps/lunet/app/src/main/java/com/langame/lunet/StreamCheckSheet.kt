package com.langame.lunet

import android.app.Activity
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import java.util.Locale

internal object StreamCheckSheet {
    fun addTo(sheet: LunetSheet, activity: Activity, player: StreamVideoPlayer, bitrateBps: Long,
              canAdjust: Boolean, trial: StreamCheck.Limits?, current: () -> Boolean,
              apply: (StreamCheck.Limits?) -> Unit) {
        val check = player.currentCheck()
        val report = check?.report
        val busy = check != null && report == null
        val readingButtons = player.response.get()?.let { it.result == null } == true
        fun tell(text: String) = Toast.makeText(activity, text, Toast.LENGTH_LONG).show()
        sheet.section(uiText(R.string.stream_measurements))
        if (check != null && report != null) {
            sheet.action(uiText(R.string.stream_view_sample), description = report.observation) {
                val details = LunetSheet(activity, uiText(R.string.stream_measurements))
                    .text(check.target.label)
                    .apply {
                        val soc = if (android.os.Build.VERSION.SDK_INT >= 31) android.os.Build.SOC_MODEL else android.os.Build.HARDWARE
                        check.decoder?.let { text("$soc · $it") }
                    }
                    .text(describe(report))
                    .text(report.observation)
                    .text(uiText(R.string.stream_sample_scope))
                val limits = report.trial
                if (limits != null && canAdjust) {
                    details.action(uiText(R.string.stream_try_lower), description = label(limits) +
                        uiText(R.string.stream_try_lower_hint)) {
                        if (current() && player.currentCheck() === check && player.currentTarget() == check.target)
                            apply(limits)
                        else tell(uiText(R.string.stream_sample_changed))
                    }
                }
                details.action(uiText(R.string.stream_view_battery)) { HandheldPowerSheet.showSensors(activity) }
                details.show()
            }
        }
        sheet.action(uiText(if (busy) R.string.stream_sampling else R.string.stream_start_sample),
            enabled = !busy && !readingButtons && player.hasPresentedFrame(),
            description = uiText(R.string.stream_sample_hint, HomeUiText.pictureSettings)) {
            if (current()) {
                val sample = player.startCheck()
                if (sample == null) tell(uiText(R.string.stream_sample_wait))
                else {
                    tell(uiText(R.string.stream_sampling_now))
                    Handler(Looper.getMainLooper()).postDelayed({
                        if (current() && !activity.isDestroyed && !activity.isFinishing) {
                            if (player.finishCheck(sample, bitrateBps)) tell(uiText(R.string.stream_sample_complete, HomeUiText.pictureSettings))
                            else tell(uiText(R.string.stream_sample_changed))
                        }
                    }, StreamCheck.DURATION_MS)
                }
            }
        }
        if (trial != null) sheet.action(uiText(R.string.stream_restore_quality), enabled = canAdjust,
            description = uiText(R.string.stream_trial_limit) + label(trial)) {
            if (current()) apply(null)
        }
    }

    private fun label(value: StreamCheck.Limits) =
        "${value.width} × ${value.height} · ${value.fps} FPS · ${StreamHudFormat.bitrate(value.bitrateBps / 1000)}"

    private fun describe(sample: StreamCheck.Report): String = with(sample) {
        fun number(n: Double) = String.format(Locale.ROOT, "%.1f", n)
        fun pair(data: StreamCheck.Sample?) = data?.let { uiText(R.string.stream_sample_percentiles, number(it.p50Ms), number(it.p95Ms), it.count) }
            ?: uiText(R.string.stream_sample_too_small)
        val payload = payloadMbps?.let { "${number(it)} Mbps" } ?: "—"
        uiText(R.string.stream_sample_received, number(seconds), received ?: "—", payload) +
            uiText(R.string.stream_sample_drops, hostDrops ?: "—", queuedDrops ?: "—") +
            uiText(R.string.stream_sample_lost, lost ?: "—", late ?: "—") +
            uiText(R.string.stream_sample_decode, pair(decode)) +
            uiText(R.string.stream_sample_surface_interval, pair(surface), pair(interval))
    }
}
