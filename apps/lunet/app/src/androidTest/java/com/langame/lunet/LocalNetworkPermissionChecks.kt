package com.langame.lunet

import android.accessibilityservice.AccessibilityServiceInfo
import android.app.Instrumentation
import android.content.Context
import android.graphics.Bitmap
import android.os.Build
import android.os.SystemClock
import android.view.accessibility.AccessibilityNodeInfo
import java.util.concurrent.atomic.AtomicInteger

/** These probes click the real permission controller; shell setup runs between processes. */
internal fun verifyLocalNetworkPermission(instrumentation: Instrumentation, mode: String): String {
    check(Build.VERSION.SDK_INT == 37 && instrumentation.targetContext.applicationInfo.targetSdkVersion == 37)
    val context = instrumentation.targetContext
    val accessibility = instrumentation.uiAutomation.serviceInfo
    val previousFlags = accessibility.flags
    accessibility.flags = previousFlags or AccessibilityServiceInfo.FLAG_REPORT_VIEW_IDS
    instrumentation.uiAutomation.serviceInfo = accessibility
    check(!LocalNetworkPermission.granted(context)) { "Probe requires the app's LAN permission to be revoked before launch" }
    if (mode == "prompt") context.getSharedPreferences("permissions", Context.MODE_PRIVATE).edit().clear().commit()
    val activity = launchProbeActivity(instrumentation) as MainActivity
    val continued = AtomicInteger()
    try {
        instrumentation.onMainChecked("Request local network for one user action") {
            activity.withLocalNetwork { continued.incrementAndGet() }
        }
        if (mode == "prompt") {
            permissionAction(instrumentation, "permission_deny_button")
            awaitPermissionUi(instrumentation) { it.any { node -> node.text?.toString() == "允许局域网访问" } }
            check(continued.get() == 0 && !LocalNetworkPermission.granted(context))
            capturePermissionUi(instrumentation, "lunet-api37-permission-denied.png")
            clickLunetDialog(instrumentation, "继续授权")
            permissionAction(instrumentation, "permission_allow_button")
            awaitPermissionCondition { continued.get() == 1 }
            check(LocalNetworkPermission.granted(context))
            instrumentation.onMainChecked("A granted request continues once") {
                activity.withLocalNetwork { continued.incrementAndGet() }
            }
            check(continued.get() == 2)
            // Use the actual product entry after grant, including JNI discovery.
            clickLunetView(instrumentation, activity, HomeUiText.tabStream)
            clickLunetView(instrumentation, activity, HomeUiText.addDevice)
            awaitPermissionUi(instrumentation) { nodes ->
                nodes.any { it.text?.toString() == HomeUiText.scanQr && it.isVisibleToUser }
            }
            capturePermissionUi(instrumentation, "lunet-api37-discovery-authorized.png")
            clickLunetDialog(instrumentation, "取消")
            return "Android API37 real permission prompt denied without continuation, rationale retried, system grant resumed exactly once, granted re-entry and production JNI discovery entry passed. No remote host or physical device claim.\n"
        }
        check(mode == "settings")
        awaitPermissionUi(instrumentation) { it.any { node -> node.contentDescription?.toString()?.startsWith("打开系统设置") == true } }
        check(continued.get() == 0)
        clickLunetDialog(instrumentation, "打开系统设置")
        clickPlatformText(instrumentation, "Permissions")
        clickPlatformText(instrumentation, "Nearby devices")
        clickPlatformText(instrumentation, "Allow")
        check(LocalNetworkPermission.granted(context))
        repeat(3) {
            readShellReceipt(instrumentation, "input keyevent KEYCODE_BACK")
            instrumentation.waitForIdleSync()
        }
        awaitPermissionCondition {
            instrumentation.onMainChecked("Read permission recovery status") {
                activity.playbackStatus().contains("已允许局域网访问")
            }
        }
        check(continued.get() == 0) { "Returning from Settings resumed a stale connection" }
        instrumentation.onMainChecked("Fresh action after Settings grant") {
            activity.withLocalNetwork { continued.incrementAndGet() }
        }
        check(continued.get() == 1)
        capturePermissionUi(instrumentation, "lunet-api37-settings-recovered.png")
        return "Android API37 permanent denial opened real app Settings, Nearby devices grant recovered the app, old action stayed cancelled and a new user action continued once.\n"
    } finally {
        instrumentation.onMainChecked("Release permission probe") { activity.finish() }
        check(activity.awaitPlaybackIdle(5_000))
        instrumentation.waitForIdleSync()
        accessibility.flags = previousFlags
        instrumentation.uiAutomation.serviceInfo = accessibility
    }
}

private fun permissionAction(instrumentation: Instrumentation, id: String) {
    val node = awaitPermissionUi(instrumentation) { nodes -> nodes.any {
        it.viewIdResourceName?.endsWith(":id/$id") == true && it.isVisibleToUser
    } }.first { it.viewIdResourceName?.endsWith(":id/$id") == true && it.isVisibleToUser }
    check(node.packageName.toString().endsWith("permissioncontroller"))
    check(node.performAction(AccessibilityNodeInfo.ACTION_CLICK))
    instrumentation.waitForIdleSync()
}

private fun clickPlatformText(instrumentation: Instrumentation, text: String) {
    val nodes = awaitPermissionUi(instrumentation) { nodes -> nodes.any { it.text?.toString() == text && it.isVisibleToUser } }
    var node: AccessibilityNodeInfo? = nodes.first { it.text?.toString() == text && it.isVisibleToUser }
    repeat(6) {
        if (node?.isClickable == true && node?.performAction(AccessibilityNodeInfo.ACTION_CLICK) == true) {
            instrumentation.waitForIdleSync(); return
        }
        node = node?.parent
    }
    error("Platform action unavailable: $text")
}

private fun awaitPermissionUi(instrumentation: Instrumentation, ready: (List<AccessibilityNodeInfo>) -> Boolean): List<AccessibilityNodeInfo> {
    fun nodes(node: AccessibilityNodeInfo): List<AccessibilityNodeInfo> = listOf(node) +
        (0 until node.childCount).flatMap { node.getChild(it)?.let(::nodes).orEmpty() }
    var current = emptyList<AccessibilityNodeInfo>()
    val deadline = SystemClock.elapsedRealtime() + 10_000
    while (SystemClock.elapsedRealtime() < deadline) {
        instrumentation.uiAutomation.clearCache()
        current = instrumentation.uiAutomation.rootInActiveWindow?.let(::nodes).orEmpty()
        if (ready(current)) return current
        Thread.sleep(50)
    }
    error("Permission UI timed out: " + current.joinToString(" | ") {
        "${it.packageName}/${it.viewIdResourceName}: ${it.text ?: it.contentDescription} visible=${it.isVisibleToUser}"
    })
}

private fun awaitPermissionCondition(ready: () -> Boolean) {
    val deadline = SystemClock.elapsedRealtime() + 10_000
    while (SystemClock.elapsedRealtime() < deadline) { if (ready()) return; Thread.sleep(50) }
    error("Local network permission probe timed out")
}

private fun capturePermissionUi(instrumentation: Instrumentation, name: String) {
    instrumentation.waitForIdleSync()
    instrumentation.uiAutomation.waitForIdle(250, 5_000)
    val screenshot = requireNotNull(instrumentation.uiAutomation.takeScreenshot())
    try {
        requireNotNull(instrumentation.targetContext.getExternalFilesDir(null)).resolve(name).outputStream().use {
            check(screenshot.compress(Bitmap.CompressFormat.PNG, 100, it))
        }
    } finally { screenshot.recycle() }
}
