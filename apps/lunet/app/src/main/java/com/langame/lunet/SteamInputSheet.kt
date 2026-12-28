package com.langame.lunet

import android.app.Activity
import android.text.InputFilter
import android.view.inputmethod.EditorInfo

/** Steam owns the preview, application and account-specific persistence of community layouts. */
internal fun showSteamInput(activity: Activity, game: SteamGame, launch: (SteamClientAction.ControllerConfig?) -> Unit) {
    val field = LunetStyle.input(activity, uiText(R.string.steam_input_layout)).apply {
        tag = "steam-input-id"
        filters = arrayOf(InputFilter.LengthFilter(128))
    }
    val sheet = LunetSheet(activity, "Steam Input · ${game.title}", compact = true)
        .text(uiText(R.string.steam_input_hint))
        .view(field)
    fun preview() {
        val command = SteamClientAction.controllerConfig(game.appId, field.text.toString())
        if (command == null) {
            field.error = uiText(R.string.steam_invalid_layout, game.appId)
            field.requestFocus()
            return
        }
        sheet.dialog.dismiss()
        launch(command)
    }
    field.setOnEditorActionListener { _, action, _ ->
        (action == EditorInfo.IME_ACTION_DONE).also { if (it) preview() }
    }
    sheet.action(uiText(R.string.steam_preview_layout), dismissBeforeAction = false) { preview() }
        .action(uiText(R.string.steam_launch_via), icon = R.drawable.ic_play) { launch(null) }.show()
}
