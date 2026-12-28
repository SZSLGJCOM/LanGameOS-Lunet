package com.langame.lunet

import android.app.Instrumentation
import android.os.Bundle
import android.os.SystemClock
import android.view.View
import android.view.inspector.WindowInspector
import android.widget.EditText
import android.widget.TextView
import org.json.JSONObject

/** Uses the rendered production controls and normal network path; never installs a grant. */
internal fun verifyNearbyPairingJourney(instrumentation: Instrumentation, options: Bundle): String {
    val hostName = requireNotNull(options.getString("pairHost")).also { require(it.isNotBlank()) }
    val fingerprint = options.getString("fingerprint")?.removePrefix("sha256:")?.lowercase()?.also {
        require(it.matches(Regex("[0-9a-f]{64}"))) { "fingerprint must contain the complete SHA-256 digest" }
    }
    val pairingUri = requireNotNull(options.getString("pairingUri")) { "pairingUri must be the Host's complete lunet:// pair URI" }
    val pairing = NearbyPairingUri.parse(pairingUri)
    require(fingerprint == null || fingerprint == pairing.fingerprint) { "pairingUri does not match the expected Host fingerprint" }
    val seconds = options.getString("soakSeconds")?.let {
        requireNotNull(it.toIntOrNull()) { "soakSeconds must be an integer" }
    } ?: 120
    require(seconds == 0 || seconds in 120..300) { "Pairing soakSeconds must be 0 or 120..300" }
    require(listOf("nearby", "direct", "surface", "storage", "design", "remove").none(options::containsKey)) {
        "pairHost is a separate normal pairing journey"
    }
    val store = GrantStore(instrumentation.targetContext)
    val savedBefore = store.hosts()
    val activity = launchProbeActivity(instrumentation) as MainActivity
    fun report(value: JSONObject) = instrumentation.sendStatus(1, Bundle().apply { putString("stream", "$value\n") })
    fun status() = instrumentation.onMainChecked("Read playback status") { activity.playbackStatus() }
    fun windowViews(): List<View> {
        return WindowInspector.getGlobalWindowViews().flatMap(::descendants).filter { it.isShown }
    }
    fun visibleText() = instrumentation.onMainChecked("Read owned windows") {
        windowViews().filterIsInstance<TextView>().joinToString("\n") { it.text.toString() }
    }
    fun await(label: String, timeoutMs: Long = 25_000, condition: () -> Boolean) {
        val deadline = SystemClock.elapsedRealtime() + timeoutMs
        while (SystemClock.elapsedRealtime() < deadline) {
            if (condition()) return
            Thread.sleep(50)
        }
        error("$label timed out; playback=${status()}; visible=${visibleText()}")
    }
    fun checkStatus() {
        val current = status()
        check(listOf("失败", "已停止", "未接受", "无效").none(current::contains)) { current }
    }
    fun clickOwnedWindow(label: String) {
        instrumentation.onMainChecked("Activate rendered control $label") {
            val targets = windowViews().filter { it.isClickable &&
                (it.contentDescription?.toString() == label || it is TextView && it.text.toString() == label) }
            val target = targets.singleOrNull() ?: error("Expected one rendered control $label, found ${targets.size}")
            check(target.isEnabled && target.performClick()) { "Rendered control disabled: $label" }
        }
        instrumentation.waitForIdleSync()
    }
    fun screenshot(name: String) {
        instrumentation.saveUiScreenshot(requireNotNull(instrumentation.targetContext.getExternalFilesDir(null)).resolve(name))
    }
    val selectedFingerprint = pairing.fingerprint
    var paired = false
    try {
        await("Saved host restoration") { !status().contains("正在读取") }
        clickLunetView(instrumentation, activity, HomeUiText.tabStream)
        clickLunetView(instrumentation, activity, HomeUiText.addDevice)
        await("Production pairing URI field") {
            instrumentation.onMainChecked("Find pairing input") {
                windowViews().filterIsInstance<EditText>().any { it.contentDescription == "电脑配对串或地址" }
            }
        }
        instrumentation.onMainChecked("Find camera scan entry") {
            // Not tapped here: scanning would ask for camera permission; paste stays the measured path.
            check(windowViews().any { it.isClickable && it is TextView && it.text.toString() == HomeUiText.scanQr }) {
                "Add device must offer QR code scanning"
            }
        }
        instrumentation.onMainChecked("Paste complete Host pairing URI") {
            windowViews().filterIsInstance<EditText>().single { it.contentDescription == "电脑配对串或地址" }
                .setText(pairingUri)
        }
        clickLunetDialog(instrumentation, "继续")
        var confirmationCode = ""
        await("Phone certificate-bound verification code") {
            val text = visibleText()
            check(!text.contains("未完成")) { text }
            confirmationCode = Regex("核验码\\s*\\n([0-9a-fA-F]{4}(?: [0-9a-fA-F]{4}){7})")
                .find(text)?.groupValues?.get(1)?.replace(" ", "")?.lowercase().orEmpty()
            confirmationCode.isNotEmpty()
        }
        report(JSONObject().put("event", "lunetPairingConfirmation").put("host", hostName)
            .put("hostFingerprint", selectedFingerprint).put("confirmationCode", confirmationCode)
            .put("requiresHostApproval", true))
        screenshot("lunet-pairing-confirmation.png")
        await("Explicit host approval and normal persistence", 130_000) {
            val text = visibleText()
            check(!text.contains("配对 未完成")) { text }
            status().contains("配对完成")
        }
        paired = true
        val savedAfter = store.hosts()
        check(savedBefore.filter { it.id != selectedFingerprint }.all(savedAfter::contains)) {
            "Pairing changed another saved host"
        }
        requireNotNull(store.load()).use {
            check(it.hostId == selectedFingerprint && it.interactivePairing) { "Normal pairing did not select its saved identity" }
        }
        report(JSONObject().put("event", "lunetPairingSaved").put("hostFingerprint", selectedFingerprint)
            .put("hostCount", savedAfter.size))
        screenshot("lunet-pairing-saved.png")
        clickLunetView(instrumentation, activity, "连接主机")
        await("Normal negotiated stream and 120 rendered callbacks", 35_000) {
            checkStatus(); NativeBridge.nearbySnapshot()[1] >= 120
        }
        if (options.getString("streamViewport") == "true") {
            val evidence = verifyLiveStreamViewport(instrumentation, activity)
            report(JSONObject().put("event", "streamViewport").put("evidence", evidence))
        }
        clickLiveStreamTool(instrumentation, activity, "串流菜单")
        clickOwnedWindow("播放详情")
        var details = ""
        await("Actual decoder details", 5_000) {
            details = visibleText()
            (presentedDetailsFrames(details) ?: 0L) > 0 && details.contains("低延迟模式：") &&
                details.contains(StreamHudText.RECEIVE_FPS) && details.contains(StreamHudText.NETWORK_RTT)
        }
        val admission = verifyPlaybackAdmission(NativeBridge.nearbySnapshot(), details,
            options.getString("mime"), options.getString("admission"))
        report(JSONObject().put("event", "lunetPairingPlayback").put("decoder", admission.description)
            .put("details", details).put("renderedCallbacks", NativeBridge.nearbySnapshot()[1]))
        screenshot("lunet-pairing-playback.png")
        clickOwnedWindow("关闭")
        var lastPermissions = -1
        observePlaybackSoak(instrumentation, admission, seconds, options.getString("audio") == "true",
            timingSnapshot = { instrumentation.onMainChecked("Read timing") { activity.playbackTimingSnapshot() } }) {
            checkStatus()
            val permissions = instrumentation.onMainChecked("Read effective input permissions") { activity.playbackInputPermissions() }
            if (permissions != lastPermissions) {
                report(JSONObject().put("event", "lunetInputPermissions").put("wallTimeMillis", System.currentTimeMillis())
                    .put("allowGamepadInput", permissions and 1 != 0).put("allowKeyboardMouseInput", permissions and 2 != 0)
                    .put("activeSessions", NativeBridge.nearbySnapshot()[0]).put("renderedCallbacks", NativeBridge.nearbySnapshot()[1]))
                lastPermissions = permissions
            }
        }
        clickLiveStreamTool(instrumentation, activity, "断开连接")
        await("Normal disconnect") { status().contains("连接已断开") }
        check(activity.awaitPlaybackIdle(5_000) && NativeBridge.nearbySnapshot()[0] == 0L)
        check(store.hosts().any { it.id == selectedFingerprint }) { "Disconnect removed pairing" }
        clickLunetView(instrumentation, activity, HomeUiText.addDevice)
        val saved = savedAfter.single { it.id == selectedFingerprint }
        clickLunetDialog(instrumentation, "${saved.name} · ${saved.endpoint}")
        await("Saved Host selection without another pairing request") {
            status().contains("配对完成") && !visibleText().contains("首次连接需在电脑上")
        }
        requireNotNull(store.load()).use { check(it.hostId == selectedFingerprint) }
        check(store.hosts() == savedAfter) { "Selecting a saved Host changed the saved host list" }
        return "Production Stream tab, pairing URI import, certificate-bound code, explicit host approval, encrypted pairing, negotiated playback, 120 callbacks, ${seconds}s observation and saved Host reuse passed. Pairing retained; callbacks are not delivered-FPS measurements.\n"
    } finally {
        instrumentation.onMainChecked("Finish normal pairing journey") { activity.finish() }
        check(activity.awaitPlaybackIdle(5_000)) { "Pairing journey left a playback owner" }
        if (paired) check(store.hosts().any { it.id == selectedFingerprint }) { "Activity shutdown removed pairing" }
    }
}
