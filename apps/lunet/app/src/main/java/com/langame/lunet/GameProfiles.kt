package com.langame.lunet

import android.content.Context
import android.net.Uri
import android.os.Build
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.UUID

/** User-confirmed snapshots and a local compatibility library with opt-in online lookups. */
internal class GameProfiles(
    private val activity: MainActivity,
    private val profile: String,
    private val game: String,
    private val name: String,
    private val transfer: TransferTitle?,
    private val stored: JSONObject,
    private val review: Result<LocalPlayReview?> = Result.success(null),
    private val refresh: () -> Unit,
) {
    private val prefs = activity.getSharedPreferences("game-profiles-v1", Context.MODE_PRIVATE)
    private val key = if (GameSettingsScope.isSteamAppId(game)) "steam-$game" else "$profile-$game"
    private val points = GameRecoveryPoints(prefs, key)
    private val config = stored.getJSONObject("config")
    private val device = (if (Build.VERSION.SDK_INT >= 31) Build.SOC_MODEL else Build.HARDWARE)
        .take(72).filter { it.code >= 32 }.ifBlank { "unknown" }

    private fun <T> work(block: () -> T, done: (T) -> Unit) {
        ComponentManager.submit(block) { result ->
            activity.runOnUiThread {
                if (activity.isFinishing || activity.isDestroyed) return@runOnUiThread
                result.fold(done) { notice(it.message ?: uiText(R.string.games_operation_failed)) }
            }
        }
    }

    private fun notice(message: String) {
        LunetSheet(activity, name).text(message).action(uiText(R.string.games_back_to_settings)) { refresh() }.show()
    }

    fun addActions(sheet: LunetSheet) {
        val detail = review.fold(
            onSuccess = { sample -> sample?.let { uiText(R.string.games_performance_result, it.label, it.summary) }
                ?: uiText(R.string.games_performance_actions) },
            onFailure = { uiText(R.string.games_performance_read_failed) },
        )
        sheet.action(uiText(R.string.games_profiles), description = detail) { profiles() }
        if (stored.optBoolean("directHistory")) {
            points.confirmed()?.let { point ->
                sheet.action(uiText(R.string.games_restore_last)) { restore(point) }
            }
        }
        if (transfer != null) sheet.action(uiText(R.string.games_save_transfer_points), description = uiText(R.string.games_save_transfer_hint)) { saves(transfer) }
    }

    private fun trialDescription(trial: JSONObject, includeTime: Boolean = true): String {
        val versions = trial.getJSONObject("versions")
        val driver = trial.getString("driver")
        val parts = driver.split('|').map { it.trim() }
        val route = when (parts.getOrNull(1)) {
            "panvk" -> "Mali · PanVK"
            "panvk_d3d12_limited" -> uiText(R.string.games_panvk_limited)
            "turnip_a6xx" -> "Adreno 6xx · Turnip"
            "turnip_a7xx" -> "Adreno 7xx · Turnip"
            "turnip_a8xx" -> "Adreno 8xx · Turnip"
            "vendor_bridge" -> uiText(R.string.games_vulkan_bridge)
            else -> null
        }
        val components = buildList {
            if (route == null) add(driver) else {
                val version = versions.optString("vulkanDriver")
                add(if (version.isBlank()) route else "$route $version")
                addAll(parts.drop(3))
            }
            for (slot in versions.keys()) {
                if (slot == "vulkanDriver" && route != null) continue
                val label = when (slot) {
                    "dxvk" -> "DXVK"
                    "vkd3d" -> "VKD3D-Proton"
                    "wine" -> "Wine"
                    else -> ComponentSetupText.slotLabel(slot)
                }
                add("$label ${versions.getString(slot)}")
            }
        }.joinToString(" · ")
        val start = trial.optLong("startedAtMs").takeIf { includeTime && it > 0L }
        return if (start == null) components else uiText(R.string.games_started_at, LocalPlayReview.date(start), components)
    }

    private fun profiles() {
        val sheet = LunetSheet(activity, name).section(uiText(R.string.games_local_performance))
        val sample = review.getOrNull()
        if (sample != null) {
            sheet.text("${sample.label}\n${sample.summary}\n${trialDescription(sample.trial, includeTime = false)}")
                .text(uiText(R.string.games_performance_scope))
            if (sample.outcome == PlayOutcome.Playable) {
                sheet.action(uiText(R.string.games_save_working), description = uiText(R.string.games_save_working_hint)) {
                    confirmTrial(sample.trial)
                }
            }
        } else if (review.isFailure) {
            sheet.text(uiText(R.string.games_last_review_failed))
        } else {
            sheet.text(uiText(R.string.games_review_instructions, SessionMenuText.review))
        }
        val trial = stored.optJSONObject("trial")
        // An explicit negative observation must not be presented again as a playable candidate.
        if (trial != null && (sample == null || sample.trial.optLong("startedAtMs") != trial.optLong("startedAtMs"))) {
            sheet.action(uiText(R.string.games_confirm_working), description = trialDescription(trial)) {
                confirmTrial(trial)
            }
        }
        sheet.section(uiText(R.string.games_local_points))
        points.confirmed()?.let { point ->
            sheet.action(uiText(R.string.games_restore_working), description = trialDescription(point.getJSONObject("trial"))) { restore(point) }
        }
        sheet.action(uiText(R.string.games_snapshot), description = uiText(R.string.games_snapshot_hint)) {
            work({ points.saveManual(config) }) { notice(uiText(R.string.games_snapshot_saved)) }
        }
        points.snapshot()?.let { point -> sheet.action(uiText(R.string.games_snapshot_restore)) { restore(point) } }
        prefs.getString("$key.undo", null)?.let { value ->
            sheet.action(uiText(R.string.games_undo_profile)) { restore(JSONObject(value), undo = true) }
        }
        transfer?.let { id ->
            sheet.section(uiText(R.string.games_community_records))
            sheet.text(uiText(R.string.games_community_scope))
            sheet.action(uiText(R.string.games_export_report)) {
                val report = LunetSheet(activity, uiText(R.string.games_playtest_result))
                for (rating in ratings) report.action(ratingLabel(rating)) { exportReport(id, rating) }
                report.show()
            }
            sheet.action(uiText(R.string.games_import_report)) {
                activity.pickGameData(null, "*/*") { uri ->
                    importReport(id) {
                        checkNotNull(activity.contentResolver.openInputStream(uri)).use { CommunityLibrary.read(it) }
                    }
                }
            }
            val base = prefs.getString("community.base", null).orEmpty()
            sheet.action(uiText(R.string.games_online_library), description = uiText(R.string.games_online_scope)) {
                CommunityLibrarySheet.show(activity, id, name, base) { site, text ->
                    importReport(id, site) { text }
                }
            }
            if (base.isNotEmpty()) sheet.action(uiText(R.string.games_forget_library)) {
                prefs.edit().remove("community.base").apply()
                profiles()
            }
            val records = JSONArray(prefs.getString("$key.records", "[]")!!)
            for (i in 0 until records.length()) {
                val report = records.getJSONObject(i)
                sheet.action(summary(report), description = uiText(R.string.games_community_view)) { preview(report) }
            }
        }
        sheet.show()
    }

    private fun confirmTrial(trial: JSONObject) {
        LunetSheet(activity, uiText(R.string.games_confirm_playable))
            .text(trialDescription(trial))
            .text(uiText(R.string.games_confirm_playable_hint))
            .action(uiText(R.string.action_cancel)) {}
            .action(uiText(R.string.games_confirm_save)) {
                work({ points.saveTrial(trial) }) { notice(uiText(R.string.games_working_saved)) }
            }.show()
    }

    private fun restore(record: JSONObject, undo: Boolean = false) {
        val clear = undo && !record.getBoolean("custom")
        val trial = record.optJSONObject("trial")
        val wanted = trial?.getJSONObject("config") ?: record.optJSONObject("manual") ?: record.getJSONObject("config")
        LunetSheet(activity, name).text(if (clear) uiText(R.string.games_restore_auto) else uiText(R.string.games_restore_profile))
            .action(uiText(R.string.games_confirm_restore)) { replace(if (clear) null else wanted, trial) }.action(uiText(R.string.action_cancel)) {}.show()
    }

    private fun replace(wanted: JSONObject?, trial: JSONObject? = null) {
        work({
            val current = ComponentManager.gameConfig(activity, profile, game)
            val backup = JSONObject().put("custom", current.getBoolean("custom")).put("config", current.getJSONObject("config"))
            val undo = "$key.undo"
            val previous = prefs.getString(undo, null)
            check(prefs.edit().putString(undo, backup.toString()).commit()) { uiText(R.string.games_profile_backup_failed) }
            try {
                when {
                    wanted == null -> ComponentManager.removeGameConfig(activity, profile, game)
                    trial != null -> ComponentManager.restoreGameTrial(activity, profile, game, trial)
                    else -> ComponentManager.setGameConfig(activity, profile, game, wanted)
                }
            } catch (failure: Exception) {
                if (!prefs.edit().putString(undo, previous).commit()) error(uiText(R.string.games_profile_undo_failed))
                throw failure
            }
        }) { refresh() }
    }

    private fun exportReport(id: TransferTitle, rating: String) {
        activity.pickGameData("lunet-${id.source}-${id.id.take(16)}-${System.currentTimeMillis()}.json", "application/json") { uri ->
            work({
                val settings = JSONObject()
                for (field in PortableSettings.fields) if (config.has(field)) settings.put(field, config.get(field))
                val version = activity.packageManager.getPackageInfo(activity.packageName, 0).versionName ?: "unknown"
                val report = JSONObject().put("format", "lunet-compat-1").put("source", id.source).put("game", id.id)
                    .put("soc", device).put("sdk", Build.VERSION.SDK_INT).put("version", version)
                    .put("result", rating).put("settings", settings)
                val text = report.toString()
                CommunityLibrary.records(text, id, ratings, online = false)
                checkNotNull(activity.contentResolver.openOutputStream(uri, "wt")).use { it.write(text.toByteArray()) }
            }) { notice(uiText(R.string.games_report_exported)) }
        }
    }

    private fun importReport(id: TransferTitle, site: String? = null, load: () -> String) {
        work({
            val incoming = CommunityLibrary.records(load(), id, ratings, online = site != null).map { JSONObject(it) }
            val records = JSONArray(prefs.getString("$key.records", "[]")!!)
            val combined = (incoming + (0 until records.length()).map(records::getJSONObject))
                .distinctBy { it.toString() }.take(32)
                .sortedByDescending { it.getString("soc").equals(device, ignoreCase = true) }
            val next = JSONArray(combined)
            val edit = prefs.edit().putString("$key.records", next.toString())
            if (site != null) edit.putString("community.base", site)
            check(edit.commit()) { uiText(R.string.games_report_save_failed) }
            incoming
        }) { items -> if (items.size == 1) preview(items.first()) else profiles() }
    }

    private fun summary(item: JSONObject) =
        "${item.getString("soc")} · API ${item.getInt("sdk")} · ${ratingLabel(item.getString("result"))} · ${item.getString("version")}"

    private fun preview(item: JSONObject) {
        val settings = item.getJSONObject("settings")
        val merged = JSONObject(config.toString())
        val changes = PortableSettings.fields.mapNotNull { field ->
            val old = merged.opt(field)
            val new = settings.opt(field)
            if (old == new) return@mapNotNull null
            if (new == null) merged.remove(field) else merged.put(field, new)
            uiText(R.string.games_change, GameSettingsText.label(field),
                GameSettingsText.value(field, old), GameSettingsText.value(field, new))
        }
        LunetSheet(activity, summary(item)).text(uiText(R.string.games_community_unverified, device))
            .text(changes.joinToString("\n").ifBlank { uiText(R.string.games_unchanged) })
            .action(uiText(R.string.games_apply_profile), enabled = changes.isNotEmpty() && item.getString("result") == ratings.first()) { replace(merged) }
            .action(uiText(R.string.games_keep_report)) {}.show()
    }

    fun openSaves() {
        transfer?.let(::saves)
    }

    private fun saves(id: TransferTitle) {
        val profiles = if (id.source == "steam") listOf("steam", "vkcube") else listOf("vkcube")
        val sheet = LunetSheet(activity, uiText(R.string.games_manage_saves))
            .text(uiText(R.string.games_manage_saves_hint))
        SaveSyncSheet.management(sheet, activity, game)
        GameCheckpointSheet.management(sheet, activity, game, id)
        sheet.section(uiText(R.string.games_save_environment))
        for (kind in profiles) {
            val label = when {
                kind == "steam" -> uiText(R.string.games_steam_launch)
                id.source == "steam" -> uiText(R.string.games_legacy_direct)
                id.source == "epic" -> uiText(R.string.games_epic_launch)
                else -> uiText(R.string.games_direct)
            }
            val relative = if (config.optBoolean("separatePrefix")) "$kind.games/$game" else kind
            sheet.action(label, description = if (config.optBoolean("separatePrefix")) uiText(R.string.games_separate_environment) else uiText(R.string.games_shared_environment)) {
                work({
                    val base = ComponentManager.root(activity).canonicalFile
                    val root = File(base, "prefixes/$relative")
                    require(root.canonicalFile == root && root.isDirectory) { uiText(R.string.games_launch_to_create_prefix) }
                    val backups = File(activity.filesDir, "save-backups/$key/$relative").canonicalFile
                    RuntimeDataLease.acquire(activity.filesDir).use {
                        check(LinuxSessionService.currentHandle() == 0L) { uiText(R.string.games_end_session) }
                        SaveArchive.recover(root, backups, id)
                        Triple(root, SaveLocations.candidates(root), backups)
                    }
                }) { (root, folders, backups) -> saveFolders(id, root, folders, backups, relative) }
            }
        }
        sheet.show()
    }

    private fun saveFolders(id: TransferTitle, root: File, folders: List<String>, backups: File, prefix: String) {
        val sheet = LunetSheet(activity, uiText(R.string.games_transfer_saves)).text(uiText(R.string.games_transfer_scope, name))
            .action(uiText(R.string.games_restore_from_file)) {
                activity.pickGameData(null, "*/*") { uri -> checkSave(id, root, backups, uri = uri) }
            }
            .action(uiText(R.string.games_recover_local)) {
                work({
                    backups.listFiles().orEmpty().mapNotNull { dir ->
                        val index = File(dir, SaveManifest.FILE)
                        if (!index.isFile || index.canonicalFile != index) return@mapNotNull null
                        val info = index.inputStream().use(SaveManifest::readLimited)?.let(SaveManifest::decode)
                            ?: return@mapNotNull null
                        dir to info
                    }.sortedByDescending { it.second.createdAtMs }
                }) { history ->
                    val items = LunetSheet(activity, uiText(R.string.games_restore_previous))
                    if (history.isEmpty()) items.text(uiText(R.string.games_no_backups))
                    for ((dir, info) in history) {
                        val date = java.text.DateFormat.getDateTimeInstance(
                            java.text.DateFormat.DEFAULT, java.text.DateFormat.DEFAULT, uiLocale,
                        ).format(java.util.Date(info.createdAtMs))
                        items.action(date, description = uiQuantity(R.plurals.games_original_files, info.entries.size, info.entries.size)) {
                            checkSave(id, root, backups, local = dir)
                        }
                    }
                    items.show()
                }
            }
        if (id.source != "steam" || prefix.substringBefore('.') == "steam") {
            GameCheckpointSheet.enroll(sheet, activity, game, id, prefix, folders)
            SaveSyncSheet.enroll(sheet, activity, game, id, prefix, folders)
        }
        sheet.section(uiText(R.string.games_export_folder))
        if (folders.isEmpty()) sheet.text(uiText(R.string.games_no_folders))
        for (folder in folders) sheet.action(folder) {
            activity.pickGameData("lunet-${id.source}-${id.id.take(16)}-${System.currentTimeMillis()}.zip", "application/zip") { uri ->
                work({
                    RuntimeDataLease.acquire(activity.filesDir).use {
                        val files = SaveCollect.collect(mapOf(SaveRoot.Prefix to root), listOf(SaveRoot.Prefix to folder))
                        require(files.isNotEmpty() && files.all { SaveTransfer.allowed(SaveEntry(it.root, it.path, 0, "")) }) {
                            uiText(R.string.games_unsupported_folder)
                        }
                        checkNotNull(activity.contentResolver.openOutputStream(uri, "wt")).use {
                            SaveArchive.export(it, id.source, id.id, name, files, System.currentTimeMillis())
                        }
                    }
                }) { notice(uiQuantity(R.plurals.games_exported_files, it.entries.size, it.entries.size)) }
            }
        }
        sheet.show()
    }

    private fun checkSave(id: TransferTitle, root: File, backups: File, uri: Uri? = null, local: File? = null) {
        // Re-open and re-verify after confirmation, so a picker/provider cannot swap the file.
        fun <T> staged(block: (SaveManifest, File) -> T): T {
            if (local != null) {
                val manifest = File(local, SaveManifest.FILE).inputStream().use(SaveManifest::readLimited)
                    ?.let(SaveManifest::decode) ?: error(uiText(R.string.games_manifest_unavailable))
                SaveTransfer.validate(manifest, id)
                return block(manifest, local)
            }
            val staging = File(activity.cacheDir.canonicalFile, "save-${UUID.randomUUID()}")
            try {
                val (manifest, error) = checkNotNull(activity.contentResolver.openInputStream(requireNotNull(uri))).use { SaveArchive.verify(it, staging) }
                requireNotNull(manifest) { error ?: uiText(R.string.games_save_corrupt) }
                SaveTransfer.validate(manifest, id)
                return block(manifest, staging)
            } finally {
                staging.deleteRecursively()
            }
        }
        work({
            staged { manifest, _ ->
                manifest to RuntimeDataLease.acquire(activity.filesDir).use { SaveArchive.conflicts(root, manifest) }
            }
        }) { (expected, existing) ->
            val folder = SaveTransfer.folders(expected).single()
            LunetSheet(activity, uiText(R.string.games_restore_to, name))
                .text(uiText(R.string.games_restore_details, folder, expected.entries.size, existing.size))
                .action(uiText(R.string.games_backup_restore), destructive = true) {
                    work({
                        RuntimeDataLease.acquire(activity.filesDir).use {
                            staged { actual, staging ->
                                require(expected == actual && existing == SaveArchive.conflicts(root, actual)) {
                                    uiText(R.string.games_save_changed)
                                }
                                val backup = File(backups, UUID.randomUUID().toString())
                                when (val result = SaveArchive.apply(actual, staging, mapOf(SaveRoot.Prefix to root),
                                    id.source, id.id, LinuxSessionService.currentHandle() != 0L, backup)) {
                                    is SaveImportResult.Refused -> error(result.reason)
                                    is SaveImportResult.Done -> uiText(R.string.games_restored_count, result.written, result.backedUp) +
                                        (result.backupDir?.let { uiText(R.string.games_recovery_hint) } ?: "")
                                }
                            }
                        }
                    }, ::notice)
                }.action(uiText(R.string.action_cancel)) {}.show()
        }
    }

    private companion object {
        // lunet-compat-1 uses these exact strings on disk and when exchanging reports.
        val ratings = listOf("可玩", "能启动但无法正常游玩", "启动失败")

        fun ratingLabel(value: String): String = when (value) {
            ratings[0] -> uiText(R.string.games_playable)
            ratings[1] -> uiText(R.string.games_unplayable)
            ratings[2] -> uiText(R.string.games_launch_failed)
            else -> value
        }
    }
}
