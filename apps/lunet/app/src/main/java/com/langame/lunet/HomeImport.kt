package com.langame.lunet

import java.io.File
import java.util.concurrent.atomic.AtomicBoolean

internal enum class ImportRecovery { ChooseFolder, Storage, Rescan, Diagnostics }

internal data class ImportMessage(
    val title: String,
    val lines: List<String>,
    val detail: String? = null,
    val recovery: ImportRecovery? = null,
)

/**
 * What one tap on 「导入」 produced: the importer results, the ids not imported because the
 * internal `filesDir` library already has them, and the rescan done after anything landed.
 */
internal data class ImportReport(
    val source: TitleSource,
    val results: List<LocalGameImportResult>,
    val shadowed: List<String> = emptyList(),
    val scan: TitleScan? = null,
    /** Set when the import never reached the importer (unreadable source, unexpected error). */
    val failure: ImportMessage? = null,
    /** The player asked to cancel; the importer stopped at its next check and removed the unfinished copy. */
    val cancelled: Boolean = false,
)

/** What the home tab does with an [ImportReport]. */
internal sealed interface ImportDecision {
    /** Use the same runtime preparation and launch path as a library selection. */
    data class Start(val row: TitleRow) : ImportDecision

    /** The same recovery actions are available immediately after import and from the library. */
    data class Blocked(val row: TitleRow, val title: String) : ImportDecision

    /** Explain the outcome; [start] offers to start a listed, startable row from the sheet. */
    data class Show(val message: ImportMessage, val start: TitleRow? = null) : ImportDecision
}

/**
 * The 「另一页正在导入」 strip: shown on a page without the import buttons while [HomeImportJobs]
 * runs (or cancels) an import; its action opens [target], where the progress and 「取消导入」 are.
 */
internal data class ImportNotice(val target: HomeSource, val title: String, val detail: String, val cancelling: Boolean)

/** Where a focused view sits on the home: header (tabs, settings), the import strip, the page content. */
internal enum class FocusArea { Header, Notice, Content, Other }

internal enum class FocusDir { Up, Down, Left, Right, Other }

/** What a D-pad move does around the import strip; [Native] keeps the platform's own search. */
internal enum class NoticeHop { Native, Notice, Tab, Return, Stay }

/** Where focus goes when it leaves the strip downwards or the strip disappears under it. */
internal enum class NoticeExit { Previous, Default, Tab }

/** Text and behaviour of a 本机 / Epic import button while some import may run. */
internal data class ImportButtonState(val text: String, val enabled: Boolean, val opens: HomeSource?)

/** Where focus lands after the strip opens the import page. */
internal enum class ImportNoticeFocus { Cancel, Progress }

internal object HomeImport {
    private val TitleSource.homeSource: HomeSource
        get() = when (this) {
            TitleSource.Epic -> HomeSource.Epic
            TitleSource.Gog -> HomeSource.Gog
            TitleSource.Local -> HomeSource.Local
        }

    /** Local, Epic and GOG already show progress next to their library actions. */
    fun notice(page: HomeSource, importing: TitleSource?, text: String?, cancelling: Boolean): ImportNotice? {
        if (importing == null || page == HomeSource.Local || page == HomeSource.Epic || page == HomeSource.Gog) return null
        val title = sourceLabel(importing)
        val detail = if (cancelling) HomeUiText.importCancelling else text?.takeIf { it.isNotBlank() } ?: HomeUiText.importing
        return ImportNotice(importing.homeSource, title, detail, cancelling)
    }

    /**
     * The startup leftover sweep runs once per process and never while this process imports
     * (that import's own staging is not a leftover).
     */
    fun shouldSweep(running: TitleSource?, alreadySwept: Boolean): Boolean = running == null && !alreadySwept

    /** One short line when the sweep removed [cleaned] leftover staging folders; nothing otherwise. */
    fun leftoverNote(cleaned: Int?): String? = if (cleaned != null && cleaned > 0) HomeUiText.importLeftoverCleaned else null

    /** 「本机游戏正在导入」 / 「Epic 游戏正在导入」, the same source label everywhere. */
    fun sourceLabel(importing: TitleSource): String = when (importing) {
        TitleSource.Epic -> HomeUiText.importNoticeEpic
        TitleSource.Gog -> uiText(R.string.files_import_gog)
        TitleSource.Local -> HomeUiText.importNoticeLocal
    }

    /** While importing, [ImportButtonState.text] labels the progress row. Other sources can open that job. */
    fun importButton(kind: TitleSource, importing: TitleSource?, text: String?, cancelling: Boolean): ImportButtonState {
        if (importing == null) {
            return ImportButtonState(
                when (kind) {
                    TitleSource.Local -> HomeUiText.importLocal
                    TitleSource.Epic -> HomeUiText.importEpic
                    TitleSource.Gog -> HomeUiText.importGog
                },
                true,
                null,
            )
        }
        if (importing == kind) return ImportButtonState(text?.takeIf { it.isNotBlank() } ?: HomeUiText.importing, false, null)
        val label = sourceLabel(importing)
        val shown = if (cancelling) "$label · ${HomeUiText.importCancelling}" else {
            val rest = text.orEmpty().removePrefix(HomeUiText.importingPrefix).trim()
            if (rest.isEmpty() || rest.startsWith("…")) "$label…" else "$label $rest"
        }
        return ImportButtonState(shown, true, importing.homeSource)
    }

    /**
     * D-pad around the strip (shown under the header on Steam / 串流). It is a stop between the
     * header and the page, never the default focus: ↓ from the header or ↑ off the top of the page
     * lands on it; from it ↑ goes to the current tab, ↓ back where focus came from, ← / → stay.
     * Moves inside the page (resume, hero, rows, grid) keep the native search.
     */
    fun noticeHop(from: FocusArea, dir: FocusDir, noticeShown: Boolean, nativeTo: FocusArea): NoticeHop {
        if (!noticeShown) return NoticeHop.Native
        return when (from) {
            FocusArea.Notice -> when (dir) {
                FocusDir.Up -> NoticeHop.Tab
                FocusDir.Down -> NoticeHop.Return
                FocusDir.Left, FocusDir.Right -> NoticeHop.Stay
                FocusDir.Other -> NoticeHop.Native
            }
            FocusArea.Header -> if (dir == FocusDir.Down && nativeTo != FocusArea.Header) NoticeHop.Notice else NoticeHop.Native
            FocusArea.Content -> if (dir == FocusDir.Up && nativeTo != FocusArea.Content) NoticeHop.Notice else NoticeHop.Native
            FocusArea.Other -> NoticeHop.Native
        }
    }

    /** The view focus came from if still on screen, else the page's default, else the current tab. */
    fun noticeExit(previousShown: Boolean, defaultShown: Boolean): NoticeExit = when {
        previousShown -> NoticeExit.Previous
        defaultShown -> NoticeExit.Default
        else -> NoticeExit.Tab
    }

    /** Keep focus on the progress text once cancellation disables the action. */
    fun noticeFocus(cancelling: Boolean): ImportNoticeFocus =
        if (cancelling) ImportNoticeFocus.Progress else ImportNoticeFocus.Cancel

    /** Internal copies are listed first and hide imports of the same title. */
    fun internalDir(source: TitleSource, filesDir: File): File = filesDir.resolve(source.libraryName)

    /** A Local id whose internal copy would hide an external import of the same id. */
    fun localShadowed(id: String, internalDir: File): Boolean = File(internalDir, id).exists()

    /** AppNames of the internal Epic library (`Manifests/` of [internalDir]); unreadable manifests are skipped. */
    fun epicInternalIds(internalDir: File, appName: (String) -> String?): Set<String> {
        val files = File(internalDir, LocalGameImports.EPIC_MANIFESTS).listFiles().orEmpty()
        return files.filter { it.isFile && it.name.endsWith(".item", ignoreCase = true) }
            .mapNotNull { f -> runCatching { appName(f.readText().trimStart('\uFEFF')) }.getOrNull() }
            .filter { it.isNotBlank() }.toSet()
    }

    /** Splits the AppNames found in the picked folder into importable ones and internally shadowed ones. */
    fun splitEpic(found: List<String>, internalIds: Set<String>): Pair<List<String>, List<String>> =
        found.distinct().partition { it !in internalIds }

    fun busy(source: TitleSource): ImportReport = ImportReport(source, listOf(
        LocalGameImportResult.Failed(source, null, ImportFailureReason.Busy, ""),
    ))

    fun failure(result: LocalGameImportResult.Failed): ImportMessage {
        val reason = result.reason
        if (reason == ImportFailureReason.Busy) {
            return ImportMessage(HomeUiText.importBusyTitle, listOf(HomeUiText.importBusy))
        }
        if (reason == ImportFailureReason.Io && result.detail == LocalGameImports.TARGET_UNAVAILABLE) {
            return ImportMessage(HomeUiText.importFailedTitle, listOf(HomeUiText.importStorageUnavailable),
                recovery = ImportRecovery.Storage)
        }
        val lines = mutableListOf(reasonLabel(reason))
        result.id?.let { lines += HomeUiText.importGameLabel + it }
        val detail = result.detail.takeIf { it.isNotBlank() }
        if (reason == ImportFailureReason.NoSpace && detail != null) lines += detail
        val recovery = when (reason) {
            ImportFailureReason.NoSpace -> ImportRecovery.Storage
            ImportFailureReason.Io -> ImportRecovery.Diagnostics
            ImportFailureReason.Cancelled -> null
            else -> ImportRecovery.ChooseFolder
        }
        return ImportMessage(HomeUiText.importFailedTitle, lines, detail.takeUnless { reason == ImportFailureReason.NoSpace }, recovery)
    }

    fun unexpected(detail: String?): ImportMessage = ImportMessage(HomeUiText.importFailedTitle,
        listOf(HomeUiText.importUnexpected), detail?.takeIf { it.isNotBlank() }, ImportRecovery.Diagnostics)

    fun reasonLabel(reason: ImportFailureReason): String = when (reason) {
        ImportFailureReason.InvalidId -> HomeUiText.importInvalidId
        ImportFailureReason.SourceUnreadable -> HomeUiText.importSourceUnreadable
        ImportFailureReason.UnsafeEntry -> HomeUiText.importUnsafeEntry
        ImportFailureReason.EmptySource -> HomeUiText.importEmptySource
        ImportFailureReason.TooManyEntries -> HomeUiText.importTooManyEntries
        ImportFailureReason.NoSpace -> HomeUiText.importNoSpace
        ImportFailureReason.TargetOccupied -> HomeUiText.importTargetOccupied
        ImportFailureReason.ManifestInvalid -> HomeUiText.importManifestInvalid
        ImportFailureReason.InstallIncomplete -> HomeUiText.importInstallIncomplete
        ImportFailureReason.InstallDirMissing -> HomeUiText.importInstallDirMissing
        ImportFailureReason.Busy -> HomeUiText.importBusy
        ImportFailureReason.Cancelled -> HomeUiText.importCancelled
        ImportFailureReason.Io -> HomeUiText.importIo
    }

    /** Only a single, startable game from the rescan can proceed to launch. */
    fun decide(report: ImportReport): ImportDecision {
        // Cancelled: explain, never start (not even a title that finished before the cancel).
        if (report.cancelled) return ImportDecision.Show(cancelled(report))
        report.failure?.let { return ImportDecision.Show(it) }
        val results = report.results
        if (results.isEmpty()) {
            return ImportDecision.Show(
                if (report.shadowed.isNotEmpty()) ImportMessage(HomeUiText.importAlreadyTitle,
                    listOf(HomeUiText.importInternalBody, HomeUiText.importGameLabel + report.shadowed.joinToString(uiText(R.string.name_separator))))
                else ImportMessage(HomeUiText.importFailedTitle, listOf(HomeUiText.importNothingFound),
                    recovery = ImportRecovery.ChooseFolder))
        }
        if (results.size == 1 && report.shadowed.isEmpty()) {
            return when (val only = results[0]) {
                is LocalGameImportResult.Failed -> ImportDecision.Show(failure(only))
                is LocalGameImportResult.Imported -> single(only.title, report.scan, already = false)
                is LocalGameImportResult.AlreadyImported -> single(only.title, report.scan, already = true)
            }
        }
        return ImportDecision.Show(summary(report))
    }

    /** The rescan row of [title] (same id in the same directory), if listed. */
    fun rowOf(title: DirectTitle, scan: TitleScan?): TitleRow? = scan?.rows?.firstOrNull {
        it.id == title.id && it.source == title.source && it.libraryDir.absolutePath == title.libraryDir.absolutePath
    }

    private fun single(title: DirectTitle, scan: TitleScan?, already: Boolean): ImportDecision {
        val heading = if (already) HomeUiText.importAlreadyTitle else HomeUiText.importDoneTitle
        val row = rowOf(title, scan) ?: return ImportDecision.Show(ImportMessage(heading,
            listOf(HomeUiText.importNotListed, HomeUiText.importGameLabel + title.id), scan?.failure, ImportRecovery.Rescan))
        if (!HomeTitles.canLaunch(row)) return ImportDecision.Blocked(row, heading)
        if (already) {
            return ImportDecision.Show(ImportMessage(HomeUiText.importAlreadyTitle, listOf(HomeUiText.importAlreadyBody, row.title)), start = row)
        }
        return ImportDecision.Start(row)
    }

    private fun summary(report: ImportReport): ImportMessage {
        val imported = report.results.count { it is LocalGameImportResult.Imported }
        val already = report.results.count { it is LocalGameImportResult.AlreadyImported }
        val failed = report.results.count { it is LocalGameImportResult.Failed }
        val lines = mutableListOf(HomeUiFormat.importSummary(imported, already + report.shadowed.size, failed))
        val details = mutableListOf<String>()
        report.scan?.failure?.let(details::add)
        var recovery = if (details.isNotEmpty()) ImportRecovery.Rescan else null
        for (result in report.results) {
            lines += when (result) {
                is LocalGameImportResult.Imported -> line(result.title, report.scan)
                is LocalGameImportResult.AlreadyImported -> line(result.title, report.scan)
                is LocalGameImportResult.Failed -> {
                    val message = failure(result)
                    val name = result.id ?: HomeUiText.importUnknownGame
                    message.detail?.let { details += uiText(R.string.label_value, name, it) }
                    if (recovery == null || message.recovery == ImportRecovery.Storage) recovery = message.recovery
                    val reason = message.lines.filterNot { it.startsWith(HomeUiText.importGameLabel) }.joinToString(" ")
                    uiText(R.string.label_value, name, reason)
                }
            }
        }
        if (report.shadowed.isNotEmpty()) {
            lines += uiText(R.string.label_value, report.shadowed.joinToString(uiText(R.string.name_separator)),
                HomeUiText.importInternalShort)
        }
        val title = if (imported + already == 0 && failed > 0) HomeUiText.importFailedTitle else HomeUiText.importDoneTitle
        return ImportMessage(title, lines, details.joinToString("\n").ifBlank { null }, recovery)
    }

    /**
     * After a cancel. The importer copies into a staging folder and only moves a finished title
     * into the library, so what is left are whole titles that landed before the cancel (Epic
     * imports title by title); they stay and are listed.
     */
    fun cancelled(report: ImportReport): ImportMessage {
        val landed = report.results.mapNotNull {
            when (it) {
                is LocalGameImportResult.Imported -> it.title
                is LocalGameImportResult.AlreadyImported -> it.title
                is LocalGameImportResult.Failed -> null
            }
        }
        val stopped = report.results.isEmpty() || report.results.any {
            it is LocalGameImportResult.Failed && it.reason == ImportFailureReason.Cancelled
        }
        val lines = mutableListOf(if (stopped) HomeUiText.importCancelledBody else HomeUiText.importCancelTooLate)
        if (landed.isNotEmpty()) {
            lines += HomeUiText.importCancelKept
            landed.forEach { lines += line(it, report.scan) }
        }
        return ImportMessage(HomeUiText.importCancelledTitle, lines)
    }

    private fun line(title: DirectTitle, scan: TitleScan?): String {
        val row = rowOf(title, scan) ?: return uiText(R.string.label_value, title.id, HomeUiText.importNotListed)
        return uiText(R.string.label_value, row.title, HomeTitles.status(row))
    }
}

/** A folder picked for an import of [source]. */
internal data class ImportPick<T>(val source: TitleSource, val folder: T)

/** Pure rules of the folder picker fragment, kept off Android types. */
internal object HomeImportPickerState {
    fun encode(source: TitleSource): String = source.id

    fun source(encoded: String?): TitleSource? = TitleSource.fromId(encoded)

    /** Open the picker only the first time; a fragment restored after recreation waits for the result. */
    fun shouldLaunch(launchedBefore: Boolean): Boolean = !launchedBefore

    /** A pick to import, or null when the player backed out or the source was lost. */
    fun <T> picked(source: TitleSource?, folder: T?): ImportPick<T>? =
        if (source == null || folder == null) null else ImportPick(source, folder)
}

/**
 * Hands a picked folder to the current home view. A pick that arrives while no view is attached
 * (activity being recreated: results are delivered before the new view attaches) is kept and
 * given to the next view that registers. Main thread only.
 */
internal class ImportPickRelay<T> {
    private var owner: Any? = null
    private var receiver: ((ImportPick<T>) -> Unit)? = null
    private var pending: ImportPick<T>? = null

    fun register(owner: Any, receiver: (ImportPick<T>) -> Unit) {
        this.owner = owner
        this.receiver = receiver
        pending?.let { pick ->
            pending = null
            receiver(pick)
        }
    }

    /** Only the registered [owner] can unregister (an old view detaching late does not drop the new one). */
    fun unregister(owner: Any) {
        if (this.owner !== owner) return
        this.owner = null
        receiver = null
    }

    fun deliver(pick: ImportPick<T>) {
        val target = receiver
        if (target != null) target(pick) else pending = pick
    }

    fun hasPending(): Boolean = pending != null
}

/** Cancel flag of one import, set on the main thread and read by the import thread at its checks. */
internal class ImportCancel {
    private val flag = AtomicBoolean(false)

    fun request() = flag.set(true)

    val requested: Boolean get() = flag.get()
}

/** Receives the running import's progress and its result. */
internal interface ImportJobListener {
    /** [cancelling] once the player asked to cancel and the copy has not stopped yet. */
    fun onProgress(source: TitleSource, text: String, cancelling: Boolean)

    fun onFinished(result: ImportReport)
}

/**
 * The one import of the process, outliving the home view that started it: the copy keeps running
 * when the activity is recreated, the view attached now gets the current progress when it
 * registers, and the result goes to the registered view or, when none is attached, waits for the
 * next one. Main thread only; the worker posts [progress] / [finish].
 */
internal class ImportJobRelay {
    var running: TitleSource? = null
        private set
    private var cancel: ImportCancel? = null
    val cancelling: Boolean get() = cancel?.requested == true
    var text: String? = null
        private set
    private var pending: ImportReport? = null
    private var owner: Any? = null
    private var listener: ImportJobListener? = null

    /** The new job's cancel flag for the import thread; null (nothing changes) while another import runs or cancels. */
    fun start(source: TitleSource, initialText: String): ImportCancel? {
        if (running != null) return null
        val token = ImportCancel()
        running = source
        cancel = token
        text = initialText
        listener?.onProgress(source, initialText, false)
        return token
    }

    fun progress(source: TitleSource, text: String) {
        if (running != source || cancelling) return
        this.text = text
        listener?.onProgress(source, text, false)
    }

    /**
     * Asks the running import to stop at its next check (cooperative: the thread is not killed).
     * The job stays running until its result comes through [finish]. False when nothing runs or a
     * cancel is already pending.
     */
    fun requestCancel(cancellingText: String): Boolean {
        val source = running ?: return false
        if (cancelling) return false
        cancel?.request()
        text = cancellingText
        listener?.onProgress(source, cancellingText, true)
        return true
    }

    /** Ends the job; the result goes to the registered listener, else waits for the next one. */
    fun finish(result: ImportReport) {
        // Cancel may arrive after the worker has posted its result. Keep the copy but never auto-launch it.
        val report = if (cancelling && !result.cancelled) result.copy(cancelled = true) else result
        running = null
        cancel = null
        text = null
        deliver(report)
    }

    /** Routes a finished [result] again (a view that left the window before handling it); the job state is untouched. */
    fun deliver(result: ImportReport) {
        val target = listener
        if (target != null) target.onFinished(result) else pending = result
    }

    fun register(owner: Any, listener: ImportJobListener) {
        this.owner = owner
        this.listener = listener
        running?.let { listener.onProgress(it, text.orEmpty(), cancelling) }
        pending?.let { result ->
            pending = null
            listener.onFinished(result)
        }
    }

    /** Only the registered [owner] can unregister (an old view detaching late keeps the new one). */
    fun unregister(owner: Any) {
        if (this.owner !== owner) return
        this.owner = null
        listener = null
    }

    fun hasPending(): Boolean = pending != null
}
