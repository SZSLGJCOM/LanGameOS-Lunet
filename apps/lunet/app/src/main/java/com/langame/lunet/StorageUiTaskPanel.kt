package com.langame.lunet

import android.app.Activity
import android.app.Application
import android.app.Dialog
import android.os.Bundle
import android.view.View

/** Owns one asynchronous storage panel. Closing revokes UI and queued admission synchronously. */
internal class StorageUiTaskPanel(private val activity: Activity, private val task: StorageUiTask,
    sheet: LunetSheet) {
    private val app = activity.application
    private var registered = false
    private val dialog: Dialog
    private val lifecycle = object : Application.ActivityLifecycleCallbacks {
        override fun onActivityDestroyed(host: Activity) { if (host === activity) close() }
        override fun onActivityCreated(host: Activity, state: Bundle?) = Unit
        override fun onActivityStarted(host: Activity) = Unit
        override fun onActivityResumed(host: Activity) = Unit
        override fun onActivityPaused(host: Activity) = Unit
        override fun onActivityStopped(host: Activity) = Unit
        override fun onActivitySaveInstanceState(host: Activity, state: Bundle) = Unit
    }
    private val attachment = object : View.OnAttachStateChangeListener {
        override fun onViewAttachedToWindow(view: View) = Unit
        override fun onViewDetachedFromWindow(view: View) { revoke() }
    }

    init {
        // onClosing runs before Dialog.dismiss, not its asynchronously delivered OnDismissListener.
        sheet.alsoOnClosing(::revoke)
        dialog = sheet.show()
        dialog.window?.decorView?.addOnAttachStateChangeListener(attachment)
        dialog.setOnDismissListener { revoke() }
        app.registerActivityLifecycleCallbacks(lifecycle)
        registered = true
        if (activity.isFinishing || activity.isDestroyed || !dialog.isShowing) close()
    }

    private fun revoke() {
        task.close()
        if (registered) {
            registered = false
            app.unregisterActivityLifecycleCallbacks(lifecycle)
        }
    }

    fun close() {
        revoke()
        dialog.dismiss()
        dialog.window?.decorView?.removeOnAttachStateChangeListener(attachment)
    }

    /** Main thread: validate before programmatic dismissal, then retire even successful UI ownership. */
    fun complete(beforeClose: () -> Unit = {}): Boolean {
        val deliver = task.finish() && !activity.isFinishing && !activity.isDestroyed && dialog.isShowing
        if (deliver) beforeClose()
        close()
        return deliver
    }
}
