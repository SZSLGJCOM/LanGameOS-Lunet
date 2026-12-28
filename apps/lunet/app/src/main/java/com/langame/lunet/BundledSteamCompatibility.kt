package com.langame.lunet

import android.content.Context
import android.os.Build
import java.io.File
import java.util.Locale

/**
 * Observations documented in docs/lunet-pc-runtime.md. The launch table, Steam's own
 * selection and the player's controller profile remain authoritative. Never import observations
 * as player-confirmed settings or use them to enable a tool.
 */
internal object BundledSteamCompatibility {
    const val ASSET = "compatibility/steam-v1.json"
    @Volatile private var records: Map<String, Record>? = null

    data class Review(val summary: String, val details: String)

    enum class Stage(val id: String, private val summaryRes: Int, private val scopeRes: Int) {
        Menu("menu-input", R.string.steam_coverage_menu, R.string.steam_scope_menu),
        Tutorial("tutorial-combat-reload", R.string.steam_coverage_tutorial, R.string.steam_scope_tutorial);

        val summary: String get() = uiText(summaryRes)
        val scope: String get() = uiText(scopeRes)
    }

    data class Record(
        val buildId: Long,
        val testedOn: String,
        val device: String,
        val modelId: String,
        val soc: String,
        val android: String,
        val gpu: String,
        val driver: String,
        val proton: String,
        val stage: Stage,
        val controls: String,
        private val controlsEn: String? = null,
    ) {
        fun controlsFor(locale: Locale): String =
            if (locale.language == Locale.ENGLISH.language) controlsEn ?: controls else controls

        fun review(installed: Long?, chip: String?, system: String, model: String): Review {
            val difference = when {
                installed == null -> uiText(R.string.steam_build_unknown)
                installed != buildId -> uiText(R.string.steam_build_different, installed)
                !soc.equals(chip, ignoreCase = true) -> uiText(R.string.steam_soc_different)
                system != android -> uiText(R.string.steam_android_different)
                !modelId.equals(model, ignoreCase = true) && !device.equals(model, ignoreCase = true) ->
                    uiText(R.string.steam_model_different)
                else -> null
            }
            val scope = difference?.let { uiText(R.string.steam_unverified, it) }
                ?: uiText(R.string.steam_hardware_match)
            return Review(
                if (difference == null) uiText(R.string.steam_tested, stage.summary) else uiText(R.string.steam_reference_only, difference),
                uiText(R.string.steam_test_details, scope, testedOn, buildId, device, soc, android) +
                    "$gpu · $driver · Proton $proton\n" +
                    "${controlsFor(uiLocale)}\n" +
                    uiText(R.string.steam_test_limits, stage.scope),
            )
        }
    }

    fun parse(text: String): Map<String, Record> {
        val root = MiniJson.parse(text, strict = true) as? Map<*, *>
        require(root != null && root.keys == setOf("schema", "games") && root["schema"] == 1L)
        val games = root["games"] as? Map<*, *>
        require(!games.isNullOrEmpty())
        return games.entries.associate { (id, row) ->
            require(id is String && SteamClientAction.validAppId(id))
            require(row is Map<*, *>)
            val required = setOf("buildId", "testedOn", "device", "model", "soc",
                "android", "gpu", "driver", "proton", "level", "controls")
            require(row.keys == required || row.keys == required + "controlsEn")
            val build = row["buildId"]
            require(build is Long && build > 0)
            val stage = requireNotNull(Stage.entries.singleOrNull { it.id == row["level"] })
            fun label(key: String): String {
                val value = row[key]
                require(value is String && value.isNotBlank() && value.length <= 160 && value.none(Char::isISOControl))
                return value
            }
            id to Record(build, label("testedOn"), label("device"), label("model"), label("soc"), label("android"),
                label("gpu"), label("driver"), label("proton"), stage, label("controls"),
                if ("controlsEn" in row) label("controlsEn") else null)
        }
    }

    /** Called on the settings worker. Only inspect the selected game's installed manifest. */
    fun read(context: Context, appId: String, steamDir: String?): Review? {
        val table = records ?: try {
            context.assets.open(ASSET).use { parse(CommunityLibrary.read(it)) }.also { records = it }
        } catch (failure: Exception) {
            android.util.Log.w("SteamCompatibility", "Cannot load $ASSET", failure)
            return Review(uiText(R.string.steam_records_unavailable), uiText(R.string.steam_records_failed))
        }
        val record = table[appId] ?: return null
        val dir = steamDir?.let(::File) ?: GuestRuntimeFiles.defaultSteamDir(context)
        val build = dir?.let { ComponentManager.steamBuild(context, it, appId) }
        val chip = if (Build.VERSION.SDK_INT >= 31) Build.SOC_MODEL else null
        return record.review(build, chip, Build.VERSION.RELEASE, Build.MODEL)
    }
}
