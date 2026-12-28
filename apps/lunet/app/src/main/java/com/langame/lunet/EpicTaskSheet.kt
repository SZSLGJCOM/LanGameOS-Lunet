package com.langame.lunet

import android.app.Activity
import android.os.SystemClock
import android.view.View
import java.util.concurrent.atomic.AtomicBoolean

/** Whole-game hashing and downloads must not monopolise the component thread. */
internal object EpicTaskSheet {
    fun <T> run(
        activity: Activity, title: String, description: String, cancel: String, discard: (T) -> Unit = {},
        task: (() -> Boolean, (String) -> Unit) -> T, done: (T) -> Unit,
    ) {
        val active = AtomicBoolean(true)
        val line = LunetStyle.text(activity, uiText(R.string.epic_preparing), 14f, LunetStyle.secondary).apply {
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
            setPadding(activity.dp(12), 0, activity.dp(12), activity.dp(10))
        }
        val dialog = LunetSheet(activity, title).text(description).view(line)
            .onClosing { active.set(false) }.action(cancel) {}.show()
        activity.lifecycleOnDestroy(dialog, active)
        Thread({
            var nextUpdate = 0L
            val result = runCatching {
                task(active::get) { message ->
                    val now = SystemClock.elapsedRealtime()
                    if (now >= nextUpdate && active.get()) {
                        nextUpdate = now + 500
                        activity.runOnUiThread { if (active.get()) line.text = message }
                    }
                }
            }
            activity.runOnUiThread {
                if (!active.get() || !dialog.isShowing || activity.isFinishing || activity.isDestroyed) {
                    result.onSuccess(discard)
                    return@runOnUiThread
                }
                dialog.dismiss()
                result.fold(done) { error ->
                    // Network exceptions can contain a signed redirect URL.
                    val message = when (error) {
                        is RuntimeDataLease.Busy -> uiText(R.string.epic_busy)
                        is EpicBootstrap.Failure -> error.message
                        else -> null
                    }
                    LunetSheet(activity, uiText(R.string.epic_failed))
                        .text(message ?: uiText(R.string.epic_retry_hint))
                        .show()
                }
            }
        }, "lunet-epic-task").start()
    }

    private fun Activity.lifecycleOnDestroy(dialog: android.app.Dialog, active: AtomicBoolean) {
        val owner = this
        val observer = object : android.app.Application.ActivityLifecycleCallbacks {
            override fun onActivityDestroyed(a: Activity) {
                if (a !== owner) return
                active.set(false)
                dialog.dismiss()
            }
            override fun onActivityCreated(a: Activity, state: android.os.Bundle?) = Unit
            override fun onActivityStarted(a: Activity) = Unit
            override fun onActivityResumed(a: Activity) = Unit
            override fun onActivityPaused(a: Activity) = Unit
            override fun onActivityStopped(a: Activity) = Unit
            override fun onActivitySaveInstanceState(a: Activity, state: android.os.Bundle) = Unit
        }
        registerActivityLifecycleCallbacks(observer)
        dialog.setOnDismissListener { active.set(false); unregisterActivityLifecycleCallbacks(observer) }
    }
}
