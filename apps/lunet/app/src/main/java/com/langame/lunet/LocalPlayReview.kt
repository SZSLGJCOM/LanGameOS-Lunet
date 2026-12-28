package com.langame.lunet

import android.app.Activity
import android.app.Dialog
import android.widget.Toast
import org.json.JSONObject
import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/** A player marks the scene. Neither a launch splash nor a fast interval implies playability. */
internal enum class PlayOutcome(private val labelId: Int) {
    Playable(R.string.files_playable), Graphics(R.string.files_graphics),
    Stutter(R.string.files_stutter), Interaction(R.string.files_interaction);

    val label get() = uiText(labelId)
}

internal class LocalPlayReview private constructor(
    private val window: JSONObject,
    val atMs: Long,
    val outcome: PlayOutcome?,
) {
    val trial = window.getJSONObject("trial")
    val game = trial.getString("game")
    private val stats = window.getJSONArray("intervalsUs").let { values ->
        GameplayWindow.summarize(LongArray(values.length()) { values.getLong(it) })
    }

    init {
        require(validKey.matches(game) && trial.getString("driver").isNotEmpty())
        trial.getJSONObject("config")
        trial.getJSONObject("versions")
        trial.getJSONObject("digests")
    }

    val summary get() = stats.summary()
    val label get() = "${outcome?.label ?: uiText(R.string.session_review_pending)} · ${date(atMs)}"

    fun show(activity: Activity): Dialog {
        val sheet = LunetSheet(activity, SessionMenuText.review, compact = true)
            .text(summary)
            .text(uiText(R.string.files_review_note))
            .action(uiText(R.string.files_skip)) {}
        for (choice in PlayOutcome.entries) {
            sheet.action(choice.label) {
                val directory = activity.noBackupFilesDir
                ComponentManager.submit({ save(directory, choice) }) { result ->
                    activity.runOnUiThread {
                        if (activity.isDestroyed || activity.isFinishing) return@runOnUiThread
                        val message = if (result.isSuccess) uiText(R.string.files_recorded)
                            else uiText(R.string.files_record_failed)
                        Toast.makeText(activity, message, Toast.LENGTH_SHORT).show()
                    }
                }
            }
        }
        return sheet.show()
    }

    /** The runtime and library live in different Android processes. Publish a complete
     * file with a single rename instead of sharing an in-memory preferences cache. */
    fun save(directory: File, choice: PlayOutcome) {
        val target = path(directory, game)
        Files.createDirectories(target.parentFile!!.toPath())
        val temp = File.createTempFile("review-", ".tmp", target.parentFile)
        try {
            val data = JSONObject().put("window", window).put("atMs", atMs).put("outcome", choice.name)
            temp.writeText(data.toString())
            Files.move(temp.toPath(), target.toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
        } finally {
            Files.deleteIfExists(temp.toPath())
        }
    }

    companion object {
        private val validKey = Regex("[A-Za-z0-9_-][A-Za-z0-9._-]{0,63}")

        fun date(ms: Long): String = SimpleDateFormat("yyyy-MM-dd HH:mm", Locale.ROOT).format(Date(ms))

        private fun path(directory: File, game: String): File {
            require(validKey.matches(game))
            return directory.resolve("play-reviews-v1").resolve("$game.json")
        }

        fun capture(handle: Long): LocalPlayReview? {
            val data = PlaySessionNative.gameTrialWindow(handle) ?: return null
            return LocalPlayReview(JSONObject(data), System.currentTimeMillis(), null)
        }

        fun read(directory: File, game: String): LocalPlayReview? {
            val file = path(directory, game)
            if (!file.exists()) return null
            val data = JSONObject(file.readText())
            val review = LocalPlayReview(data.getJSONObject("window"), data.getLong("atMs"),
                PlayOutcome.valueOf(data.getString("outcome")))
            require(review.game == game)
            return review
        }
    }
}
