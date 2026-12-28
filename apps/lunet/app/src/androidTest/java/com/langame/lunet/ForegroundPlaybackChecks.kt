package com.langame.lunet

import android.app.Instrumentation
import android.os.SystemClock

/** Call only after live decoded audio/video, then verify the real Activity stop boundary. */
internal fun verifyForegroundPlaybackStop(instrumentation: Instrumentation, activity: MainActivity) {
    val active = NativeBridge.nearbySnapshot()
    check(active[0] == 1L && active[1] > 0 && active[3] > 0 && active[4] > 0)
    instrumentation.onMainChecked("Send playing task to background") { check(activity.moveTaskToBack(true)) }
    val deadline = SystemClock.elapsedRealtime() + 8_000
    // Surface destruction may precede Activity.onStop during the system transition.
    // Wait for the product's stopped state before bringing the task forward again.
    fun stopped() = instrumentation.onMainChecked("Observe Activity stop") {
        activity.playbackStatus().contains("连接已暂停")
    }
    while ((!stopped() || NativeBridge.nearbySnapshot()[0] != 0L) && SystemClock.elapsedRealtime() < deadline) Thread.sleep(40)
    check(stopped()) { "Background transition did not reach Activity.onStop" }
    check(NativeBridge.nearbySnapshot()[0] == 0L && activity.awaitPlaybackIdle(5_000)) {
        "Backgrounded Activity retained media resources"
    }
    check(Thread.getAllStackTraces().keys.none {
        it.isAlive && it.name in setOf("lunet-nearby-render", "lunet-render-events")
    }) { "Backgrounded Activity retained its Surface callback owner" }
    val component = "${activity.packageName}/${MainActivity::class.java.name}"
    val receipt = readShellReceipt(instrumentation, "am start --activity-reorder-to-front -n $component")
    check(!receipt.contains("Error:") && !receipt.contains("Exception")) { receipt }
    awaitFixtureForeground(instrumentation, activity)
    check(!activity.isDestroyed && NativeBridge.nearbySnapshot()[0] == 0L) {
        "Returning to the app automatically resumed retired media"
    }
}
