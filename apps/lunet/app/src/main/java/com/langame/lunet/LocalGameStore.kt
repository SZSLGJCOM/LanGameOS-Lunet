package com.langame.lunet

import android.content.Context
import org.json.JSONArray
import org.json.JSONException

/** Earlier versions kept folder grants. Never release a grant still shared with that library. */
internal class LocalGameStore(context: Context) {
    private val prefs = context.getSharedPreferences("home_local_games", Context.MODE_PRIVATE)

    fun folderUris(): List<String> =
        prefs.getString("folders", null).orEmpty().lineSequence().map { it.trim() }.filter { it.isNotEmpty() }.toList()

    /** The old scan is a hint to reimport, never a list of launch targets. */
    fun previousFileCount(): Int {
        val raw = prefs.getString("games", null) ?: return 0
        return try {
            val files = JSONArray(raw)
            (0 until files.length()).count { index ->
                val entry = files.optJSONObject(index) ?: return@count false
                val kind = entry.optString("kind")
                (kind == "Windows" || kind == "Linux") && entry.has("name") && entry.has("uri")
            }
        } catch (_: JSONException) {
            0
        }
    }
}
