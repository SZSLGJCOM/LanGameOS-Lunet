package com.langame.lunet

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Typeface
import android.util.TypedValue
import android.view.View
import java.util.Locale
import kotlin.math.max
import kotlin.math.roundToInt

/** Widths are measured from these slots, never the last reading. Lower priorities disappear first. */
internal enum class HudItem(
    private val caption: () -> String, val digits: String, val unit: String = "", val priority: Int,
    val metric: HudMetric? = null,
) {
    Fps({ "FPS" }, "888", priority = 100),
    Graph({ "" }, "", priority = 90, metric = HudMetric.Graph),
    Low({ "1% LOW" }, "888", priority = 80, metric = HudMetric.Low),
    Cpu({ uiText(R.string.hud_cpu) }, "888", "%", 60, HudMetric.Cpu),
    Gpu({ "GPU" }, "888", "%", 50, HudMetric.Gpu),
    Memory({ "RAM" }, "88.8", "GiB", 10, HudMetric.Memory),
    Temp({ uiText(R.string.hud_battery_temp) }, "888", "°C", 40, HudMetric.Temperature),
    Battery({ uiText(R.string.hud_battery) }, "888", "%", 70, HudMetric.Battery),
    P95({ "P95" }, "888.8", "ms", 80),
    P99({ "P99" }, "888.8", "ms", 100),
    Submit({ uiText(R.string.hud_submit) }, "888.8", "ms", 40),
    Clock({ "GPU" }, "8888", "MHz", 30, HudMetric.Gpu),
    Cap({ uiText(R.string.hud_frame_cap) }, "888", priority = 20),
    Base({ uiText(R.string.hud_native) }, "888", priority = 70),
    Output({ uiText(R.string.hud_interpolated) }, "888", priority = 60),
    Rtt({ "RTT" }, "888.8", "ms", 90, HudMetric.Rtt),
    Bitrate({ uiText(R.string.hud_bitrate) }, "888.8", "Mbps", 80, HudMetric.Bitrate),
    Loss({ uiText(R.string.hud_loss) }, "888", priority = 70, metric = HudMetric.Loss),
    Decode({ uiText(R.string.hud_decode) }, "88.8", "ms", 100),
    DecodeTail({ "P95" }, "88.8", "ms", 60),
    Encode({ uiText(R.string.hud_encode) }, "888", "fps", 90),
    Presented({ uiText(R.string.hud_presented) }, "888", "fps", 80);

    val title: String get() = caption()

    private fun estimatedGpu(r: HudReading, mode: HudMode): Double? =
        if (this == Gpu && mode == HudMode.Standard && r.gpuPercent == null && r.gpuActiveMcyPerSec != null)
            r.gpuEstimatedPercent else null

    fun label(r: HudReading, mode: HudMode = HudMode.Standard): String = when {
        estimatedGpu(r, mode) != null -> GPU_ESTIMATE
        this == Clock && r.gpuClockMhz == null -> uiText(R.string.hud_clock)
        this == Temp && r.socTempC != null -> "SoC"
        this == Temp && r.batteryTempC == null -> uiText(R.string.hud_temperature)
        this == Battery && r.charging -> uiText(R.string.hud_charging)
        else -> title
    }

    fun displayUnit(r: HudReading, mode: HudMode = HudMode.Standard) =
        if (this == Gpu && r.gpuPercent == null && r.gpuActiveMcyPerSec != null && estimatedGpu(r, mode) == null)
            "Mcy/s" else unit

    fun value(r: HudReading, mode: HudMode = HudMode.Standard): String {
        val v = when (this) {
            Fps -> r.fps
            Low -> r.low1Fps
            Cpu -> r.cpuPercent
            Gpu -> r.gpuPercent ?: estimatedGpu(r, mode) ?: r.gpuActiveMcyPerSec
            Memory -> r.memUsedMib?.div(1024.0)
            Temp -> r.socTempC ?: r.batteryTempC
            Battery -> r.batteryPercent?.toDouble()
            Clock -> r.gpuClockMhz
            P95 -> r.p95Ms
            P99 -> r.p99Ms
            Submit -> r.presentSubmitMs
            Base -> r.baseFps
            Output -> r.outputFps
            Cap -> r.fpsCap?.toDouble()
            Rtt -> r.stream?.networkRttMs
            Bitrate -> r.stream?.receiveKbps?.div(1000.0)
            Loss -> r.stream?.windowUnrecoverableFrames?.toDouble()
            Decode -> r.stream?.decodeMsP50
            DecodeTail -> r.stream?.decodeMsP95
            Encode -> r.stream?.hostEncodeFps
            Presented -> r.stream?.presentedFps
            Graph -> null
        } ?: return when {
            this == Gpu && r.gpuLoadRestricted -> RESTRICTED
            this == Clock && r.gpuClockRestricted -> RESTRICTED
            else -> HomeUiText.hudUnknown
        }
        return if ('.' in digits && v < 1000) String.format(Locale.ROOT, "%.1f", v) else v.roundToInt().toString()
    }

    companion object {
        private val RESTRICTED get() = uiText(R.string.hud_restricted)
        val GPU_ESTIMATE get() = uiText(R.string.hud_gpu_estimate)
        fun isNumeric(text: String) = text != HomeUiText.hudUnknown && text != RESTRICTED

        val standard = listOf(Fps, Graph, Low, Cpu, Gpu, Memory, Temp, Battery)
        val detail = listOf(P95, P99, Submit, Clock, Cap, Base, Output)
        val streamStandard = listOf(Fps, Rtt, Bitrate, Loss)
        val streamDetail = listOf(Decode, DecodeTail, Encode, Presented)

        fun fit(items: List<HudItem>, space: Float, width: (HudItem) -> Float): List<HudItem> {
            val result = items.toMutableList()
            var used = result.sumOf { width(it).toDouble() }
            while (used > space && result.size > 1) {
                val removed = result.minBy { it.priority }
                result.remove(removed)
                used -= width(removed)
            }
            return result
        }
    }
}

/** Only presentation timestamps feed this trace. Preserve short spikes at low pixel densities. */
internal object FrameTrace {
    // Bucket by physical pixels on low-density displays so a lone slow frame cannot disappear.
    fun peaks(us: IntArray, columns: Int): IntArray {
        if (us.size <= columns) return us
        val peaks = IntArray(columns)
        for (i in us.indices) {
            val at = i * columns / us.size
            peaks[at] = max(peaks[at], us[i])
        }
        return peaks
    }
}

/** One draw pass per delivered sample. Reading changes never move or remeasure the strip. */
internal class HudStrip(context: Context, private val streaming: Boolean = false) : View(context) {
    private val density = resources.displayMetrics.density
    private val sp = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, 12f, resources.displayMetrics) / 12f
    private fun textPaint(weight: Int) = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        typeface = Typeface.create("sans-serif", Typeface.NORMAL).let { Typeface.create(it, weight, false) }
        fontFeatureSettings = "tnum"
        setShadowLayer(density, 0f, 0.5f * density, 0x99000000.toInt())
    }

    private val head = textPaint(750)
    private val label = textPaint(600)
    private val number = textPaint(650)
    private val stroke = Paint(Paint.ANTI_ALIAS_FLAG).apply { strokeJoin = Paint.Join.ROUND }
    private val trace = Path()
    private var settings = HudSettings()
    private var reading = HudReading()
    private var times = intArrayOf()
    private var rowHeight = 0
    private var gap = 0f
    private var graphWidth = 0f
    private var rows = emptyList<List<HudItem>>()
    private val widths = FloatArray(HudItem.entries.size)
    private val values = Array(HudItem.entries.size) { HomeUiText.hudUnknown }
    val gearWidth = dp(36)
    val barHeight: Int get() = rowHeight * if (settings.mode == HudMode.Pro) 2 else 1

    fun configure(value: HudSettings) {
        settings = value
        val em = sp * settings.size / 100f
        head.textSize = 15.8f * em
        number.textSize = 12.5f * em
        label.textSize = 10.5f * em
        rowHeight = max(dp(20), (22 * em).roundToInt())
        gap = 10f * em
        graphWidth = 96f * em
        for (item in HudItem.entries) {
            widths[item.ordinal] = when (item) {
                HudItem.Graph -> graphWidth
                HudItem.Gpu -> max(
                    label.measureText("GPUMcy/s") + number.measureText("8888"),
                    label.measureText(HudItem.GPU_ESTIMATE + "%") + number.measureText("888"),
                ) + 6 * em
                HudItem.Fps -> head.measureText(item.digits) + 4 * em + label.measureText(item.title)
                else -> {
                    // A live caption can change without relayout, e.g. “Charge” to “Charging”.
                    val longest = when (item) {
                        HudItem.Clock -> max(label.measureText(item.title), label.measureText(uiText(R.string.hud_clock)))
                        HudItem.Temp -> max(label.measureText(item.title), label.measureText(uiText(R.string.hud_temperature)))
                        HudItem.Battery -> max(label.measureText(item.title), label.measureText(uiText(R.string.hud_charging)))
                        else -> label.measureText(item.title)
                    }
                    longest + label.measureText(item.unit) + number.measureText(item.digits) + 6 * em
                }
            }
        }
        if (!value.showGraph) times = intArrayOf()
        values[HudItem.Gpu.ordinal] = HudItem.Gpu.value(reading, settings.mode)
        requestLayout()
        invalidate()
    }

    fun render(r: HudReading, frameTimesUs: IntArray) {
        reading = r
        times = if (settings.showGraph) frameTimesUs else intArrayOf()
        for (item in HudItem.entries) values[item.ordinal] = item.value(r, settings.mode)
        updateDescription()
        invalidate()
    }

    private fun updateDescription() {
        contentDescription = rows.flatten().filter { it != HudItem.Graph }.joinToString(uiText(R.string.hud_metric_separator)) {
            val value = values[it.ordinal]
            val unit = if (HudItem.isNumeric(value)) it.displayUnit(reading, settings.mode) else ""
            "${it.label(reading, settings.mode)} $value$unit"
        }
    }

    private fun widthOf(item: HudItem) = widths[item.ordinal] + gap

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val minimal = settings.mode == HudMode.Minimal
        val reserved = if (minimal) 0 else gearWidth
        val available = MeasureSpec.getSize(widthMeasureSpec) - reserved - gap
        fun row(items: List<HudItem>) = HudItem.fit(items.filterNot { it.metric in settings.hidden }, available, ::widthOf)
        val standard = if (streaming) HudItem.streamStandard else HudItem.standard
        val detail = if (streaming) HudItem.streamDetail else HudItem.detail
        rows = when (settings.mode) {
            HudMode.Minimal -> listOf(listOf(HudItem.Fps))
            HudMode.Pro -> listOf(row(standard), row(detail))
            else -> listOf(row(standard))
        }
        val widest = rows.maxOf { row -> row.sumOf { widthOf(it).toDouble() } }
        val extra = if (minimal) 0f else minOf(available - widest.toFloat(), gap * rows.first().size * 1.6f).coerceAtLeast(0f)
        setMeasuredDimension(resolveSize((widest + reserved + gap + extra).roundToInt(), widthMeasureSpec),
            resolveSize(barHeight, heightMeasureSpec))
        updateDescription()
    }

    private fun tint(item: HudItem): Int = when (item) {
        HudItem.Fps -> {
            val target = when (reading.frameGenMultiplier) {
                null -> reading.fpsCap
                2 -> reading.fpsCap?.times(2)
                else -> null // adaptive generation has no fixed output multiplier
            }
            val tone = if (streaming) StreamHudFormat.tone(reading.stream) else SessionHudFormat.fpsTone(reading.fps, target)
            when (tone) {
                HudTone.Good -> LunetStyle.accentStrong
                HudTone.Fair -> LunetStyle.warning
                HudTone.Poor -> LunetStyle.danger
                HudTone.Unknown -> LunetStyle.muted
            }
        }
        HudItem.Low, HudItem.P95, HudItem.P99, HudItem.Presented -> LunetStyle.accent
        HudItem.Loss -> if ((reading.stream?.windowUnrecoverableFrames ?: 0) > 0) LunetStyle.warning else LunetStyle.secondary
        HudItem.Battery -> if (SessionHudFormat.batteryLow(reading)) LunetStyle.warning else LunetStyle.secondary
        else -> LunetStyle.secondary
    }

    override fun onDraw(canvas: Canvas) {
        val area = width - if (settings.mode == HudMode.Minimal) 0 else gearWidth
        stroke.style = Paint.Style.STROKE
        stroke.strokeWidth = density * 0.5f
        stroke.color = 0x38ffffff
        if (area < width) canvas.drawLine(area.toFloat(), height * .22f, area.toFloat(), height * .78f, stroke)
        if (rows.size > 1) canvas.drawLine(gap, rowHeight.toFloat(), area - gap, rowHeight.toFloat(), stroke)
        rows.forEachIndexed { index, row ->
            val available = area - row.sumOf { widths[it.ordinal].toDouble() }.toFloat()
            val spacing = available / (row.size + 1)
            var x = spacing
            val y = (index + .5f) * rowHeight
            for (item in row) {
                val span = widths[item.ordinal]
                if (item == HudItem.Graph) drawTrace(canvas, x, y)
                else drawMetric(canvas, item, x, y, span)
                x += span + spacing
            }
        }
    }

    private fun drawMetric(canvas: Canvas, item: HudItem, x: Float, y: Float, span: Float) {
        val text = values[item.ordinal]
        val known = HudItem.isNumeric(text)
        val caption = item.label(reading, settings.mode)
        val isFps = item == HudItem.Fps
        val paint = if (isFps) head else number
        val baseline = y - (paint.ascent() + paint.descent()) / 2
        val captionY = y - (label.ascent() + label.descent()) / 2
        val unit = if (known) item.displayUnit(reading, settings.mode) else ""
        val unitWidth = label.measureText(unit)
        val valueEnd = x + span - if (isFps) label.measureText(caption) + gap * .4f else unitWidth + gap * .13f
        val valueStart = if (isFps) x else x + label.measureText(caption) + gap * .35f
        val width = paint.measureText(text)
        paint.color = when {
            !known -> LunetStyle.muted
            isFps || item == HudItem.Battery && SessionHudFormat.batteryLow(reading) -> tint(item)
            else -> LunetStyle.foreground
        }
        paint.textScaleX = minOf(1f, (valueEnd - valueStart) / width)
        canvas.drawText(text, valueEnd - width * paint.textScaleX, baseline, paint)
        paint.textScaleX = 1f
        label.color = if (isFps) LunetStyle.foreground else tint(item)
        canvas.drawText(caption, if (isFps) x + span - label.measureText(caption) else x, captionY, label)
        if (unit.isNotEmpty()) {
            label.color = LunetStyle.secondary
            canvas.drawText(unit, x + span - unitWidth, captionY, label)
        }
    }

    private fun drawTrace(canvas: Canvas, x: Float, y: Float) {
        val half = rowHeight * .32f
        if (times.size < 2) {
            label.color = LunetStyle.muted
            canvas.drawText(HomeUiText.hudUnknown, x + graphWidth / 2 - label.measureText(HomeUiText.hudUnknown) / 2,
                y - (label.ascent() + label.descent()) / 2, label)
            return
        }
        val points = FrameTrace.peaks(times, graphWidth.roundToInt())
        // Reserve vertical room above the usual frame interval for a stutter. Never draw FPS as ms.
        val scale = max(33_333f, (reading.p95Ms ?: 0.0).toFloat() * 1_500f)
        trace.rewind()
        val base = y + half
        for (i in points.indices) {
            val px = x + i * graphWidth / points.lastIndex
            val py = base - 2 * half * (points[i] / scale).coerceIn(0f, 1f)
            if (i == 0) trace.moveTo(px, py) else trace.lineTo(px, py)
        }
        stroke.color = LunetStyle.accent
        stroke.style = Paint.Style.STROKE
        stroke.strokeWidth = max(1f, density * 1.05f)
        canvas.drawPath(trace, stroke)
        trace.lineTo(x + graphWidth, base)
        trace.lineTo(x, base)
        trace.close()
        stroke.style = Paint.Style.FILL
        stroke.alpha = 44
        canvas.drawPath(trace, stroke)
    }
}
