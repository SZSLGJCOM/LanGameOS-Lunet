package com.langame.lunet

import android.content.SharedPreferences
import org.json.JSONObject

/** Older versions also stored manual settings in "good". Never offer a manual snapshot
 * as a verified trial or lose it on the first confirmation after an upgrade. */
internal class GameRecoveryPoints(private val prefs: SharedPreferences, key: String) {
    private val good = "$key.good"
    private val manual = "$key.manual"

    private fun read(name: String) = prefs.getString(name, null)?.let(::JSONObject)

    fun confirmed() = read(good)?.takeIf { it.has("trial") }
    fun snapshot() = read(manual) ?: read(good)?.takeIf { it.has("manual") }

    fun saveTrial(trial: JSONObject) {
        val edit = prefs.edit()
        if (!prefs.contains(manual)) {
            read(good)?.takeIf { it.has("manual") }?.let { edit.putString(manual, it.toString()) }
        }
        val point = JSONObject().put("trial", trial)
        check(edit.putString(good, point.toString()).commit()) { uiText(R.string.saves_config_good_failed) }
    }

    fun saveManual(config: JSONObject) {
        val edit = prefs.edit()
        if (read(good)?.has("manual") == true) edit.remove(good)
        val point = JSONObject().put("manual", config)
        check(edit.putString(manual, point.toString()).commit()) { uiText(R.string.saves_config_snapshot_failed) }
    }
}
