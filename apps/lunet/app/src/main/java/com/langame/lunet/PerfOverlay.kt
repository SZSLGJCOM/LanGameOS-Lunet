package com.langame.lunet

import android.app.Activity
import android.app.Dialog
import android.view.MotionEvent
import org.json.JSONObject
import java.util.Locale

/** In-game strip. Copy-path accounting belongs in the opt-in live diagnostic sheet. */
internal class PerfOverlay(
    private val activity: Activity,
    private val sampler: PerfSampler,
    openSettings: () -> Unit,
) : HudOverlay(activity, streaming = false) {
    private val show: (PerfSampler.Reading) -> Unit = { strip.render(it.hud(), it.frameTimesUs) }
    private var diagnostics: Dialog? = null
    private val location = IntArray(2)
    private var gearPressed = false
    init {
        gear.contentDescription = uiText(R.string.hud_graphics_settings)
        gear.tooltipText = gear.contentDescription
        gear.setOnClickListener { openSettings() }
        setOnApplyWindowInsetsListener { _, insets ->
            val params = layoutParams as LayoutParams
            val safe = insets.safeWindowInsets(includeIme = false)
            if (params.leftMargin != safe.left || params.topMargin != safe.top ||
                params.rightMargin != safe.right || params.bottomMargin != safe.bottom) {
                params.setMargins(safe.left, safe.top, safe.right, safe.bottom)
                layoutParams = params
            }
            insets
        }
    }

    fun applySettings(settings: HudSettings) {
        sampler.needsGraph = settings.showGraph
        sampler.needsGpu = settings.mode in listOf(HudMode.Standard, HudMode.Pro) && HudMetric.Gpu !in settings.hidden
        if (settings.mode == HudMode.Off) {
            sampler.unlisten(show)
            visibility = GONE
            return
        }
        configure(settings)
        if (sampler.last == null) strip.render(HudReading(), intArrayOf())
        sampler.listen(show)
    }

    /** Capture only a gesture begun on ⚙. All telemetry pixels pass through to game input. */
    fun consumeGearTouch(event: MotionEvent): Boolean {
        if (event.actionMasked == MotionEvent.ACTION_DOWN) {
            gearPressed = false
            if (!gear.isShown) return false
            gear.getLocationOnScreen(location)
            gearPressed = event.rawX >= location[0] && event.rawX < location[0] + gear.width &&
                event.rawY >= location[1] && event.rawY < location[1] + gear.height
        }
        if (!gearPressed) return false
        val copy = MotionEvent.obtain(event)
        try {
            copy.setLocation(event.rawX - location[0], event.rawY - location[1])
            gear.dispatchTouchEvent(copy)
        } finally {
            copy.recycle()
        }
        if (event.actionMasked == MotionEvent.ACTION_UP || event.actionMasked == MotionEvent.ACTION_CANCEL) {
            gearPressed = false
        }
        return true
    }

    fun showDiagnostics(): Dialog {
        fun readout() = LunetStyle.text(activity, uiText(R.string.hud_sampling), 14f).apply {
            setPadding(dp(12), dp(6), dp(12), dp(6))
            setLineSpacing(dp(5).toFloat(), 1f)
        }
        val summary = readout()
        val transfers = readout()
        val update: (PerfSampler.Reading) -> Unit = {
            summary.text = SessionHudFormat.compact(it.hud())
            transfers.text = format(it.values).replace("  ", "\n")
        }
        val sheet = LunetSheet(activity, uiText(R.string.hud_performance_details), compact = true)
            .section(uiText(R.string.hud_current))
            .view(summary)
            .section(uiText(R.string.hud_transport))
            .view(transfers)
            .text(uiText(R.string.hud_submit_hint))
            .onClosing { sampler.diagnostics = false; sampler.unlisten(update); diagnostics = null }
        sampler.diagnostics = true
        sampler.listen(update)
        return sheet.show().also { diagnostics = it }
    }

    fun stop() {
        gearPressed = false
        diagnostics?.dismiss()
        sampler.needsGraph = false
        sampler.unlisten(show)
        visibility = GONE
    }

    companion object {

        fun format(reading: JSONObject): String {
            fun dbl(key: String): Double? =
                if (reading.isNull(key) || !reading.has(key)) null else reading.getDouble(key)
            fun intVal(key: String): Int? =
                if (reading.isNull(key) || !reading.has(key)) null else reading.getInt(key)
            val base = formatValues(
                fps = dbl("fps"),
                fpsCap = intVal("fpsCap"),
                low1Fps = dbl("low1Fps"),
                dmabufRatio = dbl("dmabufRatio"),
                cpuPercent = dbl("cpuPercent"),
                gpuPercent = dbl("gpuPercent"),
                gpuClockMhz = intVal("gpuClockMhz"),
                gpuLoadRestricted = reading.optBoolean("gpuLoadRestricted"),
                gpuActiveMcyPerSec = dbl("gpuActiveMcyPerSec"),
                gpuEstimatedPercent = dbl("gpuEstimatedPercent"),
                gpuClockRestricted = reading.optBoolean("gpuClockRestricted"),
                socTempC = dbl("socTempC"),
                batteryTempC = dbl("batteryTempC"),
                thermalHeadroom = dbl("thermalHeadroom"),
                frameGenMultiplier = intVal("frameGenMultiplier"),
                frameGenBaseFps = dbl("frameGenBaseFps"),
            )
            val copies = reading.optJSONObject("frameCopies") ?: return base
            return uiText(R.string.hud_submission, base) + "\n" + formatFrameCopies(
                copies.getLong("total"), copies.getLong("direct"), copies.getLong("gpuBlit"),
                copies.getLong("cpu"), copies.getLong("unknown"), copies.getLong("synth"),
                copies.optString("fallbackReason"), copies.optString("hostExportEnd"),
            )
        }

        internal fun formatFrameCopies(total: Long, direct: Long, gpu: Long, cpu: Long, unknown: Long,
                                       synth: Long, reason: String?, end: String?): String {
            val share = if (total > 0) String.format(Locale.ROOT, "%.0f%%", direct * 100.0 / total) else "—"
            val reasonText = when (reason) {
                "format_mismatch" -> uiText(R.string.hud_format_mismatch)
                "render_import_failed" -> uiText(R.string.hud_import_failed)
                "framegen_history" -> uiText(R.string.hud_history_copy)
                "producer_unreported", "producer_unknown" -> uiText(R.string.hud_copy_unreported)
                "shm-egl" -> uiText(R.string.hud_shared_memory)
                "cpu", "ahb-alloc-cpu", "producer_cpu_copy" -> uiText(R.string.hud_cpu_copy)
                "dmabuf-egl", "dmabuf-vk", "ahb-alloc-gpu", "ahb-import-cfh", "ahb-pool-share-fd",
                "ahb-vk", "producer_gpu_blit" -> uiText(R.string.hud_gpu_copy)
                "presenter_unknown" -> uiText(R.string.hud_unknown_presenter)
                else -> null
            }
            val endText = when (end) {
                "eof" -> uiText(R.string.hud_producer_disconnected)
                "truncated_eof" -> uiText(R.string.hud_producer_interrupted)
                "bye", "shutdown" -> uiText(R.string.hud_closed)
                "peer_error", "socket_error", "protocol" -> uiText(R.string.hud_error)
                else -> null
            }
            return buildString {
                append(uiText(R.string.hud_frame_counts, total, direct, share, gpu, cpu, unknown))
                if (synth > 0) append(uiText(R.string.hud_generated_count, synth))
                if (reasonText != null) append(uiText(R.string.hud_fallback_reason, reasonText))
                if (endText != null) append(uiText(R.string.hud_last_direct, endText))
            }
        }

        internal fun formatValues(
            fps: Double? = null,
            fpsCap: Int? = null,
            low1Fps: Double? = null,
            dmabufRatio: Double? = null,
            cpuPercent: Double? = null,
            gpuPercent: Double? = null,
            gpuClockMhz: Int? = null,
            gpuLoadRestricted: Boolean = false,
            gpuActiveMcyPerSec: Double? = null,
            gpuEstimatedPercent: Double? = null,
            gpuClockRestricted: Boolean = false,
            socTempC: Double? = null,
            batteryTempC: Double? = null,
            thermalHeadroom: Double? = null,
            frameGenMultiplier: Int? = null,
            frameGenBaseFps: Double? = null,
        ): String {
            fun num(v: Double?, suffix: String) =
                if (v == null) "—" else String.format(Locale.ROOT, "%.0f%s", v, suffix)
            val ratio = if (dmabufRatio == null) "—" else String.format(Locale.ROOT, "%.0f%%", dmabufRatio * 100.0)
            val gpuText = buildString {
                when {
                    gpuPercent != null -> append(num(gpuPercent, "%"))
                    gpuActiveMcyPerSec != null && gpuEstimatedPercent != null -> {
                        append(uiText(R.string.hud_gpu_estimated, num(gpuEstimatedPercent, "%")))
                        append(uiText(R.string.hud_gpu_active_suffix, gpuActiveMcyPerSec))
                    }
                    gpuActiveMcyPerSec != null -> append(uiText(R.string.hud_gpu_active, gpuActiveMcyPerSec))
                    gpuLoadRestricted -> append(uiText(R.string.hud_load_restricted))
                    else -> append("—")
                }
                if (gpuClockMhz != null) append(" ${gpuClockMhz}MHz")
                else if (gpuClockRestricted) append(uiText(R.string.hud_clock_restricted))
            }
            val hrSuffix = thermalHeadroom?.takeIf { it.isFinite() && it >= 0.0 }
                ?.let { String.format(Locale.ROOT, " HR%.0f%%", it * 100.0) }
                ?: ""
            val tempText = when {
                socTempC != null -> String.format(Locale.ROOT, "%.0f℃%s", socTempC, hrSuffix)
                batteryTempC != null -> uiText(R.string.hud_battery_value, batteryTempC, hrSuffix)
                hrSuffix.isNotEmpty() -> hrSuffix.trim()
                else -> "—"
            }
            val fgMult = frameGenMultiplier?.takeIf { it >= 2 }
            val effectiveCap = when (fgMult) {
                null -> fpsCap
                2 -> fpsCap?.times(2)
                else -> null // adaptive mode has no 3x output target
            }
            val capSuffix = if (effectiveCap != null) "/$effectiveCap" else ""
            val fgTag = if (fgMult != null) {
                val basePart = frameGenBaseFps?.takeIf { it >= 1.0 }
                    ?.let { uiText(R.string.hud_native_value, it) }
                    ?: ""
                val modeText = if (fgMult >= 3) uiText(R.string.hud_adaptive) else "${fgMult}x"
                " [FG $modeText$basePart]"
            } else {
                ""
            }
            return uiText(R.string.hud_values, num(fps, ""), capSuffix, fgTag, num(low1Fps, ""), ratio, num(cpuPercent, "%"), gpuText, tempText)
        }
    }
}
