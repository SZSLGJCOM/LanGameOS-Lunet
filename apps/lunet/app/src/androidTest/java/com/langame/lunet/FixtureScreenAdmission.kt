package com.langame.lunet

import android.app.Activity
import android.app.Instrumentation
import android.app.KeyguardManager
import android.os.PowerManager
import java.util.concurrent.atomic.AtomicReference

/** Scope screen admission to the instrumented activity, without device policy changes. */
internal fun prepareFixtureScreen(activity: Activity) {
    if (activity !is MainActivity) return
    activity.setTurnScreenOn(true)
    val keyguard = requireNotNull(activity.getSystemService(KeyguardManager::class.java))
    if (!keyguard.isDeviceSecure) activity.setShowWhenLocked(true)
}

internal fun restoreFixtureScreen(activity: Activity) {
    if (activity !is MainActivity) return
    activity.setShowWhenLocked(false)
    activity.setTurnScreenOn(false)
}

internal fun awaitFixtureForeground(instrumentation: Instrumentation, activity: Activity) {
    val power = requireNotNull(activity.getSystemService(PowerManager::class.java))
    val keyguard = requireNotNull(activity.getSystemService(KeyguardManager::class.java))
    val dismissal = AtomicReference("not-requested")
    val deadline = System.nanoTime() + 10_000_000_000L
    try {
        while (System.nanoTime() < deadline) {
            check(!keyguard.isKeyguardLocked || !keyguard.isDeviceSecure) {
                "Secure lock screen is active; unlock the device before the physical test"
            }
            var visible = false
            var focused = false
            instrumentation.runOnMainSync {
                check(!activity.isDestroyed && !activity.isFinishing) { "Probe activity closed before foreground admission" }
                visible = activity.window.decorView.isShown
                focused = activity.hasWindowFocus()
                if (visible && power.isInteractive && keyguard.isKeyguardLocked &&
                    dismissal.compareAndSet("not-requested", "requested")) {
                    keyguard.requestDismissKeyguard(activity, object : KeyguardManager.KeyguardDismissCallback() {
                        override fun onDismissSucceeded() { dismissal.set("succeeded") }
                        override fun onDismissCancelled() { dismissal.set("cancelled") }
                        override fun onDismissError() { dismissal.set("error") }
                    })
                }
            }
            check(dismissal.get() !in setOf("cancelled", "error")) {
                "Lock screen dismissal ${dismissal.get()}; unlock the device before the physical test"
            }
            if (power.isInteractive && !keyguard.isKeyguardLocked && visible && focused) return
            Thread.sleep(50)
        }
        error("Probe foreground timed out: interactive=${power.isInteractive}, locked=${keyguard.isKeyguardLocked}, dismissal=${dismissal.get()}")
    } finally {
        instrumentation.runOnMainSync { restoreFixtureScreen(activity) }
    }
}
