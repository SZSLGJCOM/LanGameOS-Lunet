package com.langame.lunet

import android.app.Instrumentation
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.TextView
import org.json.JSONArray
import org.json.JSONObject
import java.nio.file.Files
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/** A failed guest must retain its final status without publishing HUD samples. */
private fun verifyFailedGuestStatus(test: Instrumentation) {
    val context = test.targetContext
    val root = Files.createTempDirectory(context.cacheDir.toPath(), "guest-status-").toFile()
    try {
        val program = JSONObject().put("program", JSONArray().put("/usr/bin/vkcube"))
        val spec = JSONObject()
            .put("kind", "linuxGuest")
            .put("nativeLibDir", context.applicationInfo.nativeLibraryDir)
            .put("runtimeDir", root.resolve("guest/run").path)
            .put("tmpDir", root.resolve("tmp").path)
            .put("guest", JSONObject().put("vkcube", program))
            .put("rootfsBundle", root.resolve("missing.tar.zst").path)
            .put("rootfsSha256", "0".repeat(64))
            .put("rootfsDir", root.resolve("rootfs").path)
        val handle = PlaySessionNative.start(spec.toString(), emptyArray(), null)
        check(handle != 0L)
        fun checkFailure(line: String) {
            check(GuestLaunchStatus.fallback(line)?.kind == "ComponentsInvalid") { line }
            check(GuestLaunchStatus.failure(line)?.code == "components_invalid") { line }
            check("recovery_generation=$handle recovery_surface=reenterable " in line) { line }
            check(PlaySessionNative.frameTimesUs(handle).isEmpty())
        }
        try {
            val deadline = SystemClock.elapsedRealtime() + 10_000
            var line = PlaySessionNative.status(handle)
            while (GuestLaunchStatus.fallback(line) == null && SystemClock.elapsedRealtime() < deadline) {
                SystemClock.sleep(20)
                line = PlaySessionNative.status(handle)
            }
            checkFailure(line)
        } finally {
            PlaySessionNative.stop(handle)
        }
        checkFailure(PlaySessionNative.status(handle))
        check(!PlaySessionNative.setFrameGen(handle, 2))
        check(!PlaySessionNative.setPresentUpscale(handle, 1, 50))
        check(!PlaySessionNative.setFrameBudget(handle, 60, false))
        check(PlaySessionNative.awaitGuestStop(LocalRuntimeState.STOP_TIMEOUT_MS))
        val next = PlaySessionNative.start(spec.toString(), emptyArray(), null)
        try {
            check(next != 0L && next != handle)
        } finally {
            PlaySessionNative.stop(next)
            check(PlaySessionNative.awaitGuestStop(LocalRuntimeState.STOP_TIMEOUT_MS))
        }
    } finally {
        root.deleteRecursively()
    }
}

/** Exercise the performance strip with deterministic presentation intervals. */
internal fun verifyPerformanceHud(test: Instrumentation): String {
    verifyFailedGuestStatus(test)
    val activity = launchProbeActivity(test)
    val dir = requireNotNull(activity.getExternalFilesDir(null))
    check(PlaySessionNative.frameTimesUs(0L).isEmpty())
    verifyGameplayReview(test, activity as MainActivity, dir)
    val line = "running frames=1000 present_latency_ms=2.4 p95_ms=17.1 p99_ms=21.6 low1_fps=46.3 " +
        "fps_cap=30 fg_mult=2 fg_active=1 fg_base=29.8 fg_out=59.6 fg_us=900"
    val values = ComponentManager.perfSample(activity, null, line).getJSONObject("reading")
    val sample = PerfSampler.Reading(values, line).hud()
    val limited = org.json.JSONObject().put("gpuLoadRestricted", true).put("gpuClockRestricted", true)
    val restricted = PerfSampler.Reading(limited, line).hud()
    check(PerfOverlay.format(limited).contains("GPU 占用率读取受限 频率读取受限"))
    // Rust percentiles and FG rates are f32; preserve that precision across the JSON conversion.
    check(sample.p95Ms?.toFloat() == 17.1f && sample.p99Ms?.toFloat() == 21.6f &&
        sample.presentSubmitMs == 2.4) { "Unexpected percentiles or submit time: $sample" }
    check(sample.baseFps?.toFloat() == 29.8f && sample.outputFps?.toFloat() == 59.6f &&
        sample.frameGenMultiplier == 2) { "Unexpected frame generation rates: $sample" }
    check(PerfSampler.Reading(values, line.replace("active=1", "active=0")).hud().baseFps == null)
    val known = sample.copy(fps = 60.0, cpuPercent = 36.0, gpuPercent = 74.0, gpuClockMhz = 850.0,
        batteryPercent = 82, memUsedMib = 5632.0, socTempC = 57.0, charging = false)
    val frames = IntArray(240) { 16_500 + (it * 719 % 1_300) }
    frames[47] = 24_600
    frames[135] = 52_000
    frames[192] = 22_400
    val sizes = StringBuilder()
    val delivered = CountDownLatch(1)
    val liveSampler = PerfSampler(activity, { 0L }) { null to null }
    liveSampler.onReading = { delivered.countDown() }
    val live = test.onMainChecked("Attach HUD to a real window") {
        val overlay = PerfOverlay(activity, liveSampler) {}
        activity.addContentView(overlay, FrameLayout.LayoutParams(-2, -2))
        overlay.applySettings(HudSettings())
        overlay
    }
    try {
        check(delivered.await(8, TimeUnit.SECONDS)) { "No real sampler callback" }
        test.waitForIdleSync()
        test.onMainChecked("Only gear gestures are consumed, diagnostics releases the final listener") {
            val position = IntArray(2)
            live.gear.getLocationOnScreen(position)
            fun gesture(action: Int, x: Int): Boolean {
                val now = SystemClock.uptimeMillis()
                val event = MotionEvent.obtain(now, now, action, x.toFloat(),
                    position[1] + live.gear.height / 2f, 0)
                return try { live.consumeGearTouch(event) } finally { event.recycle() }
            }
            check(!gesture(MotionEvent.ACTION_DOWN, position[0] - 10))
            check(gesture(MotionEvent.ACTION_DOWN, position[0] + live.gear.width / 2))
            check(gesture(MotionEvent.ACTION_CANCEL, position[0] - 10))
            val dialog = live.showDiagnostics()
            live.applySettings(HudSettings(mode = HudMode.Off))
            check(dialog.isShowing && liveSampler.last != null)
            dialog.dismiss()
            check(liveSampler.last == null)
        }
    } finally { test.onMainChecked("Stop live sampler") { live.stop() } }
    test.onMainChecked("Native HUD layout, metric selection and mode switching") {
        val root = FrameLayout(activity)
        val sampler = PerfSampler(activity, { 0L }) { null to null }
        val overlay = PerfOverlay(activity, sampler) {}
        root.addView(overlay, FrameLayout.LayoutParams(-2, -2))
        val strip = overlay.getChildAt(0) as HudStrip
        fun layout(width: Int) {
            root.measure(View.MeasureSpec.makeMeasureSpec(activity.dp(width), View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(activity.dp(395), View.MeasureSpec.EXACTLY))
            root.layout(0, 0, root.measuredWidth, root.measuredHeight)
        }
        fun capture(name: String, settings: HudSettings, width: Int = 884, reading: HudReading = known) {
            overlay.applySettings(settings)
            strip.render(reading, if (reading.p95Ms == null) intArrayOf() else frames)
            layout(width)
            check(overlay.width in 1..root.width && overlay.height > 0)
            if (settings.bottom) check(overlay.bottom == root.height) else check(overlay.top == 0)
            check(strip.contentDescription.startsWith("FPS"))
            val gearX = overlay.left + overlay.gear.left
            val bitmap = Bitmap.createBitmap(overlay.width, overlay.height, Bitmap.Config.ARGB_8888)
            overlay.draw(Canvas(bitmap))
            dir.resolve("hud-$name.png").outputStream().use { check(bitmap.compress(Bitmap.CompressFormat.PNG, 100, it)) }
            bitmap.recycle()
            sizes.append("$name ${overlay.width}x${overlay.height} ")
            strip.render(reading.copy(fps = 7.0, cpuPercent = 100.0, batteryPercent = 5), frames)
            layout(width)
            check(overlay.left + overlay.gear.left == gearX)
        }
        try {
            capture("standard", HudSettings())
            val singleRow = overlay.height
            val fontScale = activity.resources.configuration.fontScale.coerceAtLeast(1f)
            check(singleRow in activity.dp(20)..(activity.dp(23) * fontScale).toInt())
            check(strip.height == singleRow && overlay.gear.height == singleRow)
            check(strip.contentDescription.contains("RAM 5.5GiB") && !strip.contentDescription.contains("dmabuf"))
            check(overlay.gear.visibility == View.VISIBLE && overlay.gear.isFocusable && sampler.needsGraph)
            capture("pro", HudSettings(mode = HudMode.Pro, bottom = true))
            check(overlay.height == singleRow * 2 && overlay.gear.height == overlay.height)
            check(strip.contentDescription.contains("P99 21.6ms") && strip.contentDescription.contains("插帧后 60"))
            capture("narrow", HudSettings(size = 120), width = 360)
            capture("unknown", HudSettings(), reading = HudReading(fps = 7.0, batteryTempC = 43.0))
            check(strip.contentDescription.contains("GPU —") && strip.contentDescription.contains("电池 43°C"))
            capture("restricted", HudSettings(mode = HudMode.Pro), reading = restricted)
            check(strip.contentDescription.contains("GPU 受限") && strip.contentDescription.contains("频率 受限"))
            check(!strip.contentDescription.contains("受限%") && !strip.contentDescription.contains("受限MHz"))
            val arm = PerfSampler.Reading(limited.put("gpuActiveMcyPerSec", 292.3)
                .put("gpuEstimatedPercent", 58.46), line).hud()
            val armReading = known.copy(gpuPercent = null, gpuClockMhz = null, gpuLoadRestricted = true,
                gpuClockRestricted = true, gpuActiveMcyPerSec = arm.gpuActiveMcyPerSec,
                gpuEstimatedPercent = arm.gpuEstimatedPercent)
            capture("arm-estimate", HudSettings(), reading = armReading)
            check(strip.contentDescription.contains("GPU 估算 58%") && !strip.contentDescription.contains("Mcy/s"))
            val gearBefore = overlay.left + overlay.gear.left
            strip.render(known, frames)
            layout(884)
            check(strip.contentDescription.contains("GPU 74%") && !strip.contentDescription.contains("估算"))
            check(overlay.left + overlay.gear.left == gearBefore)
            capture("arm-cycles", HudSettings(mode = HudMode.Pro), reading = armReading)
            check(strip.contentDescription.contains("GPU 292Mcy/s") && !strip.contentDescription.contains("292%"))
            check(!strip.contentDescription.contains("估算"))
            capture("arm-estimate-large", HudSettings(size = 120), reading = armReading)
            check(strip.contentDescription.contains("GPU 估算 58%"))
            capture("minimal", HudSettings(mode = HudMode.Minimal))
            check(overlay.gear.visibility == View.GONE && !sampler.needsGraph && strip.contentDescription == "FPS 7")
            overlay.applySettings(HudSettings(mode = HudMode.Off))
            check(overlay.visibility == View.GONE)
            var selected = HudSettings()
            var diagnostics = false
            val sheet = showHudSettings(activity, selected, { selected = it }, { diagnostics = true })
            try {
                fun views(v: View): List<View> = listOf(v) + if (v is ViewGroup)
                    (0 until v.childCount).flatMap { views(v.getChildAt(it)) } else emptyList()
                val controls = views(requireNotNull(sheet.window).decorView)
                fun select(text: String) = check(controls.filterIsInstance<TextView>().single {
                    it.isClickable && it.text == text
                }.performClick())
                select("专业")
                select("底部")
                select("大")
                select("60%")
                select("GPU")
                check(selected == HudSettings(HudMode.Pro, true, 60, 120, setOf(HudMetric.Gpu)))
                capture("custom", selected)
                check(!strip.contentDescription.contains("GPU"))
                strip.render(armReading, frames)
                check(!strip.contentDescription.contains("GPU") && !strip.contentDescription.contains("Mcy/s") && !sampler.needsGpu)
                check(controls.single { it.contentDescription?.startsWith("性能详情") == true }.performClick())
                check(diagnostics)
            } finally { sheet.dismiss() }
        } finally { overlay.stop(); activity.finish() }
    }
    return "HUD Android fixtures passed: $sizes. Verified failed launch and retired handle, HUD telemetry and review history. No game ran.\n"
}
