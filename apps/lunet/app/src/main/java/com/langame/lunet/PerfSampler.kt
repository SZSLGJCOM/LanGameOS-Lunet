package com.langame.lunet

import android.app.Activity
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager
import android.os.Handler
import android.os.Looper
import android.util.Log
import org.json.JSONObject

/** The strip and diagnostic sheet share one background sample. Only the graph needs the JNI array. */
internal class PerfSampler(
    private val activity: Activity,
    private val handle: () -> Long,
    private val thermalSignals: () -> Pair<Float?, Int?>,
) {
    class Reading(
        val values: JSONObject,
        val statusLine: String?,
        val batteryPercent: Int? = null,
        val charging: Boolean = false,
        val frameTimesUs: IntArray = intArrayOf(),
    ) {
        fun number(key: String): Double? = values.optDouble(key).takeIf { it.isFinite() }

        fun hud(): HudReading {
            val fg = number("frameGenMultiplier")?.toInt()?.takeIf { it >= 2 }
            // The compositor can advertise a configured multiplier while generation is inactive.
            val active = fg != null && statusLine?.contains(" fg_active=1 ") == true
            return HudReading(
                fps = number("fps"), low1Fps = number("low1Fps"),
                presentSubmitMs = PresentSubmit.fromStatus(statusLine),
                batteryPercent = batteryPercent, charging = charging,
                socTempC = number("socTempC"), batteryTempC = number("batteryTempC"),
                cpuPercent = number("cpuPercent"), gpuPercent = number("gpuPercent"),
                gpuLoadRestricted = values.optBoolean("gpuLoadRestricted"),
                gpuActiveMcyPerSec = number("gpuActiveMcyPerSec"),
                gpuEstimatedPercent = number("gpuEstimatedPercent"),
                gpuClockRestricted = values.optBoolean("gpuClockRestricted"),
                memUsedMib = number("memUsedMib"), gpuClockMhz = number("gpuClockMhz"),
                p95Ms = number("p95Ms"), p99Ms = number("p99Ms"),
                fpsCap = number("fpsCap")?.toInt()?.takeIf { it > 0 },
                frameGenMultiplier = fg.takeIf { active },
                baseFps = number("frameGenBaseFps")?.takeIf { active },
                outputFps = number("frameGenOutputFps")?.takeIf { active },
            )
        }
    }

    private val main = Handler(Looper.getMainLooper())
    private val poll = SharedPoll<Reading>()
    private var prev: JSONObject? = null
    private var lastHandle = 0L
    private var generation = 0L
    private var inFlight = false
    var needsGraph = false
    var needsGpu = false
    var diagnostics = false
    private val counters = ArmGpuCounters()
    var last: Reading? = null
        get() = field?.takeIf { lastHandle == handle() }
        private set

    /** ADPF receives successful readings without forcing the sampler to stay active. */
    var onReading: ((Reading) -> Unit)? = null

    private fun sample(h: Long, previous: JSONObject?, graph: Boolean, gpu: Boolean): Pair<JSONObject, Reading> {
        val line = if (h == 0L) null else PlaySessionNative.status(h)
        val frames = if (graph && h != 0L) PlaySessionNative.frameTimesUs(h) else intArrayOf()
        val battery = try {
            activity.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        } catch (_: SecurityException) {
            null
        }
        val level = battery?.getIntExtra(BatteryManager.EXTRA_LEVEL, -1) ?: -1
        val scale = battery?.getIntExtra(BatteryManager.EXTRA_SCALE, -1) ?: -1
        val status = battery?.getIntExtra(BatteryManager.EXTRA_STATUS, -1)
        val temp = battery?.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, Int.MIN_VALUE)
            ?.takeIf { it in -200..1000 }?.div(10.0)
        val (headroom, thermalStatus) = thermalSignals()
        val reply = ComponentManager.perfSample(activity, previous, line, headroom, thermalStatus, temp)
        counters.sample(reply.getJSONObject("reading"), h, gpu)
        return reply.getJSONObject("sample") to Reading(
            reply.getJSONObject("reading"), line,
            if (scale > 0 && level in 0..scale) level * 100 / scale else null,
            status == BatteryManager.BATTERY_STATUS_CHARGING || status == BatteryManager.BATTERY_STATUS_FULL,
            frames,
        )
    }

    private val tick = object : Runnable {
        override fun run() {
            if (!poll.active) return
            if (!inFlight) {
                inFlight = true
                val token = generation
                val h = handle()
                val snapshot = prev.takeIf { h == lastHandle }
                val graph = needsGraph
                val gpu = needsGpu || diagnostics
                ComponentManager.submit({ sample(h, snapshot, graph, gpu) }) { result ->
                    main.post {
                        inFlight = false
                        if (!poll.active || generation != token || h != handle()) return@post
                        result.fold(
                            onSuccess = { (next, reading) ->
                                prev = next
                                lastHandle = h
                                last = reading
                                onReading?.invoke(reading)
                                poll.deliver(reading)
                            },
                            onFailure = {
                                Log.w("LunetHUD", "Performance sample unavailable", it)
                                prev = null
                                last = null
                                poll.deliver(Reading(JSONObject(), null))
                            },
                        )
                    }
                }
            }
            main.postDelayed(this, 1_000L)
        }
    }

    fun listen(listener: (Reading) -> Unit) {
        if (poll.add(listener)) main.post(tick)
        last?.let(listener)
    }

    fun unlisten(listener: (Reading) -> Unit) {
        if (poll.remove(listener)) {
            ComponentManager.submit({ counters.close() }) {}
            main.removeCallbacks(tick)
            generation++
            prev = null
            last = null
        }
    }
}
