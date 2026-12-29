package com.langame.lunet

import android.app.Activity
import android.app.Dialog
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.Intent
import android.graphics.Typeface
import android.view.KeyEvent
import android.view.View
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import java.io.File
import java.time.ZoneId

/** Gamepad and keyboard keys that page a long preview: +1 down, -1 up, null for any other key. */
internal object DiagnosticPreviewKeys {
    fun step(keyCode: Int): Int? = when (keyCode) {
        KeyEvent.KEYCODE_DPAD_DOWN, KeyEvent.KEYCODE_PAGE_DOWN, KeyEvent.KEYCODE_BUTTON_R1 -> 1
        KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_PAGE_UP, KeyEvent.KEYCODE_BUTTON_L1 -> -1
        else -> null
    }
}

/**
 * Local diagnostics: privacy statement, recent problems with their triage ([DiagnosticTriage]),
 * the desktop installer's state, one-shot enhanced diagnostics, archived Linux session logs and
 * local reports with redacted preview, user-initiated share or save of a redacted ZIP with the
 * log categories the user picks, deletion, keep-counts and cleanup. Nothing here uploads; sharing
 * goes through the system sheet.
 */
internal class DiagnosticScreen(
    private val activity: Activity,
    private val availability: () -> String = LunetDiagnostics::availability,
) : AutoCloseable {
    @Volatile private var closed = false
    private var current: Dialog? = null
    private var include: Set<String> = DiagnosticPackage.ALL_CATEGORIES
    private val app = activity.applicationContext

    private class Overview(val local: LocalDiagnosticReports, history: LunetDiagnostics.SessionHistory?, val exit: Pair<Long, Triage>?) {
        val sessions = history?.logs.orEmpty()
        val steam = history?.steam
    }

    private enum class Source { Exit, Session, Desktop, Report }

    private class Problem(val source: Source, val label: String, val triage: Triage, val repair: RepairContext = RepairContext())

    fun show() {
        if (closed) return
        progress(HomeUiText.diagnostics, uiText(R.string.diag_loading_reports))
        EnhancedDiagnostics.observe(app)?.let(EnhancedDiagnosticsText::finished)?.let {
            Toast.makeText(activity, it, Toast.LENGTH_LONG).show()
        }
        LunetDiagnostics.listReports(DiagnosticKeep.reports(app)) { result ->
            if (closed) return@listReports
            result.fold({ local ->
                LunetDiagnostics.sessionHistory(app) { history ->
                    LunetDiagnostics.lastExit(app) { exit ->
                        if (!closed) showList(Overview(local, history.getOrNull(), exit.getOrNull()))
                    }
                }
            }) { failure ->
                failed(HomeUiText.diagnostics, uiText(R.string.diag_reports_failed, LunetDiagnostics.reason(failure)), retry = ::show,
                    clearable = true)
            }
        }
    }

    /**
     * Straight to a new diagnostic package and its share / save choices, for the 「导出诊断」 entry
     * on failure sheets ([FailureHelp]); 「返回问题与诊断」 from there opens [show].
     */
    fun exportNow() {
        if (closed) return
        createPackage(null)
    }

    private fun showList(overview: Overview) {
        val zone = ZoneId.systemDefault()
        val local = overview.local
        val desktopInstall = ComponentDesktopInstall(activity)
        val desktop = DiagnosticDesktopInstall.summarize(desktopInstall.state())
        val sheet = LunetSheet(activity, HomeUiText.diagnostics)
            .text(DiagnosticReportText.PRIVACY)
            .text(availability())
            .action(uiText(R.string.diag_gpu_check), description = uiText(R.string.diag_gpu_check_hint)) { showGpuCounters() }
        val problems = problems(overview, desktop, zone)
        if (problems.isNotEmpty()) {
            sheet.section(uiText(R.string.diag_recent_issues))
            problems.forEach { problem ->
                sheet.text("${problem.label} · ${problem.triage.kind.label}\n${problem.triage.reason}")
                SteamRefetchPolicy.message(problem.repair.steamNoPicture)?.let(sheet::text)
                if (SelfRepairPlan.ladder(problem.triage, problem.repair).isNotEmpty()) {
                    sheet.action(SelfRepairScreen.TITLE, description = uiText(R.string.diag_repair_hint)) {
                        SelfRepairScreen(activity).show(problem.triage, problem.repair)
                    }
                }
                when (val action = problem.triage.action) {
                    TriageAction.ShareLogs -> Unit
                    TriageAction.TrySteamClient -> sheet.text(uiText(R.string.diag_steam_retry))
                    else -> sheet.action(action.label, description = actionDescription(action, problem.source)) {
                        perform(action, problem.source, desktopInstall)
                    }
                }
            }
            sheet.action(TriageAction.ShareLogs.label, description = uiText(R.string.diag_share_hint), icon = R.drawable.ic_info) {
                createPackage(desktop)
            }
        }
        overview.steam?.let { record ->
            val details = listOfNotNull(
                record.bytesPerSecond?.let { SteamBootstrap.formatSpeed(it).ifEmpty { "0 B/s" } },
                record.sources?.let { uiText(R.string.steam_record_sources, it) },
                if (record.timeouts > 0) uiText(R.string.steam_record_timeouts, record.timeouts) else null,
            )
            sheet.section(uiText(R.string.steam_record_title, record.at)).text(details.joinToString(" · "))
            if (record.sources == 0 || record.timeouts > 0) sheet.text(uiText(R.string.steam_record_hint))
        }
        sheet.section(uiText(R.string.diag_desktop_install)).text(desktop.status)
            .action(uiText(R.string.diag_create_package), description = uiText(R.string.diag_create_hint), icon = R.drawable.ic_info) {
                createPackage(desktop)
            }
        val enhanced = EnhancedDiagnostics.state(app)
        sheet.section(EnhancedDiagnosticsText.title)
            .text(EnhancedDiagnosticsText.cost + "\n" + EnhancedDiagnosticsText.status(enhanced, StorageScreen.sessionLive()))
        if (enhanced is EnhancedState.Off) {
            sheet.action(uiText(R.string.diag_enable_once), description = uiText(R.string.diag_enable_once_hint)) {
                EnhancedDiagnostics.arm(app)
                show()
            }
        } else {
            sheet.action(uiText(R.string.diag_enhanced_disable), description = uiText(R.string.diag_enhanced_keep)) {
                EnhancedDiagnostics.disarm(app)
                show()
            }
        }
        val sessionKeep = DiagnosticKeep.sessions(app)
        sheet.section(DiagnosticReportText.sessionSection(overview.sessions.size, sessionKeep))
        if (overview.sessions.isEmpty()) {
            sheet.text(uiText(R.string.diag_no_sessions))
        } else {
            overview.sessions.forEach { log ->
                sheet.action(DiagnosticReportText.sessionTitle(log.reason), description = DiagnosticReportText.sessionDescription(log, zone)) {
                    openSession(log)
                }
            }
        }
        val reportKeep = DiagnosticKeep.reports(app, local.maxReports)
        sheet.section(DiagnosticReportText.section(local.reports.size, reportKeep))
        if (local.reports.isEmpty()) {
            sheet.text(uiText(R.string.diag_no_reports))
        } else {
            local.reports.forEach { report ->
                sheet.action(DiagnosticReportText.title(report.category),
                    description = DiagnosticReportText.description(report, zone)) { openReport(report, desktop) }
            }
        }
        sheet.text(DiagnosticReportText.keepLine(reportKeep, sessionKeep, local.retentionDays))
            .action(uiText(R.string.diag_adjust_limits), description = uiText(R.string.diag_adjust_limits_hint)) { chooseKeep(local.maxReports) }
        if (local.reports.isNotEmpty() || overview.sessions.isNotEmpty()) {
            sheet.action(uiText(R.string.diag_clear_all), description = uiText(R.string.diag_clear_all_hint, local.reports.size, overview.sessions.size),
                destructive = true) { confirmClear(local.reports.size, overview.sessions.size) }
        }
        sheet.section(GuestLanguageText.TITLE)
            .text(GuestLanguageText.actual(GuestLocaleResult.read(app), zone))
            .action(GuestLanguageText.TITLE, description = GuestLanguageText.choice(GuestLanguage.stored(app), GuestLanguage.systemLocale(app)),
                icon = R.drawable.ic_settings) { chooseGuestLanguage() }
        sheet.section(uiText(R.string.diag_repair_settings))
            .action(WineLayerText.TITLE, description = uiText(R.string.diag_wine_hint), icon = R.drawable.ic_settings) {
                WineLayerScreen(activity).show()
            }
            .action(HomeUiText.devResetSettings, description = HomeUiText.devResetSettingsDescription, icon = R.drawable.ic_settings) {
                SettingsResetScreen(activity).show()
            }
        sheet.action(StorageScreen.TITLE, description = uiText(R.string.diag_storage_hint), icon = R.drawable.ic_settings) {
                StorageScreen(activity).show()
            }
            .action(uiText(R.string.diag_recover), description = uiText(R.string.diag_recover_hint)) {
                LunetDiagnostics.recover()
                show()
            }
            .action(HomeUiText.openSourceLicenses, description = HomeUiText.openSourceLicensesDesc) {
                activity.startActivity(Intent(activity, LicensesActivity::class.java))
            }
        present(sheet)
    }

    /** Newest problem of each source, at most one per source; a recorded crash report is not repeated after its exit. */
    private fun problems(overview: Overview, desktop: DesktopInstallSummary, zone: ZoneId): List<Problem> {
        val result = mutableListOf<Problem>()
        overview.exit?.let { (at, triage) -> result += Problem(Source.Exit, uiText(R.string.diag_app_exit_time, DiagnosticReportText.time(at, zone)), triage) }
        overview.sessions.firstOrNull()?.let { log ->
            DiagnosticTriage.sessionEnd(log.reason)?.let {
                val repair = RepairContext(
                    profile = SelfRepairScreen.profileOf(log.kind),
                    steamNoPicture = SteamRefetchPolicy.consecutive(overview.sessions),
                    canRefetchSteam = activity is MainActivity,
                )
                result += Problem(Source.Session, uiText(R.string.diag_linux_session_time, DiagnosticReportText.time(log.endedAtMs, zone)), it, repair)
            }
        }
        desktop.triage?.takeIf { it.kind != TriageKind.Paused }?.let { result += Problem(Source.Desktop, uiText(R.string.diag_desktop_install), it) }
        if (overview.exit == null) {
            overview.local.reports.firstOrNull()?.let { report ->
                DiagnosticTriage.reportCategory(report.category)?.let {
                    result += Problem(Source.Report, uiText(R.string.diag_report_time, DiagnosticReportText.time(report.createdAtUnixMs, zone)), it)
                }
            }
        }
        return result
    }

    private fun actionDescription(action: TriageAction, source: Source) = when (action) {
        TriageAction.Retry -> if (source == Source.Desktop) uiText(R.string.diag_resume_install) else uiText(R.string.diag_retry_hint)
        TriageAction.OpenComponents -> uiText(R.string.diag_install_missing)
        TriageAction.OpenStorage -> uiText(R.string.diag_cleanup_hint)
        else -> ""
    }

    private fun perform(action: TriageAction, source: Source, desktop: DesktopInstall) {
        when (action) {
            TriageAction.Retry -> if (source == Source.Desktop) {
                desktop.start()
                Toast.makeText(activity, uiText(R.string.diag_desktop_resumed), Toast.LENGTH_LONG).show()
            } else {
                current?.dismiss()
                current = null
                Toast.makeText(activity, uiText(R.string.diag_launch_again), Toast.LENGTH_SHORT).show()
            }
            TriageAction.OpenComponents -> ComponentsSheet.show(activity)
            TriageAction.OpenStorage -> StorageScreen(activity).show()
            TriageAction.ShareLogs, TriageAction.TrySteamClient -> Unit
        }
    }

    private fun createPackage(desktop: DesktopInstallSummary?) {
        progress(uiText(R.string.diag_create_package), uiText(R.string.diag_collecting))
        LunetDiagnostics.createPackage(activity, desktop) { result ->
            if (closed) return@createPackage
            result.fold({ openReport(it, desktop) }) { failure ->
                failed(uiText(R.string.diag_create_package), uiText(R.string.diag_create_failed, LunetDiagnostics.reason(failure)), retry = { createPackage(desktop) })
            }
        }
    }

    private fun openReport(report: LocalDiagnosticReport, desktop: DesktopInstallSummary?) {
        progress(DiagnosticReportText.title(report.category), uiText(R.string.diag_reading_report))
        LunetDiagnostics.readReport(report.id) { result ->
            if (closed) return@readReport
            result.fold({ body -> showReport(report, body) }) { failure ->
                failed(DiagnosticReportText.title(report.category),
                    uiText(R.string.diag_read_report_failed, LunetDiagnostics.reason(failure)), retry = { openReport(report, desktop) })
            }
        }
    }

    private fun showReport(report: LocalDiagnosticReport, body: String) {
        val sheet = LunetSheet(activity, DiagnosticReportText.title(report.category))
            .text("${DiagnosticReportText.description(report, ZoneId.systemDefault())}\n" +
                uiText(R.string.diag_preview_privacy))
        DiagnosticTriage.reportCategory(report.category)?.let { sheet.text(uiText(R.string.diag_reason, it.kind.label, it.reason)) }
        present(sheet
            .action(uiText(R.string.diag_share_package), description = uiText(R.string.diag_share_package_hint)) { chooseContents(report, body, save = false) }
            .action(uiText(R.string.diag_save_file_only), description = uiText(R.string.diag_save_file_hint)) { chooseContents(report, body, save = true) }
            .action(uiText(R.string.diag_delete_report_action), destructive = true) { confirmDelete(report, body) }
            .action(uiText(R.string.diag_back)) { show() }
            .section(uiText(R.string.diag_preview))
            .view(preview(DiagnosticReportText.preview(body))))
    }

    private fun chooseContents(report: LocalDiagnosticReport, body: String, save: Boolean) {
        val sheet = LunetSheet(activity, uiText(R.string.diag_select_contents))
            .text(uiText(R.string.diag_select_hint))
        for (category in DiagnosticPackage.LOG_CATEGORIES + DiagnosticPackage.LINUX_SESSIONS) {
            val on = category in include
            sheet.action(DiagnosticPackage.categoryLabel(category), selected = on, description = categoryDescription(category)) {
                include = if (on) include - category else include + category
                chooseContents(report, body, save)
            }
        }
        present(sheet
            .action(if (save) uiText(R.string.diag_save_file) else uiText(R.string.diag_share), description = uiText(R.string.diag_archive_hint)) { deliver(report, body, save) }
            .action(uiText(R.string.action_back)) { showReport(report, body) })
    }

    private fun categoryDescription(category: String) = when (category) {
        "application" -> uiText(R.string.diag_app_logs_hint)
        "startup" -> uiText(R.string.diag_startup_logs_hint)
        "crash" -> uiText(R.string.diag_crash_logs_hint)
        DiagnosticPackage.LINUX_SESSIONS -> uiText(R.string.diag_linux_logs_hint)
        else -> ""
    }

    private fun deliver(report: LocalDiagnosticReport, body: String, save: Boolean) {
        progress(if (save) uiText(R.string.diag_save_file) else uiText(R.string.diag_share_package), uiText(R.string.diag_packaging))
        LunetDiagnostics.preparePackage(activity, report, include) { result ->
            if (closed) return@preparePackage
            result.fold({ file ->
                val started = if (save) save(file) else share(file)
                if (started) showReport(report, body)
            }) { failure ->
                failed(uiText(R.string.diag_package), uiText(R.string.diag_archive_failed, LunetDiagnostics.reason(failure)),
                    retry = { deliver(report, body, save) })
            }
        }
    }

    private fun openSession(log: SessionLog) {
        progress(DiagnosticReportText.sessionTitle(log.reason), uiText(R.string.diag_reading_session))
        LunetDiagnostics.readSessionLog(app, log.id) { result ->
            if (closed) return@readSessionLog
            result.fold({ files -> showSession(log, files) }) { failure ->
                failed(uiText(R.string.diag_linux_logs), uiText(R.string.diag_read_session_failed, LunetDiagnostics.reason(failure)), retry = { openSession(log) })
            }
        }
    }

    private fun showSession(log: SessionLog, files: List<Pair<String, String>>) {
        val text = files.joinToString("\n") { (name, body) -> "== $name ==\n$body" }.ifEmpty { uiText(R.string.diag_session_empty) }
        val sheet = LunetSheet(activity, uiText(R.string.diag_linux_logs))
            .text(DiagnosticReportText.sessionDescription(log, ZoneId.systemDefault()))
        val triage = DiagnosticTriage.sessionEnd(log.reason)
        sheet.text(if (triage == null) uiText(R.string.diag_session_normal) else uiText(R.string.diag_reason, triage.kind.label, triage.reason))
        present(sheet
            .action(uiText(R.string.diag_share_this_session), description = uiText(R.string.diag_share_session_hint)) { deliverSession(log, files, save = false) }
            .action(uiText(R.string.diag_save_file_only), description = uiText(R.string.diag_save_session_hint)) { deliverSession(log, files, save = true) }
            .action(uiText(R.string.diag_delete_session_action), destructive = true) { confirmDeleteSession(log, files) }
            .action(uiText(R.string.diag_back)) { show() }
            .section(uiText(R.string.diag_preview))
            .view(preview(DiagnosticReportText.preview(text))))
    }

    private fun deliverSession(log: SessionLog, files: List<Pair<String, String>>, save: Boolean) {
        progress(if (save) uiText(R.string.diag_save_file) else uiText(R.string.diag_share_session), uiText(R.string.diag_packaging))
        LunetDiagnostics.prepareSessionPackage(activity, log) { result ->
            if (closed) return@prepareSessionPackage
            result.fold({ file ->
                val started = if (save) save(file) else share(file)
                if (started) showSession(log, files)
            }) { failure ->
                failed(uiText(R.string.diag_session_log), uiText(R.string.diag_archive_failed, LunetDiagnostics.reason(failure)), retry = { deliverSession(log, files, save) })
            }
        }
    }

    private fun share(file: File): Boolean {
        val uri = DiagnosticShareProvider.uri(activity, file)
        val send = Intent(Intent.ACTION_SEND).setType(DiagnosticPackage.MIME_TYPE)
            .putExtra(Intent.EXTRA_STREAM, uri).putExtra(Intent.EXTRA_SUBJECT, uiText(R.string.diag_package_name, file.name))
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        send.clipData = ClipData.newRawUri(file.name, uri)
        return try {
            activity.startActivity(Intent.createChooser(send, uiText(R.string.diag_share_package)))
            true
        } catch (_: ActivityNotFoundException) {
            file.delete()
            failed(uiText(R.string.diag_share_package), uiText(R.string.diag_no_share_target))
            false
        }
    }

    private fun save(file: File): Boolean {
        activity.startActivity(Intent(activity, DiagnosticExportActivity::class.java)
            .putExtra(DiagnosticExportActivity.EXTRA_FILE, file.name))
        return true
    }

    private fun confirmDelete(report: LocalDiagnosticReport, body: String) {
        present(LunetSheet(activity, uiText(R.string.diag_delete_report_prompt))
            .text(ActionEffect(uiText(R.string.diag_this_report), uiText(R.string.diag_keep_other_reports), uiText(R.string.diag_permanent)).lines())
            .action(uiText(R.string.action_delete), destructive = true) {
                progress(uiText(R.string.diag_delete_report), uiText(R.string.diag_deleting))
                LunetDiagnostics.deleteReport(report.id) { result ->
                    if (closed) return@deleteReport
                    result.fold({ show() }) { failure ->
                        failed(uiText(R.string.diag_delete_report), uiText(R.string.diag_delete_failed, LunetDiagnostics.reason(failure)))
                    }
                }
            }
            .action(uiText(R.string.action_cancel)) { showReport(report, body) })
    }

    private fun confirmDeleteSession(log: SessionLog, files: List<Pair<String, String>>) {
        present(LunetSheet(activity, uiText(R.string.diag_delete_session_prompt))
            .text(ActionEffect(uiText(R.string.diag_this_session), uiText(R.string.diag_keep_other_sessions), uiText(R.string.diag_permanent)).lines())
            .action(uiText(R.string.action_delete), destructive = true) {
                LunetDiagnostics.deleteSessionLog(app, log.id) { result ->
                    if (closed) return@deleteSessionLog
                    result.fold({ show() }) { failure -> failed(uiText(R.string.diag_delete_session), uiText(R.string.diag_delete_failed, LunetDiagnostics.reason(failure))) }
                }
            }
            .action(uiText(R.string.action_cancel)) { showSession(log, files) })
    }

    /** 「跟随系统」 plus [GuestLanguage.OPTIONS]; the choice applies from the next session start. */
    private fun chooseGuestLanguage() {
        val stored = GuestLanguage.stored(app)
        val sheet = LunetSheet(activity, GuestLanguageText.TITLE)
            .text(GuestLanguageText.NEXT_SESSION)
            .text(GuestLanguageText.SCOPE)
            .action(GuestLanguageText.FOLLOW_SYSTEM, selected = stored == null,
                description = uiText(R.string.diag_system_language, GuestLanguage.systemLocale(app).toLanguageTag())) {
                GuestLanguage.set(app, null)
                chooseGuestLanguage()
            }
        GuestLanguage.OPTIONS.forEach { option ->
            sheet.action(option.label, selected = stored == option.tag, description = option.tag) {
                GuestLanguage.set(app, option.tag)
                chooseGuestLanguage()
            }
        }
        present(sheet.action(uiText(R.string.diag_back)) { show() })
    }

    private fun chooseKeep(maxReports: Int) {
        val reports = DiagnosticKeep.reports(app, maxReports)
        val sessions = DiagnosticKeep.sessions(app)
        val sheet = LunetSheet(activity, uiText(R.string.diag_retention_limits))
            .text(uiText(R.string.diag_retention_warning))
            .section(uiText(R.string.diag_diagnostic_reports))
        DiagnosticKeep.REPORT_CHOICES.filter { it <= maxReports }.forEach { keep ->
            sheet.action(uiQuantity(R.plurals.diag_keep_count, keep, keep), selected = keep == reports) { applyKeep(keep, sessions) }
        }
        sheet.section(uiText(R.string.diag_linux_logs))
        DiagnosticSessionLogs.KEEP_CHOICES.forEach { keep ->
            sheet.action(uiQuantity(R.plurals.diag_keep_count, keep, keep), selected = keep == sessions) { applyKeep(reports, keep) }
        }
        present(sheet.action(uiText(R.string.diag_back)) { show() })
    }

    private fun applyKeep(reports: Int, sessions: Int) {
        DiagnosticKeep.set(app, reports, sessions)
        progress(uiText(R.string.diag_retention_limits), uiText(R.string.diag_applying))
        LunetDiagnostics.applyKeep(app) { result ->
            if (closed) return@applyKeep
            result.fold({ show() }) { failure -> failed(uiText(R.string.diag_retention_limits), uiText(R.string.diag_apply_failed, LunetDiagnostics.reason(failure)), retry = { applyKeep(reports, sessions) }) }
        }
    }

    /** [reports] / [sessions] are unknown (null) when the list itself could not be read. */
    private fun confirmClear(reports: Int?, sessions: Int?) {
        val what = if (reports == null || sessions == null) uiText(R.string.diag_all_local)
        else uiText(R.string.diag_local_counts, reports, sessions)
        present(LunetSheet(activity, uiText(R.string.diag_clear_prompt))
            .text(ActionEffect(what, uiText(R.string.diag_keep_data), uiText(R.string.diag_permanent)).lines())
            .action(uiText(R.string.diag_clear_confirm), destructive = true) { clear() }
            .action(uiText(R.string.action_cancel)) { show() })
    }

    private fun clear() {
        progress(uiText(R.string.diag_clear_records), uiText(R.string.diag_clearing))
        LunetDiagnostics.clearLocal(activity) { result ->
            if (closed) return@clearLocal
            result.fold({ (reports, sessions) ->
                Toast.makeText(activity, if (reports + sessions > 0) uiText(R.string.diag_cleared, reports, sessions) else uiText(R.string.diag_nothing_to_clear),
                    Toast.LENGTH_SHORT).show()
                show()
            }) { failure -> failed(uiText(R.string.diag_clear_records), uiText(R.string.diag_clear_failed, LunetDiagnostics.reason(failure)), retry = ::clear) }
        }
    }

    /** Long text that a gamepad can page through: focusable, D-pad / L1 / R1 scroll the sheet. */
    private fun preview(text: String): TextView = LunetStyle.text(activity, text, 11f, LunetStyle.secondary).apply {
        typeface = Typeface.MONOSPACE
        setTextIsSelectable(true)
        isFocusable = true
        setPadding(activity.dp(8), activity.dp(8), activity.dp(8), activity.dp(16))
        setOnFocusChangeListener { view, focused -> view.background = if (focused) LunetStyle.shape(activity, LunetStyle.panel, 8) else null }
        setOnKeyListener { view, keyCode, event ->
            val step = DiagnosticPreviewKeys.step(keyCode) ?: return@setOnKeyListener false
            val scroll = generateSequence(view.parent) { it.parent }.filterIsInstance<ScrollView>().firstOrNull()
                ?: return@setOnKeyListener false
            // At the top, up leaves the preview for the actions above it.
            if (step < 0 && scroll.scrollY <= view.top) return@setOnKeyListener false
            if (event.action == KeyEvent.ACTION_DOWN) {
                scroll.smoothScrollBy(0, step * (scroll.height * 4 / 5).coerceAtLeast(activity.dp(48)))
            }
            true
        }
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_YES
    }

    /** Sample for a bounded time even if the player switches away from the dialog. */
    fun showGpuCounters() {
        if (closed || activity.isFinishing || activity.isDestroyed) return
        val sampler = PerfSampler(activity, { 0L }) { null to null }.apply { needsGpu = true }
        val value = LunetStyle.text(activity, uiText(R.string.diag_gpu_sampling), 18f)
        val detail = LunetStyle.text(activity, "", 14f)
        val handler = android.os.Handler(activity.mainLooper)
        var peak = 0.0
        var attempts = 0
        val update: (PerfSampler.Reading) -> Unit = { sample ->
            attempts++
            val r = sample.hud()
            when {
                r.gpuPercent != null -> {
                    value.text = uiText(R.string.diag_gpu_usage, r.gpuPercent)
                    detail.text = if (r.gpuActiveMcyPerSec != null) uiText(R.string.diag_gpu_active_ratio) else uiText(R.string.diag_gpu_system)
                }
                r.gpuActiveMcyPerSec != null -> {
                    peak = maxOf(peak, r.gpuActiveMcyPerSec)
                    value.text = uiText(R.string.diag_gpu_rate, r.gpuActiveMcyPerSec)
                    val estimate = r.gpuEstimatedPercent?.let {
                        uiText(R.string.diag_gpu_estimate,
                            it, maxOf(peak, ArmGpuScale.MIN_REFERENCE_MCY), ArmGpuScale.MIN_REFERENCE_MCY)
                    } ?: uiText(R.string.diag_gpu_no_total)
                    detail.text = uiText(R.string.diag_gpu_peak, peak, estimate)
                }
                attempts >= 2 -> {
                    value.text = if (r.gpuLoadRestricted) uiText(R.string.diag_gpu_restricted) else uiText(R.string.diag_gpu_no_data)
                    detail.text = uiText(R.string.diag_gpu_no_data_hint)
                }
            }
        }
        val end = Runnable {
            sampler.unlisten(update)
            if (attempts == 0) value.text = uiText(R.string.diag_gpu_timeout)
            detail.append(uiText(R.string.diag_gpu_complete))
        }
        val sheet = LunetSheet(activity, uiText(R.string.diag_gpu_check), compact = true)
            .view(value).view(detail)
            .text(uiText(R.string.diag_gpu_duration))
            .onClosing { handler.removeCallbacks(end); sampler.unlisten(update) }
        present(sheet)
        sampler.listen(update)
        handler.postDelayed(end, 8_000)
    }

    private fun progress(title: String, message: String) = present(LunetSheet(activity, title).text(message))

    private fun failed(title: String, message: String, retry: (() -> Unit)? = null, clearable: Boolean = false) {
        val sheet = LunetSheet(activity, title).text(message)
        if (retry != null) sheet.action(uiText(R.string.action_retry)) { retry() }
        if (clearable) sheet.action(uiText(R.string.diag_clear_all), description = uiText(R.string.diag_clear_hint), destructive = true) {
            confirmClear(null, null)
        }
        if (!clearable) sheet.action(uiText(R.string.diag_back)) { show() }
        present(sheet)
    }

    private fun present(sheet: LunetSheet) {
        if (closed || activity.isFinishing || activity.isDestroyed) return
        current?.dismiss()
        current = sheet.show()
    }

    override fun close() {
        closed = true
        current?.dismiss()
        current = null
        LunetDiagnostics.sweepShareDirectory(app)
    }
}
