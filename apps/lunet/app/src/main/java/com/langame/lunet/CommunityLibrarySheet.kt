package com.langame.lunet

import android.app.Activity
import android.text.InputFilter
import android.text.InputType
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

internal object CommunityLibrarySheet {
    private val worker = Executors.newSingleThreadExecutor { task -> Thread(task, "lunet-community") }

    fun show(
        activity: Activity, title: TransferTitle, name: String, previous: String,
        received: (base: String, text: String) -> Unit,
    ) {
        val input = LunetStyle.input(activity, uiText(R.string.setup_community_url)).apply {
            contentDescription = hint
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            filters = arrayOf(InputFilter.LengthFilter(1024))
            setText(previous)
            setSelection(text.length)
        }
        val sheet = LunetSheet(activity, uiText(R.string.setup_community_title), compact = true)
            .text(uiText(R.string.setup_community_description))
            .view(input)
        sheet.action(uiText(R.string.setup_community_review), dismissBeforeAction = false) {
            val base = input.text.toString().trim()
            val target = try {
                CommunityLibrary.target(base, title)
            } catch (error: IllegalArgumentException) {
                input.error = error.message
                input.requestFocus()
                return@action
            }
            sheet.dialog.dismiss()
            val identifier = if (title.source == "steam") uiText(R.string.setup_community_steam_id) else uiText(R.string.setup_community_game_hash)
            LunetSheet(activity, name, compact = true)
                .text(uiText(R.string.setup_community_privacy, identifier))
                .text(target.toExternalForm())
                .action(uiText(R.string.setup_community_fetch)) { fetch(activity, title, base, received) }
                .action(uiText(R.string.setup_community_change)) { show(activity, title, name, base, received) }
                .show()
        }.show()
    }

    private fun fetch(activity: Activity, title: TransferTitle, base: String, received: (String, String) -> Unit) {
        val closed = AtomicBoolean(false)
        val progress = LunetSheet(activity, uiText(R.string.setup_community_loading), compact = true)
            .onClosing { closed.set(true) }
            .action(uiText(R.string.setup_community_cancel)) {}.show()
        worker.execute {
            val result = runCatching { CommunityLibrary.fetch(base, title, closed::get) }
            activity.runOnUiThread {
                if (closed.get() || activity.isFinishing || activity.isDestroyed) return@runOnUiThread
                progress.dismiss()
                result.fold({ received(base, it) }, { error ->
                    LunetSheet(activity, uiText(R.string.setup_community_failed), compact = true)
                        .text(error.message ?: uiText(R.string.setup_community_retry))
                        .action(uiText(R.string.action_retry)) { fetch(activity, title, base, received) }
                        .show()
                })
            }
        }
    }
}
