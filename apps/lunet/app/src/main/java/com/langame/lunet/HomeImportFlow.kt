package com.langame.lunet

import android.app.Activity
import android.content.Context
import android.net.Uri
import android.os.Handler
import android.view.View
import kotlin.concurrent.withLock

internal class HomeImportFlow(
    private val activity: Activity,
    private val owner: View,
    private val main: Handler,
    private val launchTitle: (TitleRow) -> Unit,
    private val titleActions: HomeTitleActions,
    private val rescan: (TitleSource) -> Unit,
) {
    fun pick(kind: TitleSource) {
        if (HomeImportJobs.running != null) return busy(kind)
        if (!HomeImportPickerFragment.pick(activity, kind)) {
            LunetSheet(activity, HomeUiText.importFailedTitle, compact = true).text(HomeUiText.pickerUnavailable).show()
        }
    }

    private fun busy(kind: TitleSource) {
        present(HomeImport.busy(kind))
    }

    /** Ask before falling back to phone storage when the selected SD card is unavailable. */
    fun start(kind: TitleSource, uri: Uri) {
        val store = StorageLocationStore(activity)
        val note = runCatching {
            HomeImportBatch.fellBackNote(store.enabled(), store.chosen(), StorageVolumes.list(activity).map { it.id })
        }.getOrNull() ?: return runImport(kind, uri)
        LunetSheet(activity, HomeUiText.importTargetFellBackTitle).text(note)
            .action(HomeUiText.importTargetContinue) { runImport(kind, uri) }
            .action(HomeUiText.importBatchCancel) {}.show()
    }

    private fun runImport(kind: TitleSource, uri: Uri) {
        if (kind == TitleSource.Local) planImport(uri) else copyImport(kind, uri)
    }

    private fun copyImport(kind: TitleSource, uri: Uri, batch: List<ImportNode>? = null) {
        val initial = batch?.takeIf { it.size > 1 }?.let { HomeImportBatch.progress(0, it.size, 0, 0) } ?: HomeUiText.importing
        val cancel = HomeImportJobs.start(kind, initial) ?: return busy(kind)
        copyOnWorker(activity.applicationContext, main, kind, uri, batch, cancel)
    }

    /** Plan local folders before copying so a collection always gets its confirmation. */
    private fun planImport(uri: Uri) {
        if (HomeImportJobs.running != null) return busy(TitleSource.Local)
        val context = activity.applicationContext
        Thread({
            val plan = runCatching {
                val root = LocalGameImporter(context).node(uri)
                root to LocalBatchImport.plan(root)
            }
            main.post {
                if (!owner.isAttachedToWindow) return@post
                val (root, selection) = plan.getOrElse { error ->
                    val failure = LocalGameImportResult.Failed(TitleSource.Local, null,
                        ImportFailureReason.SourceUnreadable, error.message ?: error.javaClass.simpleName)
                    present(ImportReport(TitleSource.Local, listOf(failure)))
                    return@post
                }
                when (selection) {
                    is LocalBatchImport.Plan.Collection -> {
                        HomeImportBatch.show(activity, selection.games.map { it.name }) {
                            copyImport(TitleSource.Local, uri, batch = selection.games)
                        }
                    }
                    is LocalBatchImport.Plan.TooMany -> showMessage(TitleSource.Local, HomeImportBatch.tooMany(selection.count))
                    LocalBatchImport.Plan.Single -> copyImport(TitleSource.Local, uri, listOf(root))
                }
            }
        }, "lunet-import-plan").start()
    }

    fun present(report: ImportReport) {
        when (val decision = HomeImport.decide(report)) {
            is ImportDecision.Start -> launchTitle(decision.row)
            is ImportDecision.Blocked -> titleActions.showBlocked(decision.row, decision.title)
            is ImportDecision.Show -> showMessage(report.source, decision.message, decision.start)
        }
    }

    private fun showMessage(source: TitleSource, message: ImportMessage, start: TitleRow? = null) {
        val sheet = LunetSheet(activity, message.title, compact = true)
        message.lines.forEach { sheet.text(it) }
        if (start != null) sheet.action(HomeUiText.startGame, icon = R.drawable.ic_play) { launchTitle(start) }
        when (message.recovery) {
            ImportRecovery.ChooseFolder -> sheet.action(uiText(R.string.files_reselect), icon = R.drawable.ic_folder) { pick(source) }
            ImportRecovery.Storage -> sheet.action(HomeUiText.settingsStorage, icon = R.drawable.ic_folder) { StorageScreen(activity).show() }
            ImportRecovery.Rescan -> sheet.action(HomeUiText.titleRescan, icon = R.drawable.ic_rescan) { rescan(source) }
            ImportRecovery.Diagnostics -> sheet.exportDiagnostics(activity)
            null -> Unit
        }
        message.detail?.let { sheet.errorDetails(it) }
        sheet.show()
    }
}

// The copy can outlive its Activity. Only the process relay knows the current UI.
private fun copyOnWorker(
    app: Context,
    main: Handler,
    kind: TitleSource,
    uri: Uri,
    batch: List<ImportNode>?,
    cancel: ImportCancel,
) {
    Thread({
        var lastIndex = 0
        var lastPercent = -1L
        fun publish(index: Int, count: Int, copied: Long, total: Long) {
            val percent = if (total > 0) copied.coerceIn(0L, total) * 100 / total else -1L
            if (index == lastIndex && percent == lastPercent) return
            lastIndex = index
            lastPercent = percent
            val text = if (count == 1) HomeUiFormat.importProgress(copied, total)
                else HomeImportBatch.progress(index, count, copied, total)
            main.post { HomeImportJobs.progress(kind, text) }
        }

        val report = try {
            HomeImportSweep.lock.withLock {
                HomeImportJob(app).run(kind, uri, batch, ::publish) { cancel.requested }
            }
        } catch (e: Exception) {
            ImportReport(kind, emptyList(), failure = HomeImport.unexpected(e.message ?: e.javaClass.simpleName))
        }
        main.post { HomeImportJobs.finish(report) }
    }, "lunet-import").start()
}
