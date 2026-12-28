package com.langame.lunet

import android.app.Instrumentation
import android.os.SystemClock
import android.view.View
import android.view.inspector.WindowInspector
import android.widget.TextView

/** Changes a real authenticated stream through production controls and checks continuing media. */
internal fun verifyLivePlaybackModes(instrumentation: Instrumentation, activity: MainActivity, audio: Boolean): String {
    val preferences = activity.getSharedPreferences("playback", 0)
    val hostId = requireNotNull(GrantStore(activity).load()).use { it.hostId }
    val keys = listOf("resolution", "fps", "bitrate", "codec", "color").map { "host.$hostId.$it" }
    val saved = keys.associateWith { preferences.all[it] }
    val initial = NativeBridge.nearbySnapshot()
    val permissions = instrumentation.onMainChecked("Read input grant") { activity.playbackInputPermissions() }
    val sessionIdentity = instrumentation.onMainChecked("Read current session owner") { activity.playbackSessionIdentity() }
    check(initial[0] == 1L && initial[1] > 0) { "Mode changes require active rendered media" }
    check(sessionIdentity != 0L)
    var last = initial
    fun windows(): List<View> {
        return WindowInspector.getGlobalWindowViews().flatMap(::descendants).filter { it.isShown }
    }
    fun checkContinuity(): String {
        val now = NativeBridge.nearbySnapshot()
        check(now[0] == 1L && now[1] >= last[1] && now[3] >= last[3] && now[4] >= last[4]) {
            "Changing the video mode reset or stopped the media session"
        }
        last = now
        return instrumentation.onMainChecked("Read live mode and grant") {
            check(activity.playbackSessionIdentity() == sessionIdentity) { "Video mode change replaced the native session" }
            check(activity.playbackInputPermissions() == permissions) { "Video mode change altered input authorization" }
            activity.playbackStatus().also { status ->
                check(listOf("失败", "已停止", "调整未完成").none(status::contains)) { status }
            }
        }
    }
    fun choose(section: String, value: String) {
        checkContinuity()
        clickLiveStreamTool(instrumentation, activity, "串流菜单")
        clickLunetDialog(instrumentation, "画面设置")
        val deadline = SystemClock.elapsedRealtime() + 15_000
        var quality: String? = null
        while (quality == null && SystemClock.elapsedRealtime() < deadline) {
            quality = instrumentation.onMainChecked("Find current quality control") {
                windows().filterIsInstance<TextView>().map { it.text.toString() }.singleOrNull { it == "串流画质" }
            }
            if (quality == null) {
                // The open sheet is a snapshot of the pending transaction. Reopen
                // it after the response; never click through a disabled control.
                clickLunetDialog(instrumentation, "关闭")
                Thread.sleep(100)
                clickLiveStreamTool(instrumentation, activity, "串流菜单")
                clickLunetDialog(instrumentation, "画面设置")
            }
        }
        clickLunetDialog(instrumentation, requireNotNull(quality) { "Video configuration transaction did not settle" })
        val entry = instrumentation.onMainChecked("Find format selection") {
            windows().filterIsInstance<TextView>().map { it.text.toString() }
                .single { it == section || it.startsWith("$section · ") }
        }
        clickLunetDialog(instrumentation, entry)
        clickLunetDialog(instrumentation, value)
    }
    fun awaitMode(description: String, matches: (String) -> Boolean) {
        val before = last
        val deadline = SystemClock.elapsedRealtime() + 25_000
        var status = ""
        while (SystemClock.elapsedRealtime() < deadline) {
            status = checkContinuity()
            if (matches(status) && last[1] >= before[1] + 20 && (!audio || last[4] > before[4])) return
            Thread.sleep(50)
        }
        error("$description did not present continuing video/audio: $status")
    }
    try {
        choose("色彩格式", "SDR")
        awaitMode("SDR selection") { it.contains(" · SDR") }
        choose("分辨率", "640 × 360")
        awaitMode("Resolution change") { it.contains("640 × 360") }
        choose("帧率", "30 FPS")
        awaitMode("Cadence change") { it.contains("640 × 360") && Regex("30[.,]000 fps").containsMatchIn(it) }
        val currentStatus = checkContinuity()
        val codec = if (currentStatus.contains("H.264")) "HEVC" else "H.264"
        val codecLabel = if (codec == "HEVC") "H.265" else codec
        choose("编码格式", codec)
        awaitMode("Codec change") { it.contains("640 × 360") && it.contains(codecLabel) }
        return "Live mode changes: SDR, 640x360, 30 FPS and $codec presented through production controls; " +
            "rendered callbacks ${initial[1]}→${last[1]}, audio played ${initial[4]}→${last[4]}, input permissions preserved.\n"
    } finally {
        val edit = preferences.edit()
        for ((key, value) in saved) when (value) {
            null -> edit.remove(key)
            is Int -> edit.putInt(key, value)
            is String -> edit.putString(key, value)
            else -> error("Unexpected playback preference type for $key")
        }
        check(edit.commit()) { "Could not restore playback preferences after mode-switch validation" }
    }
}
