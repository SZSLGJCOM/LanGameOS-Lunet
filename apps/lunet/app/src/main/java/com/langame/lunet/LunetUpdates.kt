package com.langame.lunet

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.widget.ProgressBar
import android.widget.Toast
import java.io.File
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/** Foreground-only update checks. No update ever installs without an explicit user choice. */
internal object LunetUpdates {
    const val PICK_FOLDER = 0x5531
    private const val ALLOW_INSTALL = 0x5532
    private const val INTERVAL = 4 * 60 * 60_000L
    private val worker = Executors.newSingleThreadExecutor()
    private val main = Handler(Looper.getMainLooper())
    private var pending: UpdateRelease? = null

    private fun usable(activity: Activity) = !activity.isFinishing && !activity.isDestroyed

    private fun ready(activity: Activity): Boolean {
        val idle = (activity as? MainActivity)?.idleForUpdate()
            ?: (LinuxSessionService.currentHandle() == 0L && !ComponentSetupFlow.installing())
        if (!idle) Toast.makeText(activity, uiText(R.string.update_busy), Toast.LENGTH_LONG).show()
        return idle
    }

    @Suppress("DEPRECATION")
    private fun version(app: Context) = app.packageManager.getPackageInfo(app.packageName, 0)

    private fun UpdateRepository.Report.notice(app: Context) =
        notice(version(app).longVersionCode, File(ComponentManager.root(app), "setup.json").isFile)

    fun restoreNotice(context: Context, render: (String?) -> Unit) {
        val app = context.applicationContext
        worker.execute {
            val label = try {
                UpdateSources.config(app)?.let { UpdateRepository(app, it) { false }.cachedReport()?.notice(app) }
            } catch (failure: Exception) {
                android.util.Log.w("LunetUpdates", "Could not read the last update check", failure)
                null
            }
            main.post { render(label) }
        }
    }

    fun observeNotice(context: Context, render: (String?) -> Unit): AutoCloseable {
        val prefs = UpdateSources.prefs(context)
        val listener = SharedPreferences.OnSharedPreferenceChangeListener { _, key ->
            if (key == null || key == "channel" || key == "source" || key.endsWith(".envelope")) {
                restoreNotice(context, render)
            }
        }
        prefs.registerOnSharedPreferenceChangeListener(listener)
        restoreNotice(context, render)
        return AutoCloseable { prefs.unregisterOnSharedPreferenceChangeListener(listener) }
    }

    fun automatic(activity: MainActivity) {
        val app = activity.applicationContext
        val prefs = UpdateSources.prefs(app)
        if (!prefs.getBoolean("automatic", true) || UpdateSources.mode(app) == UpdateSources.FOLDER) return
        val now = System.currentTimeMillis()
        if (now - prefs.getLong("lastAttempt", 0L) in 0 until INTERVAL) return
        prefs.edit().putLong("lastAttempt", now).apply()
        worker.execute {
            val config = runCatching { UpdateSources.config(app) }.getOrNull() ?: return@execute
            val report = runCatching { UpdateRepository(app, config) { false }.checkUpdates() }.getOrNull() ?: return@execute
            val release = report.release
            if (report.notice(app) == null) return@execute
            main.post {
                if (!usable(activity) || !activity.hasWindowFocus() || !activity.idleForUpdate() ||
                    !prefs.getBoolean("automatic", true) || UpdateSources.channel(app, config) != release.channel ||
                    UpdateSources.mode(app) == UpdateSources.FOLDER ||
                    prefs.getString("notified", null) == release.fingerprint) return@post
                prefs.edit().putString("notified", release.fingerprint).apply()
                present(activity, config, report)
            }
        }
    }

    fun show(activity: Activity, notice: String? = null) {
        if (!usable(activity)) return
        val config = try {
            UpdateSources.config(activity)
        } catch (_: Exception) {
            LunetSheet(activity, uiText(R.string.update_check_failed), compact = true).text(uiText(R.string.update_bad_config)).show()
            return
        }
        center(activity, config, notice = notice)
    }

    private fun center(activity: Activity, config: UpdateConfig?, checked: UpdateRepository.Report? = null, notice: String? = null) {
        val version = version(activity)
        val title = when {
            checked == null -> R.string.update_center
            checked.partial -> R.string.update_partial
            else -> R.string.update_current
        }
        val sheet = LunetSheet(activity, uiText(title), compact = true).text("LanGameOS Lunet  " + version.versionName)
        if (config != null) {
            val retry = checked?.partial == true
            val action = when {
                retry -> R.string.action_retry
                notice != null -> R.string.update_view
                else -> R.string.update_check
            }
            sheet.action(uiText(action),
                description = notice ?: uiText(if (retry) R.string.update_partial_desc else R.string.update_scope), icon = R.drawable.ic_download) {
                manual(activity, config)
            }
            steamSetup(activity, sheet)
        } else {
            sheet.text(uiText(R.string.update_offline_only))
        }
        sheet.action(uiText(R.string.update_installed), description = uiText(R.string.update_installed_desc)) {
            ComponentsSheet.showDetails(activity)
        }
        if (config != null) UpdateOptions.rows(activity, sheet, config)
        sheet.show()
    }

    private fun steamSetup(activity: Activity, sheet: LunetSheet) {
        sheet.action(uiText(R.string.update_prepare_steam), description = uiText(R.string.update_prepare_steam_desc),
            icon = R.drawable.ic_package) {
            if (!ready(activity)) return@action
            ComponentSetupFlow.prepareGame(activity, GameRuntime.SteamClient) {
                if (usable(activity)) {
                    (activity as? MainActivity)?.refreshGameRuntime()
                    Toast.makeText(activity, ComponentSetupText.readyTitle, Toast.LENGTH_LONG).show()
                }
            }
        }
    }

    private fun manual(activity: Activity, config: UpdateConfig) {
        val cancelled = AtomicBoolean()
        val dialog = LunetSheet(activity, uiText(R.string.update_checking), compact = true).text(uiText(R.string.update_scope))
            .onClosing { cancelled.set(true) }.action(uiText(R.string.action_cancel)) {}.show()
        val app = activity.applicationContext
        worker.execute {
            val result = runCatching {
                UpdateRepository(app, config, cancelled::get).checkUpdates(version(app).longVersionCode)
            }
            main.post {
                if (cancelled.get() || !usable(activity)) return@post
                dialog.dismiss()
                result.fold({ present(activity, config, it) }, { failed(activity, it) })
            }
        }
    }

    private fun present(activity: Activity, config: UpdateConfig, report: UpdateRepository.Report) {
        val release = report.release
        val app = release.newerThan(version(activity).longVersionCode)
        if (app == null && !report.newSetup) return center(activity, config, report)
        val title = if (app != null) uiText(R.string.update_version_available, app.version)
            else uiText(R.string.update_components_available)
        val sheet = LunetSheet(activity, title, compact = true)
        if ((app != null || release.app == null) && release.notes.isNotBlank()) sheet.text(release.notes)
        if (app != null) {
            val action = if (UpdateSources.folder(activity) == null) R.string.update_install else R.string.setup_install_offline
            sheet.action(uiText(action), description = uiText(R.string.update_install_desc, StoragePolicy.size(app.file.size)),
                dismissBeforeAction = false) {
                requestInstall(activity, config, release)
            }
        }
        if (report.newSetup) {
            sheet.action(uiText(R.string.update_review), description = uiText(R.string.setup_auto_match)) {
                review(activity, config, release)
            }
        }
        sheet.action(uiText(R.string.update_later)) {}
        sheet.action(uiText(R.string.update_back)) { show(activity) }.show()
    }

    private fun review(activity: Activity, config: UpdateConfig, release: UpdateRelease) {
        val app = activity.applicationContext
        val cancelled = AtomicBoolean()
        val dialog = LunetSheet(activity, uiText(R.string.update_components_check), compact = true).text(uiText(R.string.update_verifying))
            .onClosing { cancelled.set(true) }.show()
        val repo = UpdateRepository(app, config, cancelled::get)
        ComponentManager.submit({ repo.review(release) }) { result -> main.post {
            if (cancelled.get() || !usable(activity)) return@post
            dialog.dismiss()
            result.fold({ (bundle, _) ->
                LunetSheet(activity, uiText(R.string.update_confirm_catalog), compact = true)
                    .text(uiText(R.string.update_catalog_notice))
                    .action(uiText(R.string.update_accept_catalog)) {
                        if (!ready(activity)) return@action
                        val saving = LunetSheet(activity, uiText(R.string.update_saving_catalog), compact = true)
                            .text(uiText(R.string.update_checking_installed)).show()
                        ComponentManager.submit({
                            repo.requireCurrent(release)
                            ComponentManager.importUpdate(app, bundle)
                        }) { saved -> main.post done@{
                            if (!usable(activity)) return@done
                            saving.dismiss()
                            saved.fold({
                                Toast.makeText(activity, uiText(R.string.update_catalog_saved), Toast.LENGTH_LONG).show()
                                show(activity)
                            }, { failed(activity, it) })
                        } }
                    }.action(uiText(R.string.action_cancel)) {}.show()
            }, { failed(activity, it) })
        } }
    }

    @Suppress("DEPRECATION")
    private fun requestInstall(activity: Activity, config: UpdateConfig, release: UpdateRelease) {
        if (!ready(activity)) return
        if (!activity.packageManager.canRequestPackageInstalls()) {
            LunetSheet(activity, uiText(R.string.update_allow_install), compact = true).text(uiText(R.string.update_permission_notice))
                .action(uiText(R.string.update_open_settings)) {
                    val request = Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:" + activity.packageName))
                    pending = release
                    try {
                        activity.startActivityForResult(request, ALLOW_INSTALL)
                    } catch (_: android.content.ActivityNotFoundException) {
                        pending = null
                        failed(activity, IllegalStateException(uiText(R.string.update_no_permission_settings)))
                    } catch (_: SecurityException) {
                        pending = null
                        failed(activity, IllegalStateException(uiText(R.string.update_blocked)))
                    }
                }.action(uiText(R.string.action_cancel)) {}.show()
            return
        }
        download(activity, config, release)
    }

    fun result(activity: MainActivity, request: Int, code: Int, intent: Intent?): Boolean {
        when (request) {
            PICK_FOLDER -> {
                val uri = intent?.data
                if (code == Activity.RESULT_OK && uri?.scheme == "content") {
                    try {
                        activity.contentResolver.takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION)
                        UpdateSources.select(activity, UpdateSources.FOLDER, uri.toString())
                    } catch (_: SecurityException) {
                        failed(activity, IllegalStateException(uiText(R.string.update_no_folder_access)))
                        return true
                    }
                }
                show(activity)
            }
            ALLOW_INSTALL -> {
                val release = pending
                pending = null
                val config = UpdateSources.config(activity)
                if (release != null && config != null && activity.packageManager.canRequestPackageInstalls()) {
                    // Activity.onActivityResult can run before onStart sets the foreground flag.
                    activity.window.decorView.post { if (usable(activity)) requestInstall(activity, config, release) }
                } else show(activity)
            }
            else -> return false
        }
        return true
    }

    private fun download(activity: Activity, config: UpdateConfig, release: UpdateRelease) {
        val app = activity.applicationContext
        val apk = requireNotNull(release.app)
        val cancelled = AtomicBoolean()
        val progress = if (UpdateSources.folder(app) == null) R.string.update_downloading else R.string.update_copying
        val label = LunetStyle.text(activity, uiText(R.string.update_preparing), 14f)
        val bar = ProgressBar(activity, null, android.R.attr.progressBarStyleHorizontal).apply {
            progressDrawable = LunetStyle.progressDrawable(activity)
        }
        val dialog = LunetSheet(activity, uiText(R.string.update_app), compact = true).view(label).view(bar)
            .onClosing { cancelled.set(true) }.action(uiText(R.string.update_pause), description = uiText(R.string.update_pause_desc)) {}.show()
        val repository = UpdateRepository(app, config, cancelled::get)
        worker.execute {
            val result = runCatching {
                var percent = -1
                repository.apk(release) { bytes ->
                    val next = (bytes * 100 / apk.file.size).toInt()
                    if (next != percent) {
                        percent = next
                        main.post {
                            if (!cancelled.get()) {
                                label.text = if (next == 100) uiText(R.string.update_verifying_apk) else uiText(progress, next)
                                bar.progress = next
                            }
                        }
                    }
                }
            }
            main.post {
                if (!usable(activity) || cancelled.get()) return@post
                dialog.dismiss()
                result.fold({ file ->
                    if (!activity.window.decorView.isShown || !ready(activity)) return@post
                    try {
                        repository.requireCurrent(release)
                        ApkUpdate.prompt(activity, file)
                    } catch (failure: IllegalStateException) {
                        failed(activity, failure)
                    }
                }, { failed(activity, it) })
            }
        }
    }

    private fun failed(activity: Activity, failure: Throwable) {
        val message = when (failure) {
            is IllegalStateException -> failure.message?.takeIf { "://" !in it }
            is java.io.IOException -> uiText(R.string.update_io_error)
            else -> null
        }
        LunetSheet(activity, uiText(R.string.update_failed), compact = true).text(message ?: uiText(R.string.update_invalid_files))
            .action(uiText(R.string.update_back)) { show(activity) }.show()
    }
}
