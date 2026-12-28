package com.langame.lunet

import android.app.Activity
import android.os.Handler
import android.os.Looper
import android.text.InputType
import org.json.JSONObject

/** One opening owns its launch target, including the selected Steam library. */
internal class GameSettingsSheet(
    private val activity: Activity,
    private val profile: String,
    private val game: String,
    private val name: String = uiText(R.string.games_game_id, game),
    private val installDir: String? = null,
    private val steamDir: String? = null,
    private val direct: DirectTitle? = null,
    private val machine: String? = null,
    private val launch: () -> Unit,
) {
    companion object {
        private val main = Handler(Looper.getMainLooper())

        private val renderScales get() = listOf(
            null to uiText(R.string.games_native_scale), 85 to "85%", 75 to "75%", 67 to "67%", 50 to "50%",
        )

        fun ask(activity: Activity, done: (String) -> Unit) {
            val input = LunetStyle.input(activity, uiText(R.string.games_app_id_example)).apply {
                inputType = InputType.TYPE_CLASS_NUMBER
            }
            showLunetEditor(activity, uiText(R.string.games_per_game_settings), input, confirm = uiText(R.string.games_next)) {
                val game = input.text.toString().trim()
                if (!SteamClientAction.validAppId(game)) {
                    input.error = uiText(R.string.games_invalid_app_id)
                    return@showLunetEditor false
                }
                done(game)
                true
            }
        }

        /** Resolve the same prefix and transfer identity as the settings sheet, without loading unrelated settings. */
        fun showSaves(activity: MainActivity, profile: String, card: WallCard) {
            val direct = card.row?.directTitle()
            val game = card.steam?.appId ?: direct?.settingsKey() ?: return
            val transfer = TransferTitle.of(game, direct) ?: return
            ComponentManager.submit({
                ComponentManager.gameConfig(activity, profile, game, windowsLaunch = true,
                    installDir = card.row?.installDir, steamDir = card.steam?.steamDir)
            }) { result ->
                main.post {
                    if (activity.isFinishing || activity.isDestroyed) return@post
                    result.fold(
                        onSuccess = { stored ->
                            GameProfiles(activity, profile, game, card.title, transfer, stored) {
                                showSaves(activity, profile, card)
                            }.openSaves()
                        },
                        onFailure = { LunetSheet(activity, card.title)
                            .failure(uiText(R.string.games_save_settings_unavailable), it).show() },
                    )
                }
            }
        }
    }

    private val steamGame = profile == "steam" && SteamClientAction.validAppId(game)

    private fun config() = ComponentManager.gameConfig(activity, profile, game, windowsLaunch = true,
        installDir = installDir, steamDir = steamDir)

    private fun <T> work(failureTitle: String, block: () -> T, success: (T) -> Unit) {
        ComponentManager.submit(block) { result ->
            main.post {
                if (activity.isFinishing || activity.isDestroyed) return@post
                result.fold(success) { error ->
                    val message = error.message
                    val guidance = when {
                        error is SessionActiveException -> HomeUiText.opSessionActiveBody
                        message != null && "未能完成前缀重置" in message ->
                            uiText(R.string.games_prefix_partial_failure)
                        else -> playerMessage(message) ?: uiText(R.string.games_check_runtime)
                    }
                    LunetSheet(activity, failureTitle).failure(guidance, error).show()
                }
            }
        }
    }

    private data class SettingsData(
        val stored: JSONObject,
        val status: JSONObject,
        val review: Result<LocalPlayReview?>,
        val compatibility: BundledSteamCompatibility.Review?,
    )

    fun show() {
        work(uiText(R.string.games_settings_unavailable), {
            SettingsData(
                config(), ComponentManager.status(activity),
                runCatching { LocalPlayReview.read(activity.noBackupFilesDir, game) },
                if (steamGame) BundledSteamCompatibility.read(activity, game, steamDir) else null,
            )
        }, ::render)
    }

    private fun render(data: SettingsData) {
        val (stored, status, review, compatibility) = data
        val config = stored.getJSONObject("config")
        val custom = stored.getBoolean("custom")
        val sheet = LunetSheet(activity, name, compact = true)
        sheet.action(uiText(R.string.games_launch), icon = R.drawable.ic_play, action = launch)
        if (steamGame) {
            SteamProton.settings(activity, sheet, game, steamDir, compatibility, ::show)
            sheet.action(uiText(R.string.games_control_layout), icon = R.drawable.ic_input_pad, description = uiText(R.string.games_this_game)) {
                InputProfileSheet.show(activity, game)
            }
        }
        sheet.action(uiText(R.string.games_show_recommendations), icon = R.drawable.ic_settings, description = when {
            custom -> uiText(R.string.games_recommendations_custom)
            stored.optBoolean("automatic") -> uiText(R.string.games_recommendations_auto)
            else -> uiText(R.string.games_recommendations_preview)
        }) { previewSuggestion(custom && (config.has("displayMode") || config.has("resolution"))) }

        fun update(change: (JSONObject) -> Unit) = save(::show, change)
        sheet.section(uiText(R.string.games_graphics_performance))
        sheet.choice(GameSettingsText.label("perfProfile"), config.optString("perfProfile", "balanced"),
            GameSettingsText.options("perfProfile")) { mode ->
            update { if (mode == "balanced") it.remove("perfProfile") else it.put("perfProfile", mode) }
        }
        val scale = if (config.isNull("renderScale")) null else config.optInt("renderScale")
        sheet.choice(uiText(R.string.games_render_scale), scale, renderScales, "$scale%") { value ->
            update { if (value == null) it.remove("renderScale") else it.put("renderScale", value) }
        }
        sheet.gameEffects(config, save = ::update)
        sheet.gameDisplaySettings(config, ::update)
        sheet.componentChoice(uiText(R.string.games_vulkan_driver), "vulkanDriver", status, config, ::update)
        sheet.section(uiText(R.string.games_manage))
        GameSettingsScope.note(profile, game)?.let(sheet::text)
        if (activity is MainActivity) {
            val portable = TransferTitle.of(game, direct)
            GameProfiles(activity, profile, game, name, portable, stored, review, ::show).addActions(sheet)
        }
        if (stored.optBoolean("directHistory")) {
            sheet.action(uiText(R.string.games_clear_failures), description = uiText(R.string.games_clear_failures_hint)) {
                work(uiText(R.string.games_clear_failures_failed), { ComponentManager.forgetDirectHistory(activity, profile, game) }) { show() }
            }
        }
        sheet.action(uiText(R.string.games_advanced), icon = R.drawable.ic_settings,
            description = uiText(R.string.games_advanced_hint), action = ::showAdvanced)
        if (custom && (config.length() > 1 || !config.optBoolean("separatePrefix"))) {
            sheet.action(uiText(R.string.action_reset), destructive = true, description = uiText(R.string.games_reset_hint)) {
                LunetSheet(activity, uiText(R.string.games_reset_prompt, name), compact = true)
                    .text(uiText(R.string.games_reset_scope))
                    .action(uiText(R.string.action_cancel), action = ::show)
                    .action(uiText(R.string.games_reset_defaults), destructive = true) {
                        work(uiText(R.string.games_reset_failed), { ComponentManager.resetGameConfig(activity, profile, game) }) { show() }
                    }.show()
            }
        }
        sheet.show()
    }

    private fun programInfo(): String? {
        val steam = steamDir?.let { dir ->
            // An uninstalled game can still have settings and saves.
            runCatching { ComponentManager.steamDirectInfo(activity, dir, game) }
                .getOrElse { return uiText(R.string.games_program_unavailable) }
        }
        val system = when (steam?.optString("machine") ?: machine) {
            "arm64" -> "Windows ARM64"
            "x86_64" -> "Windows x64"
            "i386" -> "Windows x86"
            else -> null
        }
        val sdk = "Steamworks".takeIf { steam?.optBoolean("steamApi") == true }
        return listOfNotNull(system, sdk).joinToString(" · ").ifEmpty { null }
    }

    private fun showAdvanced() {
        work(uiText(R.string.games_compatibility_unavailable), {
            Triple(config().getJSONObject("config"), ComponentManager.status(activity), programInfo())
        }) { (config, status, program) -> renderAdvanced(config, status, program) }
    }

    private fun renderAdvanced(config: JSONObject, status: JSONObject, program: String?) {
        val sheet = LunetSheet(activity, name, compact = true)
            .action(uiText(R.string.games_back_to_settings), icon = R.drawable.ic_back, action = ::show)
        fun update(change: (JSONObject) -> Unit) = save(::showAdvanced, change)
        fun select(key: String, default: String) {
            val current = config.optString(key, default)
            sheet.choice(GameSettingsText.label(key), current, GameSettingsText.options(key), current) { value ->
                update { if (value == default) it.remove(key) else it.put(key, value) }
            }
        }
        sheet.section(uiText(R.string.games_advanced))
        val appId = "Steam App ID $game".takeIf { steamGame }
        val info = listOfNotNull(appId, program).joinToString(" · ")
        if (info.isNotEmpty()) sheet.text(info)
        sheet.choice(GameSettingsText.label("translator"), config.optString("translator", "auto"),
            GameSettingsText.options("translator")) { value ->
            update { c ->
                c.put("translator", value)
                if (value == "box64") c.optJSONObject("components")?.apply {
                    remove("x86Emulator")
                    remove("fexRootfs")
                    remove("fexRootfsDir")
                }
            }
        }
        sheet.choice(GameSettingsText.label("preset"), config.optString("preset", "default"),
            GameSettingsText.options("preset")) { value ->
            update { it.put("preset", value) }
        }
        sheet.componentChoice("Wine / Proton", "wine", status, config, ::update)
        select("syncMode", "auto")
        select("cpuAffinity", "auto")

        val tier = status.optString("tier", "")
        if (tier.startsWith("adreno") || tier.isEmpty()) {
            val sysmem = if (config.isNull("turnipSysmem")) null else config.optBoolean("turnipSysmem")
            val modes = listOf(null to uiText(R.string.games_auto), false to "GMEM", true to uiText(R.string.games_sysmem))
            sheet.choice(uiText(R.string.games_turnip_mode), sysmem, modes) { value ->
                update { if (value == null) it.remove("turnipSysmem") else it.put("turnipSysmem", value) }
            }
        }
        if (tier == "mali" || tier.isEmpty()) {
            val disabled = config.optBoolean("panvkNoafbc")
            sheet.action(uiText(R.string.games_disable_afbc), selected = disabled,
                description = if (disabled) uiText(R.string.games_afbc_disabled) else uiText(R.string.games_afbc_hint),
            ) {
                update { if (disabled) it.remove("panvkNoafbc") else it.put("panvkNoafbc", true) }
            }
        }

        val dxvk = config.optBoolean("dxvk", true)
        val vkd3d = config.optBoolean("vkd3d", true)
        val eacOffline = config.optBoolean("eacOffline", true)
        val dxvkAsync = if (config.isNull("dxvkAsync")) null else config.optBoolean("dxvkAsync")
        val separate = config.optBoolean("separatePrefix", false)
        sheet.section(uiText(R.string.games_windows_graphics))
        sheet.action(GameSettingsText.label("dxvk"), selected = dxvk, description = if (dxvk) uiText(R.string.games_tap_disable) else uiText(R.string.games_tap_enable)) {
            update { c ->
                c.put("dxvk", !dxvk)
                if (dxvk) c.optJSONObject("components")?.remove("dxvk")
            }
        }
        val compilation = listOf(
            null to uiText(R.string.games_default), true to uiText(R.string.games_enabled), false to uiText(R.string.games_disabled),
        )
        sheet.choice(uiText(R.string.games_dxvk_async), dxvkAsync, compilation) { value ->
            update { if (value == null) it.remove("dxvkAsync") else it.put("dxvkAsync", value) }
        }
        select("dxvkHud", "auto")
        select("gpuSpoof", "native")
        select("windowsVersion", "auto")
        sheet.action(GameSettingsText.label("vkd3d"), selected = vkd3d, description = if (vkd3d) uiText(R.string.games_tap_disable) else uiText(R.string.games_tap_enable)) {
            update { c ->
                c.put("vkd3d", !vkd3d)
                if (vkd3d) c.optJSONObject("components")?.remove("vkd3d")
            }
        }
        sheet.action(
            uiText(R.string.games_offline_single_player),
            selected = eacOffline,
            description = if (eacOffline) {
                uiText(R.string.games_offline_enabled)
            } else {
                uiText(R.string.games_offline_disabled)
            },
        ) {
            update { c ->
                if (eacOffline) c.put("eacOffline", false) else c.remove("eacOffline")
            }
        }

        sheet.section(uiText(R.string.games_environment_variables))
        sheet.text(uiText(R.string.games_env_hint))
        val envObj = config.optJSONObject("env")
        val envKeys = envObj?.keys()?.asSequence()?.toList()?.sorted().orEmpty()
        for (k in envKeys) {
            val v = envObj?.optString(k, "") ?: ""
            sheet.action(k, description = uiText(R.string.games_edit_delete)) {
                showEnvEditor(k, v)
            }
        }
        sheet.action(uiText(R.string.games_add_variable), icon = R.drawable.ic_settings) {
            showEnvEditor()
        }

        sheet.section(uiText(R.string.games_cache_saves))
        if (GameSettingsScope.isSteamAppId(game)) {
            val warm = config.optBoolean("shaderWarmup")
            sheet.action(uiText(R.string.games_warm_shaders), selected = warm,
                description = uiText(R.string.games_warm_shaders_hint)) {
                update { it.put("shaderWarmup", !warm) }
            }
        }
        sheet.action(uiText(R.string.games_clear_cache), description = uiText(R.string.games_cache_usage), action = ::showCache)
        sheet.action(uiText(R.string.games_wine_prefix), selected = separate,
            description = if (separate) uiText(R.string.games_separate_prefix_hint) else uiText(R.string.games_shared_prefix_hint)) {
            val target = if (separate) uiText(R.string.games_shared) else uiText(R.string.games_separate)
            LunetSheet(activity, uiText(R.string.games_change_prefix_prompt, target), compact = true)
                .text(uiText(R.string.games_change_prefix_hint))
                .action(uiText(R.string.action_cancel), action = ::showAdvanced)
                .action(uiText(R.string.games_change_prefix, target)) { update { it.put("separatePrefix", !separate) } }
                .show()
        }
        if (separate) {
            sheet.action(uiText(R.string.games_reset_prefix), destructive = true, description = uiText(R.string.games_reset_prefix_hint)) {
                val confirm = LunetSheet(activity, uiText(R.string.games_reset_prefix_prompt, name), compact = true)
                    .text(uiText(R.string.games_reset_prefix_warning))
                if (GameSettingsScope.sharesSteamApp(profile, game)) {
                    confirm.text(uiText(R.string.games_reset_both_prefixes))
                }
                confirm.action(uiText(R.string.action_cancel), action = ::showAdvanced)
                    .action(uiText(R.string.games_reset_remove_saves), destructive = true) {
                        work(uiText(R.string.games_reset_prefix_failed), { ComponentManager.resetPrefix(activity, profile, game) }) { showAdvanced() }
                    }.show()
            }
        }
        sheet.show()
    }

    private fun showCache() {
        work(uiText(R.string.games_cache_size_failed), { ComponentManager.gameCacheStats(activity, game) }) { stats ->
            val bytes = stats.getLong("gameBytes")
            val sheet = LunetSheet(activity, uiText(R.string.games_clear_cache_prompt), compact = true)
                .text(uiText(R.string.games_clear_cache_hint, ComponentSetupText.size(bytes)))
                .action(uiText(R.string.action_cancel), action = ::showAdvanced)
            if (bytes > 0) sheet.action(uiText(R.string.games_clear_cache_confirm), destructive = true) {
                work(uiText(R.string.games_clear_cache_failed), { ComponentManager.clearGameCache(activity, game) }) { showAdvanced() }
            }
            sheet.show()
        }
    }

    private fun save(refresh: () -> Unit, change: (JSONObject) -> Unit) {
        work(uiText(R.string.games_settings_save_failed), {
            val latest = config().getJSONObject("config")
            change(latest)
            ComponentManager.setGameConfig(activity, profile, game, latest)
        }) { refresh() }
    }

    private fun showEnvEditor(initialKey: String = "", initialValue: String = "") {
        val existing = initialKey.isNotEmpty()
        val keyInput = LunetStyle.input(activity, uiText(R.string.games_env_key)).apply {
            setText(initialKey)
            isEnabled = !existing
            if (existing) setTextColor(LunetStyle.secondary)
        }
        val valueInput = LunetStyle.input(activity, uiText(R.string.games_env_value)).apply { setText(initialValue) }
        fun delete() = save(::showAdvanced) { config ->
            val env = config.optJSONObject("env") ?: return@save
            env.remove(initialKey)
            if (env.length() == 0) config.remove("env")
        }
        val title = if (existing) uiText(R.string.games_edit_variable) else uiText(R.string.games_new_variable)
        showLunetEditor(activity, title, keyInput, valueInput, delete = if (existing) ::delete else null) {
            val key = keyInput.text.toString().trim()
            if (key.isEmpty()) {
                keyInput.requestFocus()
                keyInput.error = uiText(R.string.games_env_key_required)
                return@showLunetEditor false
            }
            val value = valueInput.text.toString()
            save(::showAdvanced) { config ->
                val env = config.optJSONObject("env") ?: JSONObject().also { config.put("env", it) }
                env.put(key, value)
            }
            true
        }
    }

    private fun previewSuggestion(keepDisplay: Boolean) {
        work(uiText(R.string.games_recommendations_failed), {
            ComponentManager.suggestGameConfig(activity, game, installDir, steamDir)
        }) { reply ->
            val reasons = reply.optJSONArray("reasons")
            val original = buildString {
                append(reply.optString("summary", uiText(R.string.games_recommendations)))
                if (reasons != null) for (i in 0 until reasons.length()) {
                    append("\n• ").append(reasons.optString(i))
                }
            }
            val localized = uiLocale.language == "en" && original.any { it in '\u4e00'..'\u9fff' }
            val summary = if (localized) GameSettingsText.recommendation(reply, keepDisplay) else original
            val sheet = LunetSheet(activity, uiText(R.string.games_recommendations))
                .text(if (keepDisplay) summary + uiText(R.string.games_keep_display) else summary)
                .text(uiText(R.string.games_recommendations_scope))
                .action(uiText(R.string.games_apply_recommendations), icon = R.drawable.ic_settings) {
                    work(uiText(R.string.games_apply_recommendations_failed), {
                        val suggested = reply.getJSONObject("config")
                        val latest = config()
                        if (latest.getBoolean("custom")) keepGameOverrides(suggested, latest.getJSONObject("config"))
                        ComponentManager.setGameConfig(activity, profile, game, suggested)
                    }) { show() }
                }
            if (localized) {
                val title = uiText(R.string.games_original_recommendation)
                sheet.action(title, dismissBeforeAction = false) {
                    sheet.showChild(LunetSheet(activity, title).text(original))
                }
            }
            sheet.action(uiText(R.string.action_back), action = ::show).show()
        }
    }
}

/** The preset describes performance and compatibility, not which installation owns this game's data. */
internal fun keepGameOverrides(suggested: JSONObject, current: JSONObject) {
    if (current.has("displayMode") || current.has("resolution")) GameDisplay.read(current).writeTo(suggested)
    for (key in listOf("separatePrefix", "eacOffline", "components")) {
        if (current.has(key)) suggested.put(key, current.get(key))
    }
    // A pinned DLL must stay enabled. Both layers default to enabled in GameConfig.
    val pins = current.optJSONObject("components")
    for (layer in listOf("dxvk", "vkd3d")) {
        if (pins?.has(layer) == true) suggested.remove(layer)
    }
    current.optJSONObject("env")?.let { existing ->
        val env = suggested.optJSONObject("env") ?: JSONObject().also { suggested.put("env", it) }
        for (key in existing.keys()) env.put(key, existing.get(key))
    }
}

/**
 * Which launches a per-game record applies to. Mirrors Rust `game_config::shares_steam_app`: a Steam
 * AppID has one record (`games/steam/<appid>.json`) for the Steam client and the direct launch.
 */
internal object GameSettingsScope {
    val SHARED_NOTE: String get() = uiText(R.string.games_shared_settings)

    /** Steam AppID shape: a positive integer without sign or leading zero. */
    fun isSteamAppId(game: String): Boolean =
        game.firstOrNull() in '1'..'9' && game.all { it in '0'..'9' } && game.toULongOrNull() != null

    fun sharesSteamApp(profile: String, game: String): Boolean = (profile == "steam" || profile == "vkcube") && isSteamAppId(game)

    fun note(profile: String, game: String): String? = SHARED_NOTE.takeIf { sharesSteamApp(profile, game) }
}
