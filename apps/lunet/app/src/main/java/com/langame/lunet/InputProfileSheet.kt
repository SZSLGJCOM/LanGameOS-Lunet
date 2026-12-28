package com.langame.lunet

import android.app.Activity
import android.os.Handler
import android.os.Looper
import org.json.JSONObject

/** Pad mapping / on-screen controls of a game (or the default), stored by Rust. */
internal object InputProfileSheet {
    private val main = Handler(Looper.getMainLooper())
    private val SWAPS = listOf("A" to "B", "X" to "Y")
    private val OPACITIES = listOf(0.3, 0.5, 0.8)

    fun show(activity: Activity, game: String?) {
        ComponentManager.submit({ ComponentManager.inputProfile(activity, game) }) { result ->
            main.post {
                if (activity.isFinishing || activity.isDestroyed) return@post
                result.fold(
                    onSuccess = { render(activity, game, it) },
                    onFailure = {
                        LunetSheet(activity, uiText(R.string.controls_buttons))
                            .text(uiText(R.string.controls_load_failed, it.message)).show()
                    },
                )
            }
        }
    }

    private fun render(activity: Activity, game: String?, reply: JSONObject) {
        val profile = reply.getJSONObject("profile")
        val title = if (game == null) uiText(R.string.controls_default_layout) else uiText(R.string.controls_game_layout)
        val gameDefault = PadProfiles.gameDefault(activity, ScreenPadLayout.key(game, null), reply.optString("source"))
        val source = when (reply.optString("source")) {
            "game" -> uiText(R.string.controls_custom_game)
            "default" -> uiText(R.string.controls_uses_default)
            else -> when (gameDefault?.rightMouse) {
                true -> uiText(R.string.controls_touch_mouse)
                false -> uiText(R.string.controls_touch_gamepad)
                null -> uiText(R.string.controls_built_in)
            }
        }
        val sheet = LunetSheet(activity, title).text(source)
        val visible = gameDefault == null && profile.optBoolean("showControls", true)
        sheet.section(uiText(R.string.controls_on_screen))
        sheet.action(uiText(R.string.controls_show_buttons), selected = visible,
            description = uiText(if (visible) R.string.controls_tap_to_hide else R.string.controls_tap_to_show)) {
            save(activity, game) { it.put("showControls", !visible) }
        }
        val opacity = profile.optDouble("opacity", 0.5)
        for (o in OPACITIES) {
            sheet.action(uiText(R.string.controls_opacity_value, (o * 100).toInt()), selected = kotlin.math.abs(opacity - o) < 0.01) {
                save(activity, game) { it.put("opacity", o) }
            }
        }
        sheet.section(uiText(R.string.controls_mapping))
        val remap = profile.optJSONObject("remap") ?: JSONObject()
        for ((a, b) in SWAPS) {
            val swapped = remap.optString(a) == b && remap.optString(b) == a
            sheet.action(uiText(R.string.controls_swap, a, b), selected = swapped,
                description = uiText(if (swapped) R.string.controls_swapped else R.string.controls_nintendo_layout)) {
                save(activity, game) { p ->
                    val m = p.optJSONObject("remap") ?: JSONObject().also { p.put("remap", it) }
                    if (swapped) { m.remove(a); m.remove(b) } else { m.put(a, b); m.put(b, a) }
                }
            }
        }
        if (game != null) {
            sheet.action(uiText(R.string.controls_default_layout), description = uiText(R.string.controls_default_hint)) { show(activity, null) }
        }
        if (reply.optString("source") == "game" || (game == null && reply.optString("source") == "default")) {
            sheet.action(uiText(R.string.action_reset), destructive = true) {
                run(activity, game) { ComponentManager.removeInputProfile(activity, game) }
            }
        }
        sheet.show()
    }

    private fun save(activity: Activity, game: String?, change: (JSONObject) -> Unit) {
        run(activity, game) {
            val profile = ComponentManager.inputProfile(activity, game).getJSONObject("profile")
            change(profile)
            ComponentManager.setInputProfile(activity, game, profile)
        }
    }

    private fun run(activity: Activity, game: String?, block: () -> Unit) {
        ComponentManager.submit(block) { result ->
            main.post {
                if (activity.isFinishing || activity.isDestroyed) return@post
                result.exceptionOrNull()?.let {
                    LunetSheet(activity, uiText(R.string.controls_buttons))
                        .text(uiText(R.string.controls_update_failed, it.message)).show()
                }
                    ?: show(activity, game)
            }
        }
    }
}
