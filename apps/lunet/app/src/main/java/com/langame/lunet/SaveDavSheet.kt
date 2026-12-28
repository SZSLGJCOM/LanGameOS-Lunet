package com.langame.lunet

import android.text.InputFilter
import android.text.InputType
import android.view.View
import android.view.WindowManager
import android.view.inputmethod.EditorInfo
import android.widget.LinearLayout
import android.widget.Toast
import java.util.concurrent.atomic.AtomicBoolean

internal object SaveDavSheet {
    fun localAccess(sheet: LunetSheet, activity: MainActivity) {
        if (LocalNetworkPermission.granted(activity)) return
        sheet.action(uiText(R.string.saves_dav_allow_lan), description = uiText(R.string.saves_dav_allow_lan_desc), dismissBeforeAction = false) {
            activity.withLocalNetwork {
                Toast.makeText(activity, uiText(R.string.saves_dav_allowed), Toast.LENGTH_SHORT).show()
            }
        }
    }

    fun show(activity: MainActivity, key: String, title: TransferTitle, prefix: String, folder: String,
             ready: () -> Unit) {
        fun field(label: String, variation: Int, limit: Int) = LunetStyle.input(activity, label).apply {
            contentDescription = label
            inputType = InputType.TYPE_CLASS_TEXT or variation or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            imeOptions = EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING or EditorInfo.IME_FLAG_NO_EXTRACT_UI or
                (if (variation == InputType.TYPE_TEXT_VARIATION_PASSWORD) EditorInfo.IME_ACTION_DONE else EditorInfo.IME_ACTION_NEXT)
            isSaveEnabled = false
            importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO
            filters = arrayOf(InputFilter.LengthFilter(limit))
            layoutParams = LinearLayout.LayoutParams(-1, -2).apply { topMargin = activity.dp(8) }
        }

        val address = field(uiText(R.string.update_mirror_address), InputType.TYPE_TEXT_VARIATION_URI, 2048)
        val username = field(uiText(R.string.saves_dav_username), InputType.TYPE_TEXT_VARIATION_NORMAL, 256)
        val password = field(uiText(R.string.saves_dav_password), InputType.TYPE_TEXT_VARIATION_PASSWORD, 1024)
        val status = LunetStyle.text(activity, "", 14f, LunetStyle.accent).apply {
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
        val active = AtomicBoolean(true)
        var busy = false
        val sheet = LunetSheet(activity, uiText(R.string.saves_dav_title))
            .text(uiText(R.string.saves_dav_folder))
            .view(address).view(username).view(password)
            .text(uiText(R.string.saves_dav_privacy))
            .onClosing {
                active.set(false)
                password.text.clear()
                username.text.clear()
                address.text.clear()
            }
        sheet.dialog.window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        localAccess(sheet, activity)
        sheet.view(status).action(uiText(R.string.saves_dav_connect), dismissBeforeAction = false) {
            if (busy) return@action
            val login = try {
                SaveDavLogin(address.text.toString(), username.text.toString(), password.text.toString())
            } catch (invalid: IllegalArgumentException) {
                status.text = invalid.message
                return@action
            }
            busy = true
            val inputs = listOf(address, username, password)
            inputs.forEach { it.isEnabled = false }
            status.text = uiText(R.string.saves_dav_checking)
            val context = activity.applicationContext
            ComponentManager.submit({
                SaveSyncStorage.bindWebDav(context, key, title, prefix, folder, login, active::get)
            }) { result ->
                activity.runOnUiThread {
                    if (!active.get() || activity.isDestroyed || activity.isFinishing) return@runOnUiThread
                    result.fold({
                        sheet.dialog.dismiss()
                        ready()
                    }, { failure ->
                        busy = false
                        inputs.forEach { it.isEnabled = true }
                        status.text = failure.message ?: uiText(R.string.saves_dav_failed)
                    })
                }
            }
        }.action(uiText(R.string.action_cancel)) {}.show()
    }
}
