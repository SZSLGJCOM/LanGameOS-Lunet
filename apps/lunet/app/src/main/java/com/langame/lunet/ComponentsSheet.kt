package com.langame.lunet

import android.app.Activity
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.widget.Toast
import com.langame.lunet.ComponentSetupText.size
import org.json.JSONObject

/**
 * Shows active components for the device GPU. [ComponentManager] owns installation,
 * resume and switching on its worker thread.
 */
internal object ComponentsSheet {
    private val main = Handler(Looper.getMainLooper())

    private fun tierLabel(tier: String) = when (tier) {
        "adrenoA6xx" -> "Adreno 6xx"
        "adrenoA7xx" -> "Adreno 7xx"
        "adrenoA8xx" -> "Adreno 8xx"
        "mali" -> "Mali / Immortalis"
        "other" -> uiText(R.string.setup_gpu_other)
        else -> tier
    }

    /**
     * Entry from the home screen and settings: while Steam still needs components this opens the
     * guided install ([ComponentSetupFlow]); otherwise the full per-slot list ([showDetails]).
     */
    fun show(activity: Activity) {
        ComponentSetupFlow.show(activity, GuestSessionType.STEAM, detailsIfNothingToInstall = true)
    }

    private enum class Source { NETWORK, FOLDER, BUNDLED }

    private data class Details(val recovery: String, val status: JSONObject, val usage: JSONObject, val source: Source)

    /** Per-slot list: active component, install/resume, switch, holds and storage. */
    fun showDetails(activity: Activity, returnTo: String? = null) {
        ComponentManager.submit({
            val recovery = ComponentManager.recover(activity)
            val status = ComponentManager.status(activity)
            val source = when {
                status.optBoolean("offline") -> Source.BUNDLED
                status.optString("signature") == "verified" && UpdateSources.folder(activity) != null &&
                    ComponentManager.hasProductKeys(activity) -> Source.FOLDER
                else -> Source.NETWORK
            }
            Details(recovery, status, ComponentManager.usage(activity), source)
        }) { result ->
            main.post {
                if (activity.isFinishing || activity.isDestroyed) return@post
                result.fold(
                    onSuccess = { render(activity, it, returnTo) },
                    onFailure = { LunetSheet(activity, HomeUiText.components).failure(ComponentSetupText.checkFailed(it), it)
                        .action(uiText(R.string.setup_change_config)) { ComponentSetupImportFragment.pick(activity) }.show() },
                )
            }
        }
    }

    private fun readinessLabel(readiness: String) = uiText(when (readiness) {
        "ready" -> R.string.setup_components_ready
        "needsComponents" -> R.string.setup_components_missing
        "unsupported" -> R.string.setup_components_unsupported
        else -> R.string.setup_unknown_state
    })

    private fun render(activity: Activity, details: Details, returnTo: String?) {
        val (recovery, status, usage, source) = details
        val tier = tierLabel(status.getString("tier"))
        val devTier = if (status.optBoolean("devTier")) uiText(R.string.setup_debug_override) else ""
        val sourceLabel = when (source) {
            Source.NETWORK -> R.string.setup_resumable
            Source.FOLDER -> R.string.update_folder
            Source.BUNDLED -> R.string.setup_offline_copy
        }
        val sheet = LunetSheet(activity, HomeUiText.components)
            .text(uiText(R.string.setup_components_info, tier, devTier, uiText(sourceLabel)))
            .action(uiText(R.string.update_check), description = uiText(R.string.setup_check_desc)) { LunetUpdates.show(activity) }
        if (status.optBoolean("canRollback")) {
            sheet.action(uiText(R.string.setup_rollback), description = uiText(R.string.setup_rollback_desc)) {
                LunetSheet(activity, uiText(R.string.setup_rollback))
                    .text(uiText(R.string.setup_rollback_body))
                    .action(uiText(R.string.setup_rollback_confirm)) {
                        run(activity, uiText(R.string.setup_restoring), done = { uiText(R.string.setup_restored) }) {
                            ComponentManager.rollbackUpdate(activity)
                        }
                    }
                    .action(uiText(R.string.action_cancel)) { showDetails(activity) }
                    .show()
            }
        }
        when (recovery) {
            "rolledBack" -> sheet.text(uiText(R.string.setup_rolled_back))
            "rolledForward" -> sheet.text(uiText(R.string.setup_rolled_forward))
        }
        SteamProton.component(activity, sheet, status)
        if (!status.getBoolean("catalogConfigured")) {
            sheet.text(ComponentSetupText.noCatalog)
            sheet.setupSources(
                fetchDefault = {
                    ComponentSetupImportFragment.offerDefault(activity, GuestSessionType.STEAM) { showDetails(activity) }
                },
                pickLocal = { ComponentSetupImportFragment.pick(activity) { showDetails(activity) } },
            )
            sheet.show()
            return
        }
        sheet.text(when (status.optString("signature")) {
            "verified" -> uiText(R.string.setup_signature_ok)
            else -> uiText(R.string.setup_signature_unknown)
        })
        val profiles = status.optJSONObject("profiles")
        if (profiles != null) {
            val labels = listOf("steam" to "Steam", WineLayer.PROFILE to uiText(R.string.setup_profile_windows))
            sheet.text(labels.joinToString("\n") { (key, label) ->
                uiText(R.string.setup_label_value, label, readinessLabel(profiles.optString(key)))
            })
        }
        val slots = status.getJSONArray("slots")
        for (i in 0 until slots.length()) {
            val slot = slots.getJSONObject(i)
            val slotName = slot.getString("slot")
            if (slotName == "rootfsDesktop" && ComponentManager.desktopKit(activity) != null) continue
            // The Steam tool must also be registered with the client. Use its dedicated row above.
            if (slotName == "steamProton") continue
            val active = slot.optString("active").takeIf { !slot.isNull("active") }
            sheet.section(ComponentSetupText.slotLabel(slotName))
            val candidates = slot.getJSONArray("candidates")
            if (candidates.length() == 0) {
                sheet.text(uiText(R.string.setup_no_candidates))
                continue
            }
            if (slot.getBoolean("fallback")) {
                sheet.text(if (active == null) uiText(R.string.setup_select_again) else uiText(R.string.setup_using_fallback, active))
            }
            for (j in 0 until candidates.length()) {
                val c = candidates.getJSONObject(j)
                val id = c.getString("id")
                val installed = c.getBoolean("installed")
                val upgradeFrom = if (installed || c.isNull("installedVersion")) null else c.getString("installedVersion")
                val held = c.optBoolean("held")
                val version = "$id ${c.getString("version")}"
                val label = if (held) uiText(R.string.setup_pinned, version) else version
                when {
                    installed && id == active -> {
                        sheet.text(uiText(R.string.setup_in_use, label))
                        if (held) {
                            sheet.action(uiText(R.string.setup_unpin, id), description = uiText(R.string.setup_unpin_desc)) {
                                run(activity, uiText(R.string.setup_unpin_title), returnTo = id) { ComponentManager.unhold(activity, id) }
                            }
                        } else {
                            sheet.action(uiText(R.string.setup_pin, id), description = uiText(R.string.setup_pin_desc)) {
                                run(activity, uiText(R.string.setup_pin_title), returnTo = id) { ComponentManager.hold(activity, id) }
                            }
                        }
                    }
                    installed -> sheet.action(label, description = uiText(R.string.setup_installed)) {
                        run(activity, uiText(R.string.setup_switch), returnTo = id) { ComponentManager.select(activity, slotName, id) }
                    }
                    held -> sheet.action(label, enabled = false, description = uiText(R.string.setup_unpin_first)) {}
                    !c.getBoolean("sourceConfigured") -> sheet.action(label, enabled = false, description = uiText(R.string.setup_source_missing)) {}
                    else -> {
                        val action = when {
                            upgradeFrom != null -> uiText(R.string.setup_upgrade, upgradeFrom)
                            source != Source.NETWORK -> uiText(R.string.setup_install_offline)
                            else -> uiText(R.string.update_install)
                        }
                        val detail = uiText(when (source) {
                            Source.NETWORK -> R.string.setup_can_resume
                            Source.FOLDER -> R.string.update_folder
                            Source.BUNDLED -> R.string.setup_in_package
                        })
                        sheet.action(label, description = uiText(R.string.setup_install_detail, action, size(c.getLong("size")), detail)) {
                            install(activity, id, source != Source.NETWORK)
                        }
                    }
                }
                if (held && !(installed && id == active)) {
                    sheet.action(uiText(R.string.setup_unpin, id), description = uiText(R.string.setup_unpin_requirement)) {
                        run(activity, uiText(R.string.setup_unpin_title), returnTo = id) { ComponentManager.unhold(activity, id) }
                    }
                }
                if (id == returnTo) sheet.openAtLastAction()
            }
        }
        renderStorage(activity, sheet, usage)
        sheet.section(uiText(R.string.setup_source))
            .action(uiText(R.string.setup_change_config), description = uiText(R.string.setup_change_config_desc)) {
                ComponentSetupImportFragment.pick(activity)
            }
        sheet.show()
    }

    private fun renderStorage(activity: Activity, sheet: LunetSheet, usage: JSONObject) {
        sheet.section(uiText(R.string.setup_storage))
            .text(uiText(R.string.setup_usage, size(usage.getLong("total")), size(usage.getLong("payloads")),
                size(usage.getLong("trees")), size(usage.getLong("downloads")), size(usage.getLong("prefixes"))))
            .action(ComponentSetupText.cleanup, description = ComponentSetupText.cleanupDesc) {
                run(activity, uiText(R.string.storage_cleanup), done = ComponentSetupText::cleaned) { ComponentManager.collectGarbage(activity) }
            }
        for (profile in listOf("vkcube", "steam")) {
            val label = SelfRepairScreen.profileLabel(profile)
            sheet.action(uiText(R.string.setup_reset_prefix, label), destructive = true,
                description = uiText(R.string.setup_reset_prefix_desc)) {
                SelfRepairScreen.sharedPrefixReset(activity, profile, onCancel = { showDetails(activity) }) {
                    run(activity, uiText(R.string.setup_reset_prefix_title), done = { reset ->
                        if (reset) uiText(R.string.setup_prefix_reset) else uiText(R.string.setup_prefix_missing)
                    }) { ComponentManager.resetPrefix(activity, profile) }
                }.show()
            }
        }
    }

    /** Transfer with live bytes/percent, then the (indeterminate) verify-and-unpack phase. */
    private fun install(activity: Activity, id: String, offline: Boolean) {
        val progress = if (offline) R.string.setup_copying else R.string.setup_downloading
        val initial = if (offline) uiText(R.string.setup_reading_package) else ComponentSetupText.connecting
        val line = LunetStyle.text(activity, initial, 13f, LunetStyle.secondary)
        val title = uiText(R.string.setup_install, id)
        val sheet = LunetSheet(activity, title).view(line)
            .action(if (offline) uiText(R.string.setup_cancel_copy) else ComponentSetupText.cancel,
                description = uiText(R.string.setup_cancel_desc)) { ComponentManager.cancel() }
        var lastUi = 0L
        run(activity, title, sheet = sheet, returnTo = id) {
            ComponentManager.downloadAndInstall(activity, id, progress = { bytes, total ->
                val now = SystemClock.uptimeMillis()
                if (now - lastUi >= 200 || bytes == total) {
                    lastUi = now
                    val percent = ComponentSetupText.percent(bytes, total)
                    main.post { line.text = uiText(progress, size(bytes), size(total), percent) }
                }
            }, installing = {
                main.post { line.text = uiText(if (offline) R.string.setup_copy_complete else R.string.setup_download_complete) }
            }, retrying = { notice -> main.post { line.text = ComponentSetupText.retrying(notice) } })
        }
    }

    private fun <T> run(
        activity: Activity,
        title: String,
        sheet: LunetSheet? = null,
        done: ((T) -> String)? = null,
        returnTo: String? = null,
        block: () -> T,
    ) {
        val progress = (sheet ?: LunetSheet(activity, title).text(uiText(R.string.setup_working))).show()
        ComponentManager.submit(block) { result ->
            main.post {
                if (activity.isFinishing || activity.isDestroyed) return@post
                progress.dismiss()
                result.fold(
                    onSuccess = { value ->
                        if (done != null) Toast.makeText(activity, uiText(R.string.setup_label_value, title, done(value)), Toast.LENGTH_LONG).show()
                        showDetails(activity, returnTo)
                    },
                    onFailure = {
                        LunetSheet(activity, title).failure(ComponentSetupText.reason(it), it)
                            .action(uiText(R.string.setup_back)) { showDetails(activity, returnTo) }.show()
                    },
                )
            }
        }
    }
}
