package com.langame.lunet

import android.app.Activity
import android.content.Intent
import android.text.InputType
import java.net.URI

internal object UpdateOptions {
    private fun sourceName(url: String): String = when (val host = URI(url).host) {
        "raw.githubusercontent.com" -> uiText(R.string.update_github)
        "api.gitcode.com" -> uiText(R.string.update_gitcode)
        else -> host
    }

    fun rows(activity: Activity, sheet: LunetSheet, config: UpdateConfig) {
        val prefs = UpdateSources.prefs(activity)
        val automatic = prefs.getBoolean("automatic", true)
        val mode = UpdateSources.mode(activity)
        val channel = UpdateSources.channel(activity, config)
        val urls = config.feeds.getValue(channel)
        val source = when (mode) {
            UpdateSources.CUSTOM -> uiText(R.string.update_custom)
            UpdateSources.FOLDER -> uiText(R.string.update_folder)
            else -> urls.getOrNull(mode.toIntOrNull() ?: -1)?.let(::sourceName) ?: uiText(R.string.update_auto)
        }
        sheet.action(uiText(R.string.update_automatic), description = when {
            mode == UpdateSources.FOLDER -> uiText(R.string.update_automatic_paused)
            automatic -> uiText(R.string.update_automatic_enabled)
            else -> uiText(R.string.update_automatic_disabled)
        }, enabled = mode != UpdateSources.FOLDER) {
            prefs.edit().putBoolean("automatic", !automatic).apply()
            LunetUpdates.show(activity)
        }
        if ("beta" in config.feeds) {
            val channelLabel = uiText(if (channel == "stable") R.string.update_stable else R.string.update_beta)
            sheet.action(uiText(R.string.update_channel), description = channelLabel) {
                val options = LunetSheet(activity, uiText(R.string.update_channel), compact = true)
                    .text(uiText(R.string.update_channel_notice))
                for ((key, name) in listOf("stable" to uiText(R.string.update_stable), "beta" to uiText(R.string.update_beta))) {
                    options.action(name, selected = key == channel) {
                        prefs.edit().putString("channel", key).remove("lastAttempt").apply()
                        LunetUpdates.show(activity)
                    }
                }
                options.show()
            }
        }
        sheet.action(uiText(R.string.update_sources), description = source) { choose(activity, mode, urls) }
    }

    @Suppress("DEPRECATION")
    private fun choose(activity: Activity, mode: String, urls: List<String>) {
        fun select(value: String) {
            UpdateSources.select(activity, value)
            LunetUpdates.show(activity)
        }
        val sheet = LunetSheet(activity, uiText(R.string.update_sources), compact = true)
            .action(uiText(R.string.update_auto), selected = mode == UpdateSources.AUTO, description = uiText(R.string.update_auto_desc)) {
                select(UpdateSources.AUTO)
            }
        urls.forEachIndexed { index, url ->
            sheet.action(sourceName(url), selected = mode == index.toString(), description = uiText(R.string.update_prefer)) {
                select(index.toString())
            }
        }
        sheet.action(uiText(R.string.update_custom), selected = mode == UpdateSources.CUSTOM) { custom(activity) }
            .action(uiText(R.string.update_folder), selected = mode == UpdateSources.FOLDER,
                description = uiText(R.string.update_folder_desc)) {
                val intent = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).addFlags(
                    Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION)
                try {
                    activity.startActivityForResult(intent, LunetUpdates.PICK_FOLDER)
                } catch (_: android.content.ActivityNotFoundException) {
                    LunetSheet(activity, uiText(R.string.update_folder_picker_error), compact = true).text(uiText(R.string.update_enable_picker)).show()
                }
            }.show()
    }

    private fun custom(activity: Activity) {
        val box = LunetStyle.input(activity, uiText(R.string.update_mirror_address)).apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            contentDescription = hint
            setText(UpdateSources.prefs(activity).getString(UpdateSources.CUSTOM, ""))
            setSelection(text.length)
        }
        val sheet = LunetSheet(activity, uiText(R.string.update_custom), compact = true)
            .text(uiText(R.string.update_mirror_desc))
            .view(box)
        sheet.action(uiText(R.string.action_save), dismissBeforeAction = false) {
            val url = runCatching { UpdateSources.mirror(box.text.toString()) }.getOrNull()
            if (url == null) {
                box.error = uiText(R.string.update_invalid_mirror)
            } else {
                UpdateSources.select(activity, UpdateSources.CUSTOM, url)
                sheet.dialog.dismiss()
                LunetUpdates.show(activity)
            }
        }.show()
    }
}
