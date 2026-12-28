package com.langame.lunet

import android.app.Activity
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.os.StatFs
import java.io.File
import java.util.concurrent.Executors

/**
 * Storage page: usage per [StorageArea], a 「可安全释放」 card, and a clean-up page that first
 * says what it never touches, preselects only the safe items, keeps the uncertain ones with the
 * reason, and asks again before deleting ([StoragePolicy], [CleanupItem]).
 *
 * Guard rails: nothing runs while a Linux session is live or the desktop installer is busy; the
 * clean-up itself runs on the component thread, so it can never run beside an install or
 * download, and it gives up (instead of waiting) when that thread is busy. Component versions go
 * through the store's own collection (`gc`, refused natively while a session lease exists); cache
 * files go through [StorageCleanup] (allow-listed roots, links not followed, locks, credentials
 * and recently used entries skipped). Game files, saves / Wine prefixes, logins and settings are
 * never touched.
 */
internal class StorageScreen(private val activity: Activity) {
    private val main = Handler(Looper.getMainLooper())
    private var selected: Set<CleanupItem> = CleanupItem.DEFAULT
    private var panel: StorageUiTaskPanel? = null
    private var cleanupTask: StorageUiTask? = null
    private var pageVersion = 0L
    private var returnVisit: StorageReturnVisit? = null
    private var primaryDialog: android.app.Dialog? = null
    private var watching = false
    private val lifecycle = object : android.app.Application.ActivityLifecycleCallbacks {
        override fun onActivityDestroyed(owner: Activity) {
            if (owner !== activity) return
            returnVisit?.abandon()
            panel?.close()
            primaryDialog?.dismiss()
            unwatch()
        }
        override fun onActivityCreated(owner: Activity, state: android.os.Bundle?) = Unit
        override fun onActivityStarted(owner: Activity) = Unit
        override fun onActivityResumed(owner: Activity) = Unit
        override fun onActivityPaused(owner: Activity) = Unit
        override fun onActivityStopped(owner: Activity) = Unit
        override fun onActivitySaveInstanceState(owner: Activity, state: android.os.Bundle) = Unit
    }

    /** Only real visit completion navigates. Desktop discard/external child tools stay unavailable. */
    fun showForSetupReturn(onReturned: () -> Unit) {
        check(Looper.myLooper() == Looper.getMainLooper()) { "Storage UI must open on main" }
        if (gone() || returnVisit != null) return
        returnVisit = StorageReturnVisit {
            main.post { unwatch(); if (!gone()) onReturned() }
        }
        activity.application.registerActivityLifecycleCallbacks(lifecycle)
        watching = true
        show()
    }

    private fun unwatch() {
        if (watching) { watching = false; activity.application.unregisterActivityLifecycleCallbacks(lifecycle) }
    }
    private fun canPresent() = !gone() && returnVisit?.open != false
    private fun retirePrimary() { returnVisit?.replacePrimary() }
    private fun bindClosing(sheet: LunetSheet, token: Long?) {
        if (token != null) sheet.alsoOnClosing {
            if (gone()) { returnVisit?.abandon(); unwatch() } else returnVisit?.dismissPrimary(token)
        }
    }

    private class Snapshot(
        val areas: List<Pair<StorageArea, Long>>,
        val freeBytes: Long,
        val totalBytes: Long,
        val sizes: Map<CleanupItem, Long?>,
        val offered: List<CleanupItem>,
    )

    fun show() {
        if (!canPresent()) return
        val task = StorageUiTask()
        val working = taskPanel(LunetSheet(activity, TITLE).text(uiText(R.string.storage_calculating)), task) ?: return
        val registered = returnVisit?.register(task)
        val exit = StorageStatsExit(returnVisit, task)
        if (!exit.accepted || (returnVisit != null && registered == null)) { working.close(); return }
        val app = activity.applicationContext
        val desktop = ComponentDesktopInstall(activity).state()
        try {
            ComponentManager.submit({
                if (gone()) task.close()
                if (registered != null) registered.run { ComponentManager.usage(app) }
                else if (task.tryStart()) ComponentManager.usage(app) else null
            }) { usage ->
                if (!task.isOpen) { task.finish(); exit.exited(); return@submit }
                try {
                    WALKER.execute {
                        try {
                            if (!task.isOpen) { task.finish(); return@execute }
                            val result = runCatching { measure(app, usage.getOrNull(), desktop) }
                            main.post {
                                try {
                                    if (!working.complete(::retirePrimary)) return@post
                                    result.fold(::render) {
                                        val detail = it.message ?: it.javaClass.simpleName
                                        failed(TITLE, uiText(R.string.storage_calculation_failed, detail), ::show)
                                    }
                                } finally { registered?.uiCompleted() }
                            }
                        } finally { exit.exited() }
                    }
                } catch (error: java.util.concurrent.RejectedExecutionException) {
                    exit.exited()
                    main.post {
                        try {
                            if (working.complete(::retirePrimary)) failed(TITLE, error.message.orEmpty(), ::show)
                        } finally { registered?.uiCompleted() }
                    }
                }
            }
        } catch (error: Exception) {
            exit.exited()
            if (working.complete(::retirePrimary)) failed(TITLE, error.message.orEmpty(), ::show)
            registered?.uiCompleted()
        }
    }

    private fun render(snapshot: Snapshot) {
        val live = sessionLive()
        val level = LowSpace.level(snapshot.freeBytes)
        val sheet = LunetSheet(activity, TITLE)
        if (returnVisit != null) sheet.text(HomeUiText.storageSetupSafeOnly)
        if (level != LowSpace.Level.Ok) {
            sheet.text(uiText(R.string.setup_label_value, LowSpace.title(level), LowSpace.message(level, snapshot.freeBytes)))
        }
        // The chosen install volume (SD card) is checked on its own; the phone's storage is the line above.
        runCatching { StorageVolumes.lowSpaceNote(activity) }.getOrNull()?.let { sheet.text(it) }
        sheet.text(uiText(R.string.storage_capacity, StoragePolicy.size(snapshot.freeBytes), StoragePolicy.size(snapshot.totalBytes)))
            .section(uiText(R.string.storage_usage))
            .text(snapshot.areas.filter { it.second > 0 }.sortedByDescending { it.second }
                .joinToString("\n") { (area, bytes) -> "${area.label}　${StoragePolicy.size(bytes)}" }.ifEmpty { uiText(R.string.storage_usage_empty) })
            .section(uiText(R.string.storage_safe_to_free))
        val safe = offered(snapshot).filter { it.safe }.toSet()
        val known = StoragePolicy.estimate(safe, snapshot.sizes)
        sheet.text(if (CleanupItem.UnusedComponents in safe) uiText(R.string.storage_estimate_extra, StoragePolicy.size(known))
            else uiText(R.string.storage_estimate, StoragePolicy.size(known)))
        if (live) sheet.text(StoragePolicy.SESSION_LIVE)
        sheet.storageAction(uiText(R.string.storage_choose_cleanup), enabled = !live,
            description = uiText(R.string.storage_choose_cleanup_desc), icon = R.drawable.ic_settings) {
            if (sessionLive()) failed(TITLE, StoragePolicy.SESSION_LIVE) { render(snapshot) } else cleanup(snapshot)
        }
        val location = StorageLocationStore(activity)
        // Not for regular players until checked on a device: hidden unless the developer switch is on.
        if (returnVisit == null && location.enabled()) sheet.storageAction(StorageLocationText.TITLE, description = StorageLocationText.ACTION_DESC, icon = R.drawable.ic_settings) {
            val version = pageVersion
            val returned = StorageUiTask().apply { tryStart() }
            StorageLocationScreen(activity).show {
                main.post {
                    if (returned.finish() && version == pageVersion && !gone()) show()
                }
            }
        }
        sheet.storageAction(HomeUiText.components, enabled = returnVisit == null,
            description = uiText(R.string.storage_manage_components)) { ComponentsSheet.showDetails(activity) }
            .storageAction(HomeUiText.diagnostics, enabled = returnVisit == null,
                description = uiText(R.string.storage_manage_reports), icon = R.drawable.ic_info) { DiagnosticScreen(activity).show() }
        if (returnVisit == null) sheet.section(StorageLocationText.LAB_SECTION)
            .storageAction(StorageLocationText.LAB_SWITCH, selected = location.enabled(), description = StorageLocationText.labDescription(location.enabled())) {
                location.setEnabled(!location.enabled())
                render(snapshot)
            }
            .storageAction(GameShortcuts.LAB_SWITCH, selected = GameShortcuts.enabled(activity), description = GameShortcuts.labDescription(GameShortcuts.enabled(activity))) {
                GameShortcuts.setEnabled(activity, !GameShortcuts.enabled(activity))
                render(snapshot)
            }
        present(sheet)
    }

    private fun offered(snapshot: Snapshot) = StorageSetupPolicy.offered(snapshot.offered, returnVisit != null)

    private fun LunetSheet.storageAction(label: String, selected: Boolean = false, enabled: Boolean = true,
        description: String = "", icon: Int? = null, destructive: Boolean = false, action: () -> Unit): LunetSheet =
        this.action(label, selected, enabled, description, icon, destructive, dismissBeforeAction = returnVisit == null, action = action)

    private fun cleanup(snapshot: Snapshot) {
        val sheet = LunetSheet(activity, uiText(R.string.storage_cleanup)).text(StoragePolicy.PROMISE).section(uiText(R.string.storage_eligible))
        selected = selected.filter { it in offered(snapshot) }.toSet()
        for (item in offered(snapshot)) {
            val on = item in selected
            val size = snapshot.sizes[item]?.let { uiText(R.string.storage_approx_size, StoragePolicy.size(it)) } ?: uiText(R.string.storage_size_later)
            val note = if (item.safe) size else uiText(R.string.storage_unchecked, size)
            sheet.storageAction(item.label, selected = on, description = "$note\n${item.effect.removes}") {
                selected = if (on) selected - item else selected + item
                cleanup(snapshot)
            }
        }
        sheet.section(uiText(R.string.storage_kept))
            .text(StoragePolicy.KEPT.joinToString("\n") { uiText(R.string.setup_label_value, it.label, it.reason) })
        val estimate = StoragePolicy.estimate(selected, snapshot.sizes)
        sheet.storageAction(uiText(R.string.storage_clean_selected, StoragePolicy.size(estimate)),
            enabled = selected.isNotEmpty(), destructive = true) { confirm(snapshot) }
            .storageAction(uiText(R.string.action_back)) { render(snapshot) }
        present(sheet)
    }

    private fun confirm(snapshot: Snapshot) {
        val chosen = offered(snapshot).filter { it in selected }
        present(LunetSheet(activity, uiText(R.string.storage_confirm))
            .text(chosen.joinToString("\n\n") { uiText(R.string.storage_confirmation, it.label, it.effect.lines()) })
            .storageAction(uiText(R.string.storage_clean), destructive = true) { run(snapshot, chosen.toSet()) }
            .storageAction(uiText(R.string.action_cancel)) { cleanup(snapshot) })
    }

    private fun run(snapshot: Snapshot, chosen: Set<CleanupItem>) {
        // Same-screen duplicate admission is separate from the underlying runtime/session gate.
        if (!canPresent() || cleanupTask?.isBusy == true) return
        if (returnVisit != null && CleanupItem.DesktopBreakpoint in chosen) return
        val desktop = ComponentDesktopInstall(activity)
        StoragePolicy.blocker(sessionLive(), DiagnosticDesktopInstall.busy(desktop.state()))?.let {
            failed(uiText(R.string.storage_cleanup), it) { render(snapshot) }
            return
        }
        val task = StorageUiTask()
        val working = taskPanel(LunetSheet(activity, uiText(R.string.storage_cleanup)).text(uiText(R.string.storage_cleaning)), task) ?: return
        val registered = returnVisit?.register(task)
        if (returnVisit != null && registered == null) { working.close(); return }
        cleanupTask = task
        val app = activity.applicationContext
        // UI deadline, not a runtime try-lock. Atomic admission cancels only work still queued.
        main.postDelayed({
            if (gone()) working.close()
            if (task.cancelQueued()) {
                retirePrimary()
                working.close()
                if (!gone()) failed(uiText(R.string.storage_cleanup), StoragePolicy.INSTALLING) { render(snapshot) }
            }
        }, LOCK_WAIT_MS)
        ComponentManager.submit({
            if (gone()) task.close()
            if (registered != null) registered.run {
                check(!sessionLive()) { StoragePolicy.SESSION_LIVE }
                clean(app, chosen)
            } else {
                if (!task.tryStart()) return@submit null
                check(!sessionLive()) { StoragePolicy.SESSION_LIVE }
                clean(app, chosen)
            }
        }) { result ->
            main.post {
                try {
                    if (!working.complete(::retirePrimary)) return@post
                    result.fold({ done ->
                    if (done == null) return@fold
                    if (CleanupItem.DesktopBreakpoint in chosen) desktop.discard()
                    report(done, chosen)
                }) {
                    // gc refused because a session started meanwhile: the same line as the up-front check.
                    failed(uiText(R.string.storage_cleanup), if (it is SessionActiveException) StoragePolicy.SESSION_LIVE
                        else uiText(R.string.storage_cleanup_failed, it.message ?: it.javaClass.simpleName)) { show() }
                    }
                } finally { registered?.uiCompleted() }
            }
        }
    }

    private fun report(result: CleanupResult, chosen: Set<CleanupItem>) {
        val sheet = LunetSheet(activity, uiText(R.string.storage_finished))
            .text(if (CleanupItem.DesktopBreakpoint in chosen) uiText(R.string.storage_freed_desktop, StoragePolicy.size(result.freedBytes))
                else uiText(R.string.storage_freed, StoragePolicy.size(result.freedBytes)))
        if (result.skipped.isNotEmpty()) {
            sheet.section(uiText(R.string.storage_kept_files))
                .text(result.skipped.groupingBy { it.second }.eachCount().entries
                    .joinToString("\n") { (reason, count) -> uiQuantity(R.plurals.storage_skipped, count, reason, count) })
        }
        sheet.storageAction(uiText(R.string.storage_back_to_storage)) { show() }
        present(sheet)
    }

    private fun failed(title: String, message: String, back: (() -> Unit)? = null) {
        val sheet = LunetSheet(activity, title).text(message)
        if (back != null) sheet.storageAction(uiText(R.string.action_back)) { back() }
        present(sheet)
    }

    private fun replace(sheet: LunetSheet): Boolean {
        if (!canPresent()) return false
        val token = returnVisit?.replacePrimary()
        if (returnVisit != null && token == null) return false
        pageVersion++
        // Advance generation BEFORE closing an old primary/task panel.
        val oldPanel = panel; panel = null
        val oldDialog = primaryDialog; primaryDialog = null
        oldPanel?.close(); oldDialog?.dismiss()
        bindClosing(sheet, token)
        return true
    }

    private fun present(sheet: LunetSheet): android.app.Dialog? {
        if (!replace(sheet)) return null
        if (returnVisit != null) sheet.storageAction(HomeUiText.setupBackToSetup) { primaryDialog?.dismiss() }
        return sheet.show().also { primaryDialog = it }
    }

    private fun taskPanel(sheet: LunetSheet, task: StorageUiTask): StorageUiTaskPanel? {
        if (!replace(sheet)) { task.close(); return null }
        return StorageUiTaskPanel(activity, task, sheet).also { panel = it }
    }

    private fun gone() = activity.isFinishing || activity.isDestroyed

    internal companion object {
        val TITLE get() = HomeUiText.settingsStorage
        private const val LOCK_WAIT_MS = 800L
        private val WALKER = Executors.newSingleThreadExecutor { r -> Thread(r, "lunet-storage") }

        fun sessionLive() = LinuxSessionService.currentHandle() != 0L

        private fun shareDir(context: Context) = DiagnosticShareProvider.shareDirectory(context)
        private fun guestTmp(context: Context) = File(context.cacheDir, "guest-tmp")
        private fun artDirs(context: Context) = listOf(File(context.cacheDir, "steam-covers"), File(context.cacheDir, "steam-trailers"))

        private fun cacheCleanup(context: Context) = StorageCleanup(listOf(shareDir(context), guestTmp(context)))
        /** Art is re-downloaded on demand; only entries being written this minute are skipped. */
        private fun artCleanup(context: Context) = StorageCleanup(artDirs(context), activeWindowMs = 60_000)

        /** Only prepared packages and their leftovers; anything else in the directory stays. */
        private val notPackage: (File) -> Boolean = { file ->
            !DiagnosticPackage.FILE_NAME.matches(file.name) && !(file.name.startsWith(".") && file.name.endsWith(".zip.tmp"))
        }

        /** Component thread. */
        private fun clean(context: Context, chosen: Set<CleanupItem>): CleanupResult {
            var result = CleanupResult()
            if (CleanupItem.UnusedComponents in chosen) result += CleanupResult(freedBytes = ComponentManager.collectGarbage(context), deleted = 1)
            val cache = cacheCleanup(context)
            if (CleanupItem.SharePackages in chosen) result += cache.clearChildren(shareDir(context), notPackage)
            if (CleanupItem.SessionTemp in chosen) result += cache.clearChildren(guestTmp(context))
            if (CleanupItem.ArtCache in chosen) artDirs(context).forEach { result += artCleanup(context).clearChildren(it) }
            return result
        }

        /** Walker thread. [usage] is the component store's own per-area count (null: unavailable). */
        private fun measure(context: Context, usage: org.json.JSONObject?, desktop: DesktopInstallState): Snapshot {
            val files = context.filesDir
            val external = runCatching { context.getExternalFilesDir(null) }.getOrNull()
            val gameNames = listOf("games", "epic", "steam")
            val games = gameNames.sumOf { diskUsage(File(files, it)) } +
                (external?.let { dir -> gameNames.sumOf { diskUsage(File(dir, it)) } } ?: 0L) +
                StorageVolumes.siblingFilesDirs(external).sumOf { dir -> gameNames.sumOf { diskUsage(File(dir, it)) } }
            val componentsRoot = ComponentManager.root(context)
            val desktopRoot = OfflineDesktop.directory(context)
            val components = usage?.let { it.optLong("payloads") + it.optLong("trees") } ?: diskUsage(componentsRoot)
            val diagnostics = diskUsage(File(context.noBackupFilesDir, "diagnostics")) + diskUsage(File(context.noBackupFilesDir, "session-logs"))
            val other = files.listFiles().orEmpty().filter { it.name !in gameNames && it != componentsRoot && it != desktopRoot }.sumOf(::diskUsage)
            val stat = runCatching { StatFs(files.absolutePath) }.getOrNull()
            val cache = cacheCleanup(context)
            val sizes = mapOf(
                CleanupItem.UnusedComponents to null,
                CleanupItem.SharePackages to cache.measure(shareDir(context), notPackage),
                CleanupItem.SessionTemp to cache.measure(guestTmp(context)),
                CleanupItem.ArtCache to artDirs(context).sumOf { artCleanup(context).measure(it) },
                CleanupItem.DesktopBreakpoint to (desktop as? DesktopInstallState.NotInstalled)?.downloadedBytes?.takeIf { it > 0 },
            )
            val offered = CleanupItem.entries.filter { it != CleanupItem.DesktopBreakpoint || DiagnosticDesktopInstall.hasBreakpoint(desktop) }
            return Snapshot(
                areas = listOf(
                    StorageArea.Games to games,
                    StorageArea.Prefixes to (usage?.optLong("prefixes") ?: 0L),
                    StorageArea.Components to components + diskUsage(desktopRoot),
                    StorageArea.Downloads to (usage?.optLong("downloads") ?: 0L),
                    StorageArea.Caches to diskUsage(context.cacheDir),
                    StorageArea.Diagnostics to diagnostics,
                    StorageArea.Other to other,
                ),
                freeBytes = stat?.availableBytes ?: 0L,
                totalBytes = stat?.totalBytes ?: 0L,
                sizes = sizes,
                offered = offered,
            )
        }
    }
}
