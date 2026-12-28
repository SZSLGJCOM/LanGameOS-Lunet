package com.langame.lunet

import android.content.Context

/** Local to one game. Arcade uses cabinet bits, Linux uses Android button codes. */
internal data class ActionChord(val rolling: Boolean = true, val keys: Set<Int> = emptySet()) {
    /** A layout change must never turn a saved three-button chord into a two-button one. */
    fun active(available: Set<Int>): Set<Int> =
        if (keys.size >= 2 && available.containsAll(keys)) keys else emptySet()

    fun label(choices: Map<Int, String>): String {
        val enabled = active(choices.keys)
        if (enabled.isEmpty()) return uiText(R.string.controls_chord_unset)
        return choices.keys.filter { it in enabled }.joinToString("+") { choices.getValue(it) }
    }

    fun save(context: Context, scope: String) {
        require(keys.size != 1 && keys.all { it > 0 })
        prefs(context).edit()
            .putBoolean("$scope/rolling", rolling)
            .putStringSet("$scope/keys", keys.mapTo(mutableSetOf()) { it.toString() })
            .apply()
    }

    companion object {
        private fun prefs(context: Context) = context.getSharedPreferences("lunet_action_chord", Context.MODE_PRIVATE)

        fun load(context: Context, scope: String): ActionChord {
            val values = prefs(context).all
            return ActionChord(values["$scope/rolling"] as? Boolean ?: true, readKeys(values["$scope/keys"]))
        }

        internal fun readKeys(stored: Any?): Set<Int> {
            if (stored !is Set<*> || stored.size < 2) return emptySet()
            val result = mutableSetOf<Int>()
            for (raw in stored) {
                val code = (raw as? String)?.toIntOrNull() ?: return emptySet()
                if (code <= 0 || !result.add(code)) return emptySet()
            }
            return result
        }
    }
}
