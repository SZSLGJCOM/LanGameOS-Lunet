package com.langame.lunet

import java.util.Base64

/** A settings reset must leave game data and the user's ability to access it intact. */
internal enum class SettingsFate { Reset, Keep }

internal data class SettingsSource(
    /** SharedPreferences file name, or a descriptive id for [SettingsRegistry.OTHER]. */
    val name: String,
    private val labelId: Int,
    val fate: SettingsFate,
    /** Why it is kept, for [SettingsFate.Keep]. */
    private val reasonId: Int? = null,
) {
    val label: String get() = uiText(labelId)
    val reason: String get() = reasonId?.let { uiText(it) }.orEmpty()
}

internal object SettingsRegistry {
    val PREFS: List<SettingsSource> = listOf(
        SettingsSource("lunet.updates", R.string.storage_settings_updates, SettingsFate.Keep, R.string.storage_settings_updates_reason),
        SettingsSource(HandheldPowerSheet.PREFS, R.string.storage_settings_power, SettingsFate.Keep, R.string.storage_settings_power_reason),
        SettingsSource(SteamProton.PREFS, R.string.storage_settings_steam, SettingsFate.Keep, R.string.storage_settings_steam_reason),
        SettingsSource("game-profiles-v1", R.string.storage_settings_profiles, SettingsFate.Keep, R.string.storage_settings_profiles_reason),
        SettingsSource("save-sync-v1", R.string.storage_settings_sync, SettingsFate.Keep, R.string.storage_settings_sync_reason),
        SettingsSource(PcGameLan.PREFS, R.string.storage_settings_lan, SettingsFate.Reset),
        SettingsSource("playback", R.string.storage_settings_playback, SettingsFate.Reset),
        SettingsSource("controller", R.string.storage_settings_controller, SettingsFate.Reset),
        SettingsSource("arcade-pad", R.string.storage_settings_arcade, SettingsFate.Reset),
        SettingsSource("display", R.string.storage_settings_display, SettingsFate.Reset),
        SettingsSource("lunet_session_hud", R.string.storage_settings_hud, SettingsFate.Reset),
        SettingsSource("lunet_screen_pad", R.string.storage_settings_pad, SettingsFate.Reset),
        SettingsSource("lunet_action_chord", R.string.storage_settings_chords, SettingsFate.Reset),
        SettingsSource(StorageLocationStore.PREFS, R.string.storage_settings_location, SettingsFate.Reset),
        SettingsSource(StorageLocationStore.ENABLED_PREFS, R.string.storage_settings_sd, SettingsFate.Reset),
        SettingsSource(GameShortcuts.PREFS, R.string.storage_settings_shortcuts, SettingsFate.Reset),
        SettingsSource(EnhancedDiagnostics.PREFS, R.string.storage_settings_enhanced, SettingsFate.Reset),
        SettingsSource(GuestLanguage.PREFS, R.string.storage_settings_language, SettingsFate.Reset),
        SettingsSource(DiagnosticKeep.PREFS, R.string.storage_settings_retention, SettingsFate.Keep, R.string.storage_settings_retention_reason),
        SettingsSource("home_preview_intents", R.string.storage_settings_preview, SettingsFate.Reset),
        SettingsSource("home_local_games", R.string.storage_settings_folders, SettingsFate.Keep, R.string.storage_settings_library_reason),
        SettingsSource(TitleEditStore.PREFS, R.string.storage_settings_covers, SettingsFate.Keep, R.string.storage_settings_library_reason),
        SettingsSource("lunet-library", R.string.storage_settings_favorites, SettingsFate.Keep, R.string.storage_settings_favorites_reason),
        SettingsSource("epic-library", R.string.storage_settings_epic, SettingsFate.Keep, R.string.storage_settings_epic_reason),
        SettingsSource("lunet-library-view", R.string.storage_settings_sort, SettingsFate.Reset),
        SettingsSource("lunet_title_recent", R.string.storage_settings_recent, SettingsFate.Keep, R.string.storage_settings_recent_reason),
        SettingsSource("decoder-experience", R.string.storage_settings_decoder, SettingsFate.Keep, R.string.storage_settings_decoder_reason),
        SettingsSource("permissions", R.string.storage_settings_permissions, SettingsFate.Keep, R.string.storage_settings_permissions_reason),
        SettingsSource(SessionKinds.PREFS, R.string.storage_settings_session, SettingsFate.Keep, R.string.storage_settings_session_reason),
    )

    /** Not SharedPreferences; named in the confirmation. Store settings need Rust `resetSettings`. */
    val OTHER: List<SettingsSource> = listOf(
        SettingsSource("ui-language", R.string.language_preference, SettingsFate.Keep),
        SettingsSource("store:games", R.string.storage_settings_per_game, SettingsFate.Reset),
        SettingsSource("store:input", R.string.storage_settings_input, SettingsFate.Reset),
        SettingsSource("store:selection", R.string.storage_settings_versions, SettingsFate.Keep, R.string.storage_settings_versions_reason),
        SettingsSource("games", R.string.storage_games, SettingsFate.Keep),
        SettingsSource("prefixes", R.string.storage_prefixes, SettingsFate.Keep),
        SettingsSource("steam", R.string.storage_settings_steam_data, SettingsFate.Keep),
        SettingsSource("paired-host", R.string.storage_settings_paired, SettingsFate.Keep),
        SettingsSource("components", R.string.storage_settings_components, SettingsFate.Keep),
        SettingsSource("diagnostics", R.string.storage_settings_diagnostics, SettingsFate.Keep),
    )

    val resetPrefs: List<String> get() = PREFS.filter { it.fate == SettingsFate.Reset }.map { it.name }

    fun effect(): ActionEffect = ActionEffect(
        removes = (PREFS + OTHER).filter { it.fate == SettingsFate.Reset }.joinToString("\n") { it.label },
        keeps = (OTHER + PREFS).filter { it.fate == SettingsFate.Keep }.joinToString("\n") {
            val reason = it.reason
            if (reason.isEmpty()) it.label else uiText(R.string.storage_with_reason, it.label, reason)
        },
        recoverable = uiText(R.string.storage_settings_undo),
    )
}

/**
 * Backup of the reset SharedPreferences for the undo. One line per value,
 * `store \t key \t type \t base64(value)`; string sets join base64 members with `,`. Pure.
 */
internal object SettingsBackupCodec {
    private val b64 = Base64.getEncoder()
    private val unb64 = Base64.getDecoder()

    fun encode(stores: Map<String, Map<String, Any?>>): String = buildString {
        for ((store, values) in stores.toSortedMap()) {
            for ((key, value) in values.toSortedMap()) {
                val (type, text) = when (value) {
                    is Boolean -> "b" to value.toString()
                    is Int -> "i" to value.toString()
                    is Long -> "l" to value.toString()
                    is Float -> "f" to value.toString()
                    is String -> "s" to enc(value)
                    is Set<*> -> "S" to value.filterIsInstance<String>().sorted().joinToString(",") { enc(it) }
                    else -> continue
                }
                append(enc(store)).append('\t').append(enc(key)).append('\t').append(type).append('\t').append(text).append('\n')
            }
        }
    }

    /** Restore replaces whole preferences files, so a skipped line would silently erase a setting. */
    fun decode(text: String): Map<String, Map<String, Any>> = try {
        val out = linkedMapOf<String, LinkedHashMap<String, Any>>()
        for (line in text.lineSequence()) {
            if (line.isEmpty()) continue
            val parts = line.split('\t')
            require(parts.size == 4)
            val store = dec(parts[0])
            val key = dec(parts[1])
            val value: Any = when (parts[2]) {
                "b" -> parts[3].toBooleanStrict()
                "i" -> parts[3].toInt()
                "l" -> parts[3].toLong()
                "f" -> parts[3].toFloat()
                "s" -> dec(parts[3])
                "S" -> if (parts[3].isEmpty()) emptySet<String>() else parts[3].split(',').map(::dec).toSet()
                else -> throw IllegalArgumentException("Unknown preference type")
            }
            require(out.getOrPut(store) { linkedMapOf() }.put(key, value) == null)
        }
        out
    } catch (e: IllegalArgumentException) {
        throw IllegalArgumentException(uiText(R.string.storage_settings_damaged), e)
    }

    private fun enc(value: String) = b64.encodeToString(value.toByteArray(Charsets.UTF_8))
    private fun dec(value: String) = String(unb64.decode(value), Charsets.UTF_8)
}
