package com.langame.lunet

import android.util.Log
import org.json.JSONObject
import java.io.File

/** The clock can change within one sample. A throughput is not a percentage or a clock. */
internal data class ArmGpuWindow(val activeMcyPerSec: Double, val percent: Double?) {
    companion object {
        fun from(active: Long, elapsedNs: Long, cycles: Long): ArmGpuWindow? {
            if (active < 0 || elapsedNs !in 50_000_000L..5_000_000_000L) return null
            val rate = active * 1_000.0 / elapsedNs
            if (rate > 5_000.0) return null
            val percent = if (cycles > 0 && active <= cycles && cycles * 1_000.0 / elapsedNs in 1.0..5_000.0) {
                active * 100.0 / cycles
            } else null
            return ArmGpuWindow(rate, percent)
        }
    }
}

/** Relative activity only. A lightly loaded first frame must not define 100% on its own. */
internal class ArmGpuScale {
    private var session = 0L
    private var reference = MIN_REFERENCE_MCY

    fun estimate(sessionId: Long, window: ArmGpuWindow): Double? {
        if (session != sessionId) {
            session = sessionId
            reference = MIN_REFERENCE_MCY
        }
        if (window.percent != null) return null
        reference = maxOf(reference, window.activeMcyPerSec)
        return window.activeMcyPerSec / reference * 100.0
    }

    companion object {
        // A display heuristic for low activity, never a measured GPU frequency.
        const val MIN_REFERENCE_MCY = 500.0
    }
}

/** Access is serialized on ComponentManager's single worker, including final release. */
internal class ArmGpuCounters {
    private var handle = 0L
    private var attempted = false
    private var session = 0L
    private val scale = ArmGpuScale()

    fun sample(reading: JSONObject, sessionId: Long, enabled: Boolean) {
        if (!enabled || !reading.isNull("gpuPercent")) {
            close()
            return
        }
        if (session != sessionId) {
            close()
            session = sessionId
        }
        if (!attempted) {
            attempted = true
            if (!File("/dev/mali0").exists()) return
            try {
                System.loadLibrary("lunet_arm_counters")
                handle = ArmCountersNative.open()
            } catch (_: UnsatisfiedLinkError) {
                // The companion library is optional, including on arm64 builds.
                return
            }
            return // The next tick ends the first complete interval.
        }
        if (handle == 0L) return
        val values = ArmCountersNative.read(handle)
        if (values == null) {
            Log.w("LunetHUD", "Arm counter sampling stopped after a driver error")
            release()
            return
        }
        val window = ArmGpuWindow.from(values[0], values[1], values[2]) ?: return
        reading.put("gpuActiveMcyPerSec", window.activeMcyPerSec)
        if (window.percent != null) {
            reading.put("gpuPercent", window.percent)
            reading.remove("gpuLoadRestricted")
        } else {
            // Do not feed a relative display metric to consumers of measured utilization.
            reading.put("gpuEstimatedPercent", scale.estimate(sessionId, window))
        }
    }

    private fun release() {
        if (handle != 0L) ArmCountersNative.close(handle)
        handle = 0L
    }

    fun close() {
        release()
        attempted = false
    }
}

private object ArmCountersNative {
    @JvmStatic external fun open(): Long
    @JvmStatic external fun read(handle: Long): LongArray?
    @JvmStatic external fun close(handle: Long)
}
