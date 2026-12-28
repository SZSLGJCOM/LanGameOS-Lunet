package com.langame.lunet

import android.app.Activity
import android.os.Handler

internal class HomeTitleActions(
    private val activity: Activity,
    private val main: Handler,
    private val localCovers: LocalCoverStore,
    private val rescan: (TitleSource) -> Unit,
    private val refresh: (TitleSource) -> Unit,
) {
    private val titleEdits = TitleEditStore(activity)

    fun edited(scan: TitleScan): TitleScan = TitleEditRules.apply(scan, titleEdits.all())

    fun showOptions(row: TitleRow) {
        val sheet = LunetSheet(activity, row.title)
        if (row.source == TitleSource.Local && HomeTitles.canLaunch(row)) {
            sheet.action(LocalExePick.TITLE, description = row.exe.orEmpty()) { pickProgram(row) }
        }
        for (entry in HomeTitleOptions.entries(GameShortcuts.enabled(activity))) when (entry) {
            HomeTitleOptions.Entry.Rename -> sheet.action(HomeUiText.titleRename, description = HomeUiText.titleRenameDesc) { askTitleName(row) }
            HomeTitleOptions.Entry.Cover -> sheet.action(HomeUiText.titleCover, description = HomeUiText.titleCoverDesc) { chooseTitleCover(row) }
            HomeTitleOptions.Entry.AddToHomeScreen ->
                sheet.action(HomeUiText.addToHomeScreen, description = HomeUiText.addToHomeScreenDesc) { addTitleShortcut(row) }
        }
        sheet.show()
    }

    private fun askTitleName(row: TitleRow) {
        val input = LunetStyle.input(activity, HomeUiText.titleRenameHint).apply {
            filters = arrayOf(android.text.InputFilter.LengthFilter(TitleEditRules.MAX_NAME * 2))
            setText(row.title)
            setSelection(text.length)
        }
        showLunetEditor(activity, HomeUiText.titleRename, input) {
            val saved = titleEdits.setName(row, input.text.toString())
            if (saved) rescan(row.source) else input.error = HomeUiText.titleEditFailed
            saved
        }
    }

    private fun chooseTitleCover(row: TitleRow) {
        localCovers.choices(row) { images ->
            if (activity.isFinishing || activity.isDestroyed) return@choices
            val current = titleEdits.get(row)?.cover
            val sheet = LunetSheet(activity, HomeUiText.titleCover)
            sheet.action(HomeUiText.titleCoverAuto, selected = current == null, description = HomeUiText.titleCoverAutoDesc) { setTitleCover(row, null) }
            if (images.isEmpty()) sheet.text(HomeUiText.titleCoverNone)
            // File name only; repeated names get their folder (HomeTitleOptions.coverLabels).
            val labels = HomeTitleOptions.coverLabels(images.map { it.path })
            images.forEachIndexed { i, image -> sheet.action(labels[i], selected = image.path == current) { setTitleCover(row, image.path) } }
            sheet.show()
        }
    }

    private fun setTitleCover(row: TitleRow, path: String?) {
        if (!titleEdits.setCover(row, path)) return titleEditFailed()
        refresh(row.source)
    }

    private fun titleEditFailed() {
        LunetSheet(activity, HomeUiText.titleEditFailedTitle).text(HomeUiText.titleEditFailed).show()
    }

    private fun addTitleShortcut(row: TitleRow) {
        localCovers.load(row) { cover, _ ->
            if (activity.isFinishing || activity.isDestroyed) return@load
            val message = when (GameShortcuts.pin(activity, row, cover)) {
                GameShortcuts.Pin.Requested -> return@load // the launcher asks the player to confirm
                GameShortcuts.Pin.Unsupported -> HomeUiText.shortcutUnsupported
                GameShortcuts.Pin.Failed -> HomeUiText.shortcutFailed
            }
            LunetSheet(activity, HomeUiText.addToHomeScreen).text(message).show()
        }
    }

    fun showBlocked(row: TitleRow, title: String = HomeUiText.titleBlockedTitle) {
        val help = FailureHelp.forTitle(row.error)
        val sheet = LunetSheet(activity, title, compact = true)
            .text(row.title + " · " + help.label)
            .text(help.advice)
        if (LocalExePick.offersChoice(row)) {
            sheet.action(LocalExePick.TITLE, icon = R.drawable.ic_folder) { pickProgram(row) }
        }
        when (help.action) {
            FailureHelp.Action.Rescan -> sheet.action(HomeUiText.titleRescan, icon = R.drawable.ic_rescan) { rescan(row.source) }
            FailureHelp.Action.Updates -> sheet.action(uiText(R.string.update_check), icon = R.drawable.ic_download) { LunetUpdates.show(activity) }
            FailureHelp.Action.Diagnostics -> sheet.exportDiagnostics(activity)
            null -> Unit
        }
        row.detail?.takeIf { it.isNotBlank() }?.let { sheet.errorDetails(it) }
        sheet.show()
    }

    fun pickProgram(row: TitleRow) {
        ComponentManager.submit({ LocalExePick.candidates(row.libraryDir, row.id) }) { result ->
            main.post {
                if (activity.isFinishing || activity.isDestroyed) return@post
                val sheet = LunetSheet(activity, LocalExePick.TITLE)
                val choices = result.getOrElse {
                    sheet.failure(uiText(R.string.library_folder_error), it)
                        .action(uiText(R.string.library_choose_again)) { pickProgram(row) }.show()
                    return@post
                }
                if (choices.isEmpty()) sheet.text(LocalExePick.NONE_FOUND)
                choices.forEach { rel ->
                    sheet.action(rel, selected = rel == row.exe) { applyLocalExeChoice(row, rel) }
                }
                sheet.show()
            }
        }
    }

    private fun applyLocalExeChoice(row: TitleRow, rel: String) {
        ComponentManager.submit({ ComponentManager.setLocalExe(activity, row.directTitle(), rel) }) { result ->
            main.post {
                if (activity.isFinishing || activity.isDestroyed) return@post
                result.fold(
                    onSuccess = { rescan(row.source) },
                    onFailure = {
                        LunetSheet(activity, uiText(R.string.library_program_failed))
                            .failure(uiText(R.string.library_check_program), it)
                            .action(uiText(R.string.library_choose_again)) { pickProgram(row) }
                            .show()
                    },
                )
            }
        }
    }
}

internal fun LunetSheet.exportDiagnostics(activity: Activity) {
    action(HomeUiText.exportDiagnostics, description = HomeUiText.exportDiagnosticsDesc) { DiagnosticScreen(activity).exportNow() }
}
