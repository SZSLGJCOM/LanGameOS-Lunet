package com.langame.lunet

import android.accessibilityservice.AccessibilityService
import android.app.Activity
import android.app.Instrumentation
import android.graphics.Rect
import android.os.SystemClock
import android.view.View
import android.view.ViewGroup
import android.view.accessibility.AccessibilityNodeInfo
import android.view.inspector.WindowInspector
import android.widget.TextView

internal fun descendants(view: View): List<View> = buildList {
    fun visit(node: View) {
        add(node)
        if (node is ViewGroup) for (index in 0 until node.childCount) visit(node.getChildAt(index))
    }
    visit(view)
}

internal fun lunetViews(activity: Activity): List<View> = descendants(activity.findViewById(android.R.id.content))

internal fun focusedWindowViews(): List<View> =
    WindowInspector.getGlobalWindowViews().lastOrNull { it.isShown && it.hasWindowFocus() }
        ?.let(::descendants).orEmpty()

internal fun Instrumentation.awaitUi(
    label: String,
    onPending: () -> Unit = {},
    ready: () -> Boolean,
) {
    val deadline = SystemClock.elapsedRealtime() + 8_000
    while (SystemClock.elapsedRealtime() < deadline) {
        if (onMainChecked(label, ready)) {
            waitForIdleSync()
            return
        }
        onPending()
        Thread.sleep(50)
    }
    error("UI did not settle: $label")
}

internal fun clickLunetView(instrumentation: Instrumentation, activity: Activity, label: String) {
    instrumentation.onMainChecked("Click $label") {
        val view = lunetViews(activity).single { it.isShown && it.isClickable &&
            (it.contentDescription?.toString() == label || (it is TextView && it.text.toString() == label)) }
        check(view.isEnabled && view.performClick()) { "Unavailable control: $label" }
    }
    instrumentation.waitForIdleSync()
}

/** Run on the UI thread once the live toolbar reaches the requested state. Returns whether Back was sent. */
internal fun Instrumentation.withLiveStreamToolbar(
    activity: Activity,
    visible: Boolean = true,
    requireInput: Boolean = false,
    onReady: (List<View>) -> Unit = {},
): Boolean {
    check(activity is MainActivity)
    val owner = onMainChecked("Read live stream owner") {
        check(lunetViews(activity).filterIsInstance<StreamChrome>().single().isShown)
        activity.playbackSessionIdentity()
    }
    check(owner != 0L) { "Missing live stream owner" }
    // First immersive entry can put System UI above the stream and consume the next Back.
    uiAutomation.rootInActiveWindow?.findAccessibilityNodeInfosByText("Got it")
        ?.firstOrNull { it.packageName == "com.android.systemui" }
        ?.let { check(it.performAction(AccessibilityNodeInfo.ACTION_CLICK)); waitForIdleSync() }
    val deadline = SystemClock.elapsedRealtime() + 10_000
    var sentBack = false
    while (SystemClock.elapsedRealtime() < deadline) {
        var pressBack = false
        val done = onMainChecked("Await live stream toolbar visible=$visible") {
            val views = lunetViews(activity)
            val chrome = views.filterIsInstance<StreamChrome>().single()
            check(chrome.isShown && !activity.isFinishing && !activity.isDestroyed &&
                activity.playbackSessionIdentity() == owner) { "Stream left the foreground or changed owner" }
            check(views.none { it is GuestImeAnchor || it is TouchpadControls && it.keyboardVisible }) {
                "Close the stream keyboard before operating the toolbar"
            }
            // Back before first presentation would cancel the connection. Wait for the production UI too.
            val tools = descendants(chrome)
            if (!chrome.hasWindowFocus() || tools.any { it.contentDescription == "连接进度" && it.isShown })
                return@onMainChecked false
            val snapshot = NativeBridge.nearbySnapshot()
            check(snapshot[0] == 1L && snapshot[1] > 0L) { "No active rendered stream" }
            val keyboard = tools.single { it.contentDescription == "键盘" }
            if (requireInput && !keyboard.isEnabled) return@onMainChecked false
            if (chrome.toolbarVisible != visible) {
                pressBack = !sentBack
                return@onMainChecked false
            }
            check(keyboard.isShown == visible)
            onReady(tools)
            true
        }
        if (done) {
            waitForIdleSync()
            return sentBack
        }
        if (pressBack) {
            check(uiAutomation.performGlobalAction(AccessibilityService.GLOBAL_ACTION_BACK)) {
                "System Back accessibility action was unavailable"
            }
            sentBack = true
        }
        SystemClock.sleep(50)
    }
    error("Live toolbar did not settle: visible=$visible, requireInput=$requireInput, sentBack=$sentBack")
}

internal fun clickLiveStreamTool(test: Instrumentation, activity: Activity, label: String, requireInput: Boolean = false) {
    // Click on the same UI turn as the visibility check so the idle timer cannot win the race.
    test.withLiveStreamToolbar(activity, requireInput = requireInput) { views ->
        val button = views.single { it.contentDescription == label && it.isShown && it.isClickable }
        check(button.isEnabled && button.performClick()) { "Unavailable stream tool: $label" }
    }
}

internal fun clickLunetDialog(instrumentation: Instrumentation, label: String) {
    instrumentation.waitForIdleSync()
    fun nodes(node: AccessibilityNodeInfo): List<AccessibilityNodeInfo> = listOf(node) +
        (0 until node.childCount).flatMap { node.getChild(it)?.let(::nodes).orEmpty() }
    val deadline = SystemClock.elapsedRealtime() + 8_000
    var visibleLabels = ""
    var scrollBackward = false
    while (SystemClock.elapsedRealtime() < deadline) {
        // A view remains isShown outside a ScrollView's viewport. Reveal the actual
        // row and verify its bounds before clicking, rather than bypassing scrolling.
        var nativeTargetFound = false
        val clicked = instrumentation.onMainChecked("Reveal dialog action $label") {
            val all = focusedWindowViews()
            visibleLabels = all.filter { it.isShown }.mapNotNull {
                it.contentDescription ?: (it as? TextView)?.text
            }.joinToString(" | ")
            val matches = all.filter { it.isShown &&
                (it.contentDescription?.toString() == label || (it is TextView && it.text.toString() == label)) }
            val target = matches.firstNotNullOfOrNull { match ->
                generateSequence(match) { it.parent as? View }.firstOrNull { it.isClickable }
            }
            nativeTargetFound = target != null
            if (target == null || !target.isEnabled || target.width == 0 || target.height == 0) false
            else {
                val bounds = Rect()
                val visible = target.getGlobalVisibleRect(bounds) &&
                    bounds.width() == target.width && bounds.height() == target.height
                if (visible) target.performClick()
                else { target.requestRectangleOnScreen(Rect(0, 0, target.width, target.height), true); false }
            }
        }
        if (clicked) { instrumentation.waitForIdleSync(); return }
        if (nativeTargetFound) {
            instrumentation.waitForIdleSync()
            Thread.sleep(50)
            continue
        }

        val all = instrumentation.uiAutomation.rootInActiveWindow?.let(::nodes).orEmpty()
        all.firstOrNull { it.packageName == "com.android.systemui" && it.text?.toString() == "Got it" }
            ?.performAction(AccessibilityNodeInfo.ACTION_CLICK)
        visibleLabels = all.filter { it.isVisibleToUser }.mapNotNull { it.text ?: it.contentDescription }.joinToString(" | ")
        val matches = all.filter { it.packageName == instrumentation.targetContext.packageName &&
            (it.text?.toString() == label || it.contentDescription?.toString() == label) }
        for (node in matches) {
            if (!node.isVisibleToUser) {
                node.performAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SHOW_ON_SCREEN.id)
                continue
            }
            var target: AccessibilityNodeInfo? = node
            repeat(5) {
                if (target?.isVisibleToUser == true && target?.isClickable == true && target?.isEnabled == true &&
                    target?.performAction(AccessibilityNodeInfo.ACTION_CLICK) == true) {
                    instrumentation.waitForIdleSync(); return
                }
                target = target?.parent
            }
        }
        if (matches.isEmpty()) {
            val action = if (scrollBackward) AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD else AccessibilityNodeInfo.ACTION_SCROLL_FORWARD
            val scrolled = all.filter { it.packageName == instrumentation.targetContext.packageName && it.isScrollable }
                .any { it.performAction(action) }
            if (!scrolled) scrollBackward = !scrollBackward
        }
        instrumentation.waitForIdleSync()
        Thread.sleep(50)
    }
    error("Dialog action unavailable: $label; visible: $visibleLabels")
}
