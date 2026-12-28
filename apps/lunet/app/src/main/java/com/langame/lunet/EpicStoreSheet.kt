package com.langame.lunet

import android.app.Activity
import android.widget.Toast

/** Runs in the Android home process. Account secrets and online operations stay in the launcher. */
internal class EpicStoreSheet(
    private val activity: Activity,
    private val refresh: () -> Unit,
    private val start: (DirectTitle, String, EpicClientAction) -> Unit,
) {
    private val context = activity.applicationContext

    fun show(scan: TitleScan?, unavailable: (() -> Unit)?) {
        val state = scan?.epic
        val pending = scan?.rows.orEmpty().filter { it.epic?.install?.complete == false }
        fun library(sheet: LunetSheet, openDownloads: (() -> Unit)?) {
            if (pending.isNotEmpty()) {
                sheet.action(uiText(R.string.epic_pending_count, pending.size)) { downloads(pending, 0, openDownloads) }
            }
            sheet.section(uiText(R.string.epic_library_source))
            state?.summary?.let { sheet.text(it) }
            if (state != null && (state.accounts.isNotEmpty() || state.snapshots > 0 || state.selected != null)) {
                sheet.action(uiText(R.string.epic_choose_library), description = uiText(R.string.epic_library_scope)) { choose(state) }
            }
            sheet.action(uiText(R.string.epic_refresh), icon = R.drawable.ic_rescan, description = uiText(R.string.epic_refresh_hint), action = refresh)
            if (activity is MainActivity) sheet.action(uiText(R.string.epic_import_snapshot),
                description = uiText(R.string.epic_snapshot_hint)) { pickSnapshot(activity) }
            sheet.show()
        }

        if (unavailable != null) {
            val sheet = LunetSheet(activity, uiText(R.string.epic_library), compact = true)
                .action(HomeUiText.whyUnavailable, description = uiText(R.string.epic_unsupported_launcher), action = unavailable)
            library(sheet, null)
            return
        }
        val client = EpicStore.client(context)
        fun send(action: EpicClientAction) = start(client, "Epic Games Launcher", action)
        EpicClientSheet.work(activity, uiText(R.string.epic_checking_launcher), task = { EpicClientInfo.read(context, client) }) { info ->
            val sheet = LunetSheet(activity, uiText(R.string.epic_library), compact = true)
            if (info.executable == null) {
                EpicClientSheet.installer(sheet, activity, info, ::send)
                library(sheet, null)
            } else {
                EpicClientSheet.management(sheet, activity, info, ::send)
                library(sheet) { send(EpicClientAction.Library(info)) }
            }
        }
    }

    private fun downloads(rows: List<TitleRow>, start: Int, open: (() -> Unit)?) {
        val end = minOf(start + 12, rows.size)
        val sheet = LunetSheet(activity, uiText(R.string.epic_pending))
        if (open != null) sheet.action(uiText(R.string.epic_open_launcher), description = uiText(R.string.epic_pending_hint), action = open)
        sheet.section(uiText(R.string.epic_local_range, start + 1, end, rows.size))
        for (row in rows.subList(start, end)) {
            val listing = requireNotNull(row.epic)
            val install = requireNotNull(listing.install)
            val version = listOfNotNull(install.previousVersion, install.version).joinToString(" → ")
            sheet.text(row.title + "\n" + listOf(listing.label, version).filter { it.isNotBlank() }.joinToString(" · "))
        }
        if (start > 0) sheet.action(uiText(R.string.epic_previous)) { downloads(rows, start - 12, open) }
        if (end < rows.size) sheet.action(uiText(R.string.epic_next)) { downloads(rows, end, open) }
        sheet.action(uiText(R.string.epic_refresh), action = refresh).show()
    }

    private fun choose(state: EpicStoreState) {
        val sheet = LunetSheet(activity, uiText(R.string.epic_choose_library))
        fun source(key: String, name: String) {
            sheet.action(name, selected = state.selected == key) {
                EpicStore.select(context, key)
                refresh()
            }
        }
        for (account in state.accounts) source(account.key, account.label)
        source(EpicStore.HIDDEN, uiText(R.string.epic_local_only))
        if (state.snapshots > 0) {
            source(EpicStore.SNAPSHOT, uiQuantity(R.plurals.epic_snapshot_count, state.snapshots, state.snapshots))
            sheet.action(uiText(R.string.epic_remove_snapshot), destructive = true) {
                LunetSheet(activity, uiText(R.string.epic_remove_prompt))
                    .text(uiText(R.string.epic_remove_hint))
                    .action(uiText(R.string.action_cancel)) {}
                    .action(uiText(R.string.epic_remove), destructive = true) {
                        save {
                            EpicCatalog.clear(context.noBackupFilesDir)
                            if (state.selected == EpicStore.SNAPSHOT) EpicStore.select(context, EpicStore.HIDDEN)
                        }
                    }.show()
            }
        }
        sheet.show()
    }

    private fun pickSnapshot(owner: MainActivity) {
        owner.pickGameData(null, "*/*") { uri ->
            EpicClientSheet.work(owner, uiText(R.string.epic_checking_snapshot), task = {
                checkNotNull(context.contentResolver.openInputStream(uri)) { uiText(R.string.epic_file_unreadable) }
                    .use(EpicCatalog::importLibrary)
            }) { entries ->
                LunetSheet(owner, uiQuantity(R.plurals.epic_import_prompt, entries.size, entries.size))
                    .text(uiText(R.string.epic_import_scope))
                    .action(uiText(R.string.epic_import_show)) {
                        save {
                            EpicCatalog.save(context.noBackupFilesDir, entries)
                            EpicStore.select(context, EpicStore.SNAPSHOT)
                        }
                    }.action(uiText(R.string.action_cancel)) {}.show()
            }
        }
    }

    private fun save(task: () -> Unit) {
        ComponentManager.submit(task) { result ->
            activity.runOnUiThread {
                if (activity.isFinishing || activity.isDestroyed) return@runOnUiThread
                result.fold({ refresh() }, {
                    Toast.makeText(activity, uiText(R.string.epic_library_save_failed), Toast.LENGTH_LONG).show()
                })
            }
        }
    }

    fun game(row: TitleRow, primary: Boolean) {
        val listing = requireNotNull(row.epic)
        require(!listing.imported)
        val title = row.directTitle()
        fun send(action: EpicClientAction) = start(title, row.title, action)
        EpicClientSheet.work(activity, uiText(R.string.epic_checking_install), task = { EpicClientInfo.read(context, title) }) { info ->
            val sheet = LunetSheet(activity, row.title)
            if (listing.install != info.installation ||
                (listing.install == null && listing.product != info.download)) {
                sheet.text(uiText(R.string.epic_refresh_before_launch))
                    .action(uiText(R.string.epic_refresh), action = refresh).show()
                return@work
            }
            if (info.executable == null) {
                EpicClientSheet.installer(sheet, activity, info, ::send)
            } else if (primary && info.activation != null) {
                send(EpicClientAction.Launch(info))
                return@work
            } else if (primary && info.download != null) {
                sheet.text(uiText(R.string.epic_ownership_hint))
                    .action(uiText(R.string.epic_install_in_client)) { send(EpicClientAction.Download(info)) }
            } else {
                val installation = info.installation
                if (installation != null) {
                    sheet.text(listOfNotNull(listing.label, installation.version,
                        installation.size?.takeIf { it > 0 }?.let { android.text.format.Formatter.formatFileSize(activity, it) })
                        .joinToString(" · "))
                    if (info.activation == null && installation.complete) {
                        sheet.text(uiText(R.string.epic_no_activation))
                    }
                    if (info.activation != null) sheet.action(uiText(R.string.epic_launch)) { send(EpicClientAction.Launch(info)) }
                }
                EpicClientSheet.management(sheet, activity, info, ::send, row)
            }
            info.installation?.let { installation ->
                sheet.action(uiText(R.string.epic_verify), description = uiText(R.string.epic_verify_hint)) {
                    EpicVerifySheet.show(activity, installation.directory) { game(row, primary = false) }
                }
            }
            sheet.show()
        }
    }
}
