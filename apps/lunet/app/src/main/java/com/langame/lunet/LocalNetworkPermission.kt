package com.langame.lunet

import android.Manifest
import android.app.Activity
import android.app.Dialog
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings

/** One visible user action owns the request; leaving the screen discards its continuation. */
internal class LocalNetworkPermission(
    private val activity: Activity,
    private val visible: () -> Boolean,
    private val status: (String) -> Unit,
) : AutoCloseable {
    private var pending: (() -> Unit)? = null
    private var dialog: Dialog? = null
    private var requesting = false
    private var returningFromSettings = false
    // Session activities can construct this helper before Android attaches their base context.
    private val preferences by lazy { activity.getSharedPreferences("permissions", Context.MODE_PRIVATE) }

    fun request(proceed: () -> Unit) {
        if (!visible() || activity.isDestroyed || activity.isFinishing) return
        if (granted(activity)) { proceed(); return }
        if (requesting || dialog != null) return
        pending = proceed
        val asked = preferences.getBoolean("localNetworkRequested", false)
        if (asked) showExplanation() else requestSystemPermission()
    }

    private fun requestSystemPermission() {
        requesting = true
        preferences.edit().putBoolean("localNetworkRequested", true).apply()
        activity.requestPermissions(arrayOf(Manifest.permission.ACCESS_LOCAL_NETWORK), REQUEST)
    }

    fun result(requestCode: Int): Boolean {
        if (requestCode != REQUEST) return false
        requesting = false
        if (granted(activity)) {
            val proceed = pending
            pending = null
            if (visible() && !activity.isDestroyed && !activity.isFinishing) proceed?.invoke()
        } else {
            status(uiText(R.string.stream_network_denied))
            if (pending != null && visible()) showExplanation()
        }
        return true
    }

    private fun showExplanation() {
        val proceed = pending
        val retry = activity.shouldShowRequestPermissionRationale(Manifest.permission.ACCESS_LOCAL_NETWORK)
        val sheet = LunetSheet(activity, uiText(R.string.stream_network_permission))
            .text(HomeUiText.localNetworkBody)
        if (retry) sheet.action(uiText(R.string.stream_network_continue)) {
            dialog = null
            pending = proceed
            requestSystemPermission()
        } else sheet.action(uiText(R.string.controls_open_settings), description = uiText(R.string.stream_network_settings_hint)) {
            pending = null
            returningFromSettings = true
            activity.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                Uri.fromParts("package", activity.packageName, null)))
        }
        sheet.action(uiText(R.string.stream_skip_connection)) { cancel() }
        dialog = sheet.show().also { shown ->
            shown.setOnDismissListener { if (dialog === shown) { dialog = null; pending = null } }
        }
    }

    fun resumed() {
        if (!returningFromSettings) return
        returningFromSettings = false
        status(if (granted(activity)) uiText(R.string.stream_network_granted)
            else uiText(R.string.stream_network_pending))
    }

    fun cancel() { pending = null; dialog?.dismiss(); dialog = null }
    override fun close() { cancel(); returningFromSettings = false }

    companion object {
        private const val REQUEST = 7401
        fun granted(context: Context): Boolean = Build.VERSION.SDK_INT < 37 ||
            context.checkSelfPermission(Manifest.permission.ACCESS_LOCAL_NETWORK) == PackageManager.PERMISSION_GRANTED
    }
}
