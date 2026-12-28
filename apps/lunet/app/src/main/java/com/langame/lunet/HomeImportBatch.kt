package com.langame.lunet

import android.app.Activity
import android.view.View
import android.view.ViewGroup

/**
 * The home tab's side of [LocalBatchImport]: a picked folder that holds several games is first
 * shown as a list to confirm (「导入」 has the gamepad focus, 「取消」 and Back import nothing), then
 * copied game by game with 「正在导入 第 i/N 个 · 42%」 in the import strip, and reported like any
 * other import ([ImportReport]).
 */
internal object HomeImportBatch {
    /** Content of the confirm sheet: [confirm] comes first and is focused; the list below scrolls. */
    data class Confirm(val title: String, val body: String, val confirm: String, val cancel: String,
        val listLabel: String, val games: List<String>)

    fun confirm(games: List<String>): Confirm = Confirm(
        title = uiQuantity(R.plurals.home_batch_confirm, games.size, games.size),
        body = HomeUiText.importBatchBody,
        confirm = HomeUiText.importBatchConfirm,
        cancel = HomeUiText.importBatchCancel,
        listLabel = HomeUiText.importBatchListLabel,
        games = games,
    )

    /** 「正在导入 第 2/5 个 · 42%」; without a byte total 「正在导入 第 2/5 个」. [index] counts from 0. */
    fun progress(index: Int, count: Int, copied: Long, total: Long): String {
        val n = count.coerceAtLeast(1)
        val i = (index + 1).coerceIn(1, n)
        val head = uiText(R.string.home_import_batch_index, i, n)
        return if (total <= 0L) head else head + " · " + (copied.coerceIn(0L, total) * 100 / total) + "%"
    }

    /** More game folders than one pick may take ([LocalBatchImport.MAX_GAMES]). */
    fun tooMany(count: Int): ImportMessage = ImportMessage(HomeUiText.importFailedTitle,
        listOf(uiText(R.string.home_import_batch_too_many, count, LocalBatchImport.MAX_GAMES)),
        recovery = ImportRecovery.ChooseFolder)

    /**
     * The note before an import when the chosen install volume ([chosen], developer switch
     * [enabled]) is not among the mounted [mounted] ids, so the import falls back to the phone's
     * storage ([StorageVolumes.fellBack]); null otherwise.
     */
    fun fellBackNote(enabled: Boolean, chosen: String?, mounted: List<String>): String? =
        if (enabled && chosen != null && chosen != StorageVolumes.PRIMARY && chosen !in mounted) HomeUiText.importTargetFellBack else null

    /** The confirm sheet; [start] runs only on 「导入」. */
    fun show(activity: Activity, games: List<String>, start: () -> Unit) {
        val c = confirm(games)
        val sheet = LunetSheet(activity, c.title).text(c.body)
            .action(c.confirm, selected = true) { start() }
            .action(c.cancel) { }
            .section(uiText(R.string.label_detail, c.listLabel, games.size))
        games.forEach { sheet.view(LunetStyle.text(activity, "· $it", 13f).apply {
            maxLines = 2; setPadding(0, activity.dp(4), 0, activity.dp(4))
        }) }
        val dialog = sheet.show()
        // A dialog focuses its first focusable (the close icon); the player lands on 「导入」 instead.
        dialog.window?.decorView?.post { dialog.window?.decorView?.let { focusLabel(it, c.confirm)?.requestFocus() } }
    }

    private fun focusLabel(view: View, label: String): View? {
        if (view.isFocusable && view.contentDescription == label) return view
        if (view is ViewGroup) for (i in 0 until view.childCount) focusLabel(view.getChildAt(i), label)?.let { return it }
        return null
    }
}
