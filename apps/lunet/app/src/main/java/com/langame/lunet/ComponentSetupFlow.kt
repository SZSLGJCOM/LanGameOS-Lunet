package com.langame.lunet

import android.app.Activity
import android.app.Dialog
import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.os.Handler
import android.os.Looper
import android.os.StatFs
import android.os.SystemClock
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import org.json.JSONObject
import java.lang.ref.WeakReference
import java.util.concurrent.atomic.AtomicBoolean

/** One active install. Each entry rechecks its own Rust plan before continuing to a game. */
internal object ComponentSetupFlow {
    private val main = Handler(Looper.getMainLooper())

    /** Install in progress; touched on the main thread only. */
    private var active: Install? = null
    fun installing(): Boolean = active != null

    private data class Target(
        val type: GuestSessionType,
        val game: GameRuntime? = null,
        val tool: SteamProtonTool? = null,
    ) {
        fun plan(status: JSONObject): SetupPlan = when {
            tool != null -> steamToolPlan(status, tool)
            game != null -> GameRuntimeSetup.read(status).plan(game)
            else -> RuntimeProfile.read(status, HomeReadiness.profileName(type)).plan(status.optBoolean("catalogConfigured"))
        }

        fun blocked(blocks: List<SetupBlock>): String = if (game != null) ComponentSetupText.gameBlocked(blocks)
            else ComponentSetupText.blocked(blocks)
    }

    private class Install(val target: Target, val items: List<SetupItem>, val downloadBytes: Long) {
        /** Sum of the items' full sizes: the overall bar counts bytes already on disk as done. */
        val totalBytes = items.sumOf { it.size }
        /** Set by the cancel action; read on the component thread between items. */
        @Volatile var cancelled = false
        var activity: WeakReference<Activity>? = null
        var onReady: (() -> Unit)? = null
        // A transfer may outlive its dialog and be reopened after a language change.
        var step: () -> String = { "" }
        var detail: () -> String = { ComponentSetupText.connecting }
        /** Null while verifying/unpacking (no measurable progress). */
        var percent: Int? = 0
        var view: ProgressView? = null
    }

    private class ProgressView(val dialog: Dialog, val step: TextView, val detail: TextView, val bar: ProgressBar)

    /**
     * Make [type] runnable. [onReady] runs on the main thread once everything is installed (right
     * away when nothing is missing). With [detailsIfNothingToInstall] the full component list
     * opens instead when there is nothing to set up (settings entry).
     */
    fun show(
        activity: Activity,
        type: GuestSessionType = GuestSessionType.STEAM,
        onReady: (() -> Unit)? = null,
        detailsIfNothingToInstall: Boolean = false,
    ) = show(activity, Target(type), onReady, detailsIfNothingToInstall)

    fun prepareGame(activity: Activity, game: GameRuntime, onReady: () -> Unit) =
        show(activity, Target(game.type, game), onReady)

    fun prepareTool(activity: Activity, tool: SteamProtonTool, onReady: () -> Unit) =
        show(activity, Target(GuestSessionType.STEAM, GameRuntime.SteamClient, tool), onReady)

    private fun show(activity: Activity, target: Target, onReady: (() -> Unit)?, detailsIfNothingToInstall: Boolean = false) {
        active?.let { join(activity, it, target, onReady); return }
        val checking = LunetSheet(activity, ComponentSetupText.title).text(ComponentSetupText.checking).show()
        val app = activity.applicationContext
        val dismissed = AtomicBoolean()
        checking.setOnDismissListener { dismissed.set(true) }
        ComponentManager.submit({
            ComponentManager.recover(app)
            var status = ComponentManager.status(app)
            var current = target.plan(status)
            if (target.game != null && current.needsCatalog() && DefaultSetupSource.hasReleaseDescriptor(app)) {
                val config = UpdateSources.config(app)
                if (config != null && UpdateRepository(app, config, dismissed::get).prepareGameCatalog(status)) {
                    status = ComponentManager.status(app)
                    current = target.plan(status)
                }
            }
            val free = freeBytes(app)
            val automatic = target.game != null && current is SetupPlan.Install &&
                current.canStart(free, status.optString("signature") == "verified",
                    app.getSystemService(ConnectivityManager::class.java)?.isActiveNetworkMetered != false)
            Triple(current, free, automatic)
        }) { result ->
            main.post {
                if (!checking.isShowing) return@post
                checking.dismiss()
                if (activity.isFinishing || activity.isDestroyed) return@post
                active?.let { join(activity, it, target, onReady); return@post }
                result.fold(
                    onSuccess = { (plan, free, automatic) ->
                        if (automatic && plan is SetupPlan.Install) {
                            start(activity, target, plan.items, onReady)
                        } else if (plan == SetupPlan.NoCatalog && DefaultSetupSource.autoPreviewAvailable(app)) {
                            ComponentSetupImportFragment.offerDefault(activity, target.type) {
                                show(activity, target, onReady, detailsIfNothingToInstall)
                            }
                        } else decide(activity, target, plan, free, onReady, detailsIfNothingToInstall)
                    },
                    onFailure = { failure(activity, target, onReady, ComponentSetupText.failedTitle, ComponentSetupText.checkFailed(it), SetupOfferCase.RecoverableFailure, it) },
                )
            }
        }
    }

    private fun decide(activity: Activity, target: Target, plan: SetupPlan, free: Long, onReady: (() -> Unit)?, details: Boolean) {
        when (plan) {
            SetupPlan.Ready -> when {
                details -> ComponentsSheet.showDetails(activity)
                onReady != null -> onReady()
                else -> ready(activity, target.type)
            }
            SetupPlan.Unsupported ->
                if (details) ComponentsSheet.showDetails(activity)
                else failure(activity, target, onReady, ComponentSetupText.unavailableTitle, ComponentSetupText.unsupported, SetupOfferCase.Unsupported)
            SetupPlan.NoCatalog -> showNoCatalog(activity, target, onReady, details)
            is SetupPlan.Blocked -> failure(activity, target, onReady, ComponentSetupText.unavailableTitle, target.blocked(plan.blocks), SetupOfferCase.TerminalInstallFailure)
            // Optional components a previous (interrupted) run already started stay in the download.
            is SetupPlan.Install ->
                confirm(activity, target, plan, if (target.game == null) plan.startedOptional else emptySet(), free, onReady)
        }
    }

    /**
     * Sizes before anything is downloaded: each required component and each optional one (tap to
     * add or remove) with its size, the remaining download, the free space needed and what is
     * available. Starting is offered only when the exact download-and-install space is there;
     * when only the estimated unpack is short the user can still choose to start.
     */
    private fun confirm(
        activity: Activity,
        target: Target,
        plan: SetupPlan.Install,
        chosen: Set<String>,
        free: Long,
        onReady: (() -> Unit)?,
        pending: SetupStorageReturn = SetupStorageReturn(plan, chosen),
    ) {
        val items = pending.items
        val space = pending.space(free)
        val resuming = items.any { it.downloaded > 0 }
        val title = when {
            space.installShortfall > 0 -> ComponentSetupText.noSpaceTitle
            resuming -> ComponentSetupText.resumeTitle
            else -> ComponentSetupText.title
        }
        val sheet = LunetSheet(activity, title)
        if (target.game != null) {
            sheet.text(ComponentSetupText.gameOverview(space))
            if (plan.optional.isNotEmpty()) {
                val extra = ComponentSetupText.size(plan.optional.sumOf { it.remaining })
                val included = chosen.isNotEmpty()
                sheet.action(ComponentSetupText.extraSupport(plan.optional), selected = included,
                    description = if (included) uiText(R.string.setup_extra_included, extra) else uiText(R.string.setup_extra_optional, extra)) {
                    val ids = if (included) emptySet() else plan.optional.mapTo(LinkedHashSet()) { it.id }
                    pending.selected(ids)?.let { next ->
                        confirm(activity, target, next.plan, next.chosen, free, onReady, next)
                    }
                }
            }
        } else {
            sheet.text(ComponentSetupText.overview(items, space))
                .section(ComponentSetupText.requiredSection)
                .text(plan.items.joinToString("\n") { ComponentSetupText.itemLine(it) })
        }
        if (target.game == null && plan.optional.isNotEmpty()) {
            sheet.section(ComponentSetupText.optionalSection)
            plan.optional.forEach { item ->
                val on = item.id in chosen
                sheet.action(ComponentSetupText.itemLabel(item), selected = on, description = ComponentSetupText.optionalDesc(item, on)) {
                    pending.selected(if (on) chosen - item.id else chosen + item.id)?.let { next ->
                        confirm(activity, target, next.plan, next.chosen, free, onReady, next)
                    }
                }
            }
        }
        sheet.section(ComponentSetupText.spaceSection).text(ComponentSetupText.space(space))
        when {
            space.installShortfall > 0 -> sheet.text(ComponentSetupText.installShortfall(space))
            space.shortfall > 0 -> sheet.text(ComponentSetupText.unpackShortfall(space))
                .action(ComponentSetupText.startAnyway, description = ComponentSetupText.startAnywayDesc) { pending.confirmInstall { start(activity, target, items, onReady) } }
            resuming -> sheet.action(ComponentSetupText.resume, description = ComponentSetupText.resumeDesc) { pending.confirmInstall { start(activity, target, items, onReady) } }
            else -> sheet.action(ComponentSetupText.start, description = ComponentSetupText.startDesc) { pending.confirmInstall { start(activity, target, items, onReady) } }
        }
        if (space.shortfall > 0) {
            sheet.action(ComponentSetupText.manageStorage, description = ComponentSetupText.manageStorageDesc) {
                // UI-owned API: callback only after root AND all child/cleanup IO have exited.
                if (pending.openStorage()) StorageScreen(activity).showForSetupReturn {
                    if (pending.returnedFromStorage()) recheckSpace(activity, target, pending, onReady)
                }
            }
            sheet.action(ComponentSetupText.recheck, description = ComponentSetupText.recheckDesc) {
                if (pending.recheck()) recheckSpace(activity, target, pending, onReady)
            }
        }
        if (target.game == null) sheet.action(ComponentSetupText.details, description = ComponentSetupText.detailsDesc, icon = R.drawable.ic_settings) {
            ComponentsSheet.showDetails(activity)
        }
        // Ordinary action dismisses before invoking its callback. Defer only Choosing cancellation;
        // selected/recheck/openStorage transition synchronously before this posted close runs.
        sheet.onClosing { main.post { pending.cancelChoosing() } }.show()
    }

    /** Returning from storage must keep the draft and ask before starting anything. */
    private fun recheckSpace(activity: Activity, target: Target, pending: SetupStorageReturn, onReady: (() -> Unit)?) {
        if (activity.isFinishing || activity.isDestroyed) { pending.cancel(); return }
        active?.let { pending.cancel(); attach(activity, it, null); return }
        val checking = LunetSheet(activity, ComponentSetupText.title).text(ComponentSetupText.checkingSpace)
            .onClosing { pending.cancelCheck() }.show()
        val app = activity.applicationContext
        ComponentManager.submit({ target.plan(ComponentManager.status(app)) to freeBytes(app) }) { result ->
            main.post {
                if (!checking.isShowing || activity.isFinishing || activity.isDestroyed) {
                    pending.cancel(); checking.dismiss(); return@post
                }
                active?.let { pending.cancel(); checking.dismiss(); attach(activity, it, null); return@post }
                result.fold(
                    onSuccess = { (current, free) ->
                        val step = pending.route(current, free)
                        checking.dismiss() // route is terminal before synchronous closing hook
                        if (step != null) storageStep(activity, target, step, onReady)
                    },
                    onFailure = { error ->
                        val retry = pending.retryAfterFailure()
                        checking.dismiss()
                        if (retry != null) storageRetry(activity, target, retry, onReady, ComponentSetupText.checkFailed(error))
                    },
                )
            }
        }
    }

    private fun storageStep(activity: Activity, target: Target, step: SetupStorageReturn.Step, onReady: (() -> Unit)?) {
        when (step) {
            is SetupStorageReturn.Step.Install -> confirm(activity, target, step.pending.plan, step.pending.chosen, step.free, onReady, step.pending)
            is SetupStorageReturn.Step.Ready -> ready(activity, target.type, onReady, step)
            is SetupStorageReturn.Step.Blocked -> storageRetry(activity, target, step.pending, onReady, target.blocked(step.blocks))
            is SetupStorageReturn.Step.NoCatalog -> showNoCatalog(activity, target, onReady, details = false, pending = step.pending)
            SetupStorageReturn.Step.Unsupported -> failure(activity, target, onReady,
                ComponentSetupText.unavailableTitle, ComponentSetupText.unsupported, SetupOfferCase.Unsupported)
        }
    }

    private fun storageRetry(activity: Activity, target: Target, pending: SetupStorageReturn, onReady: (() -> Unit)?, message: String) {
        LunetSheet(activity, ComponentSetupText.failedTitle).text(message)
            .action(ComponentSetupText.retry) { if (pending.recheck()) recheckSpace(activity, target, pending, onReady) }
            .onClosing { main.post { pending.cancelChoosing() } }.show()
    }

    private fun start(activity: Activity, target: Target, items: List<SetupItem>, onReady: (() -> Unit)?) {
        active?.let { join(activity, it, target, onReady); return }
        val job = Install(target, items, items.sumOf { it.remaining })
        active = job
        attach(activity, job, onReady)
        val app = activity.applicationContext
        ComponentManager.submit({
            // Space can change between the confirmation and the start; never begin a download that cannot be installed.
            SetupSpace.of(items, freeBytes(app)).let { if (it.installShortfall > 0) throw NotEnoughSpace(it) }
            var finished = 0L
            items.forEachIndexed { index, item ->
                if (job.cancelled) throw DownloadCancelled()
                // Until the first byte arrives the bar shows what is already on disk.
                val before = ComponentSetupText.percent(finished + item.downloaded, job.totalBytes)
                val step = {
                    if (target.game != null) ComponentSetupText.gameStep(index + 1, items.size, item)
                    else ComponentSetupText.step(index + 1, items.size, item)
                }
                update(job, step, { ComponentSetupText.connecting }, before)
                var lastUi = 0L
                ComponentManager.downloadAndInstall(app, item.id, progress = { bytes, total ->
                    val now = SystemClock.uptimeMillis()
                    if (now - lastUi >= 200 || bytes == total) {
                        lastUi = now
                        val done = finished + bytes
                        update(job, null, { ComponentSetupText.progress(bytes, total, done, job.totalBytes, items.size) },
                            ComponentSetupText.percent(done, job.totalBytes))
                    }
                }, installing = { update(job, null, { ComponentSetupText.verifying }, null) },
                    retrying = { notice -> update(job, null, { ComponentSetupText.retrying(notice) }, null, keepPercent = true) })
                finished += item.size
            }
            check(target.plan(ComponentManager.status(app)) == SetupPlan.Ready) { ComponentSetupText.stillIncomplete }
        }) { result -> main.post { finish(job, result) } }
    }

    /** Called from the component thread; state and view change on the main thread. */
    private fun update(job: Install, step: (() -> String)?, detail: () -> String, percent: Int?, keepPercent: Boolean = false) {
        main.post {
            if (step != null) job.step = step
            job.detail = detail
            // A retry wait leaves the bar where it was (measurable or not).
            if (!keepPercent) job.percent = percent
            render(job)
        }
    }

    /** Reuse the running transfer. A request for another entry must recheck its own plan. */
    private fun join(activity: Activity, job: Install, target: Target, onReady: (() -> Unit)?) {
        if (onReady == null || target == job.target) attach(activity, job, onReady)
        else attach(activity, job) { show(activity, target, onReady) }
    }

    private fun attach(activity: Activity, job: Install, onReady: (() -> Unit)?) {
        job.activity = WeakReference(activity)
        if (onReady != null) job.onReady = onReady
        job.view?.dialog?.dismiss()
        val step = LunetStyle.text(activity, "", 15f)
        val detail = LunetStyle.text(activity, "", 13f, LunetStyle.secondary)
        val bar = ProgressBar(activity, null, android.R.attr.progressBarStyleHorizontal).apply { max = 100 }
        val body = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(0, activity.dp(8), 0, activity.dp(8))
            addView(step)
            addView(bar, LinearLayout.LayoutParams(-1, -2).apply { topMargin = activity.dp(12); bottomMargin = activity.dp(8) })
            addView(detail)
        }
        val dialog = LunetSheet(activity, ComponentSetupText.title)
            .text(if (job.target.game == null) ComponentSetupText.summary(job.items.size, job.downloadBytes)
                else uiText(R.string.setup_shared_files))
            .view(body)
            .text(ComponentSetupText.background)
            .action(ComponentSetupText.cancel, description = ComponentSetupText.cancelDesc) {
                job.cancelled = true
                ComponentManager.cancel()
            }
            .show()
        val view = ProgressView(dialog, step, detail, bar)
        job.view = view
        dialog.setOnDismissListener { if (job.view === view) job.view = null }
        render(job)
    }

    private fun render(job: Install) {
        val view = job.view ?: return
        view.step.text = job.step()
        view.detail.text = job.detail()
        val percent = job.percent
        view.bar.isIndeterminate = percent == null
        if (percent != null) view.bar.progress = percent
    }

    private fun finish(job: Install, result: Result<Unit>) {
        if (active === job) active = null
        job.view?.dialog?.dismiss()
        job.view = null
        if (job.cancelled) return
        val activity = job.activity?.get()?.takeUnless { it.isFinishing || it.isDestroyed } ?: return
        result.fold(
            onSuccess = { job.onReady?.invoke() ?: ready(activity, job.target.type) },
            onFailure = { failure(activity, job.target, job.onReady, ComponentSetupText.failedTitle, ComponentSetupText.installFailed(it), SetupOfferCase.forInstall(it), it) },
        )
    }

    private fun ready(activity: Activity, type: GuestSessionType, onReady: (() -> Unit)? = null,
        confirmation: SetupStorageReturn.Step.Ready? = null) {
        val sheet = LunetSheet(activity, ComponentSetupText.readyTitle)
            .text(ComponentSetupText.readyBody(type == GuestSessionType.STEAM))
        // A running session is resumed from the home screen, not replaced from here.
        if (onReady != null) {
            sheet.action(ComponentSetupText.continueReady, icon = R.drawable.ic_play) {
                if (activity.isFinishing || activity.isDestroyed) confirmation?.cancel()
                else if (confirmation != null) confirmation.confirm(onReady) else onReady()
            }
        } else if (type == GuestSessionType.STEAM && LinuxSessionService.currentHandle() == 0L) {
            sheet.action(ComponentSetupText.launchSteam, icon = R.drawable.ic_play) {
                if (activity.isFinishing || activity.isDestroyed) confirmation?.cancel()
                else if (confirmation != null) confirmation.confirm { launch(activity, type) } else launch(activity, type)
            }
        }
        sheet.action(ComponentSetupText.details, description = ComponentSetupText.detailsDesc, icon = R.drawable.ic_settings) {
            ComponentsSheet.showDetails(activity)
        }
        sheet.onClosing { if (confirmation != null) main.post { confirmation.cancel() } }.show()
    }

    private fun launch(activity: Activity, type: GuestSessionType) {
        fun open() {
            try {
                activity.startActivity(Intent(activity, LinuxSessionActivity::class.java).putExtra(LinuxSessionActivity.EXTRA_TYPE, type.code))
            } catch (failure: Exception) {
                showLaunchFailure(activity, failure)
            }
        }
        if (type == GuestSessionType.STEAM) SteamProton.prepareClient(activity, start = ::open) else open()
    }

    private fun showNoCatalog(
        activity: Activity,
        target: Target,
        onReady: (() -> Unit)?,
        details: Boolean,
        pending: SetupStorageReturn? = null,
    ) {
        val imported = {
            if (pending != null) {
                if (pending.catalogPicked()) recheckSpace(activity, target, pending, onReady)
            } else {
                show(activity, target, onReady, details)
            }
        }
        val sheet = LunetSheet(activity, ComponentSetupText.title).text(ComponentSetupText.noCatalog)
        val onCancelled = pending?.let { it::cancelCatalog }
        sheet.setupSources(fetchDefault = {
            if (pending == null || pending.beginCatalogPick()) {
                ComponentSetupImportFragment.offerDefault(activity, target.type, onCancelled, onImported = imported)
            }
        }, pickLocal = {
            if (pending == null || pending.beginCatalogPick()) {
                ComponentSetupImportFragment.pick(activity, target.type, onCancelled, onImported = imported)
            }
        })
        if (pending != null) {
            sheet.action(ComponentSetupText.recheck, description = ComponentSetupText.recheckDesc) {
                if (pending.recheck()) recheckSpace(activity, target, pending, onReady)
            }
            sheet.onClosing { main.post { pending.cancelChoosing() } }
        }
        sheet.show()
    }

    private fun failure(
        activity: Activity,
        target: Target,
        onReady: (() -> Unit)?,
        title: String,
        message: String,
        case: SetupOfferCase,
        cause: Throwable? = null,
    ) {
        val sheet = LunetSheet(activity, title).failure(message, cause)
        sheet.setupFailureActions(case,
            retry = { show(activity, target, onReady) },
            openStream = { LocalFailureStreamEntry.open(activity) },
            details = { ComponentsSheet.showDetails(activity) },
        )
        sheet.show()
    }

    /** Bytes available to the app on the volume that holds the component store. */
    private fun freeBytes(context: Context): Long {
        val root = ComponentManager.root(context).takeIf { it.isDirectory } ?: context.filesDir
        return StatFs(root.absolutePath).availableBytes
    }
}
