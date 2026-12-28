package com.langame.lunet

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.net.Uri
import android.provider.OpenableColumns
import java.util.concurrent.atomic.AtomicBoolean

internal object EpicClientSheet {
    fun show(activity: Activity, row: TitleRow, launch: (EpicClientAction) -> Unit) {
        if (row.source != TitleSource.Epic) return
        if (!HomeTitles.canLaunch(row) && row.error != EpicLauncherFailure.LauncherRequired.code) {
            errorSheet(activity, HomeTitles.blockedLabel(row.error))
            return
        }
        val context = activity.applicationContext
        work(activity, uiText(R.string.epic_checking_launcher), task = { EpicClientInfo.read(context, row.directTitle()) }) { info ->
            val sheet = LunetSheet(activity, uiText(R.string.epic_via)).text(row.title)
            if (info.executable == null) {
                installer(sheet, activity, info, launch)
            } else {
                val location = if (info.separate) uiText(R.string.epic_game_environment) else uiText(R.string.epic_shared_environment)
                val registration = when (info.installation?.complete) {
                    true -> uiText(R.string.epic_registered)
                    false -> uiText(R.string.epic_incomplete_install)
                    null -> uiText(R.string.epic_unregistered)
                }
                sheet.text(uiText(R.string.epic_registration, location, registration))
                if (info.download != null) {
                    sheet.action(uiText(R.string.epic_install_game), description = uiText(R.string.epic_install_hint)) {
                        launch(EpicClientAction.Download(info))
                    }
                }
                if (info.activation != null) {
                    sheet.action(uiText(R.string.epic_launch_game)) { launch(EpicClientAction.Launch(info)) }
                } else if (info.installation?.complete != false) {
                    sheet.text(uiText(R.string.epic_from_library))
                }
                management(sheet, activity, info, launch, row)
            }
            if (row.installDir.isNotBlank()) sheet.action(uiText(R.string.epic_verify_import)) {
                EpicVerifySheet.show(activity, java.io.File(row.installDir)) { show(activity, row, launch) }
            }
            sheet.show()
        }
    }

    fun installer(sheet: LunetSheet, activity: Activity, info: EpicClientInfo, launch: (EpicClientAction) -> Unit) {
        val location = if (info.separate) uiText(R.string.epic_game_environment) else uiText(R.string.epic_shared_environment)
        sheet.text(uiText(R.string.epic_installer_hint))
        sheet.action(uiText(R.string.epic_get_launcher), icon = R.drawable.ic_download, description = uiText(R.string.epic_download_details)) {
            LunetSheet(activity, uiText(R.string.epic_install_prompt))
                .text(uiText(R.string.epic_installer_description, EpicBootstrap.VERSION, location))
                .text(uiText(R.string.epic_first_setup))
                .action(uiText(R.string.epic_confirm_run)) { launch(EpicClientAction.Install(info, null)) }
                .action(uiText(R.string.action_cancel)) {}.show()
        }
        sheet.action(uiText(R.string.epic_official_page), icon = R.drawable.ic_arrow) {
            try {
                activity.startActivity(Intent(Intent.ACTION_VIEW,
                    Uri.parse("https://www.epicgames.com/help/c-32735058/c-31292734/epic-games-a18308251")))
            } catch (_: ActivityNotFoundException) {
                errorSheet(activity, uiText(R.string.epic_open_help))
            }
        }
        if (activity is MainActivity) sheet.action(uiText(R.string.epic_choose_installer), icon = R.drawable.ic_folder, description = uiText(R.string.epic_msi_hint)) {
            activity.pickGameData(null, "*/*") { uri -> confirm(activity, uri, info, launch) }
        }
    }

    fun management(sheet: LunetSheet, activity: Activity, info: EpicClientInfo, launch: (EpicClientAction) -> Unit,
                   row: TitleRow? = null) {
        sheet.action(uiText(R.string.epic_open_library), description = uiText(R.string.epic_open_library_hint)) {
            launch(EpicClientAction.Browse(info))
        }
        sheet.action(uiText(R.string.epic_account_downloads), description = uiText(R.string.epic_account_hint)) {
            launch(EpicClientAction.Library(info))
        }
        sheet.action(uiText(R.string.epic_cloud_online)) {
            val cloud = LunetSheet(activity, uiText(R.string.epic_cloud_online))
                .text(uiText(R.string.epic_cloud_hint))
                .text(uiText(R.string.epic_cloud_warning))
                .text(uiText(R.string.epic_online_hint))
            if (activity is MainActivity && row != null && row.installDir.isNotBlank()) {
                cloud.action(uiText(R.string.epic_local_saves), description = uiText(R.string.epic_local_saves_hint)) {
                    GameSettingsSheet.showSaves(activity, "vkcube", HomeWall.titleCard(row, 0))
                }
            }
            if (row != null && info.activation != null) {
                cloud.action(uiText(R.string.epic_launch_game)) { launch(EpicClientAction.Launch(info)) }
            }
            cloud.action(uiText(R.string.epic_open_launcher)) { launch(EpicClientAction.Library(info)) }
                .show()
        }
    }

    private fun confirm(activity: Activity, uri: Uri, info: EpicClientInfo, launch: (EpicClientAction) -> Unit) {
        val resolver = activity.contentResolver
        work(activity, uiText(R.string.epic_checking_installer), task = {
            val name = resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
                if (it.moveToFirst()) it.getString(0) else null
            }
            require(name != null && name.substringAfterLast('.').lowercase() in setOf("msi", "exe") &&
                '.' in name && name.length <= 255 &&
                name.none { it.isISOControl() || it.category == CharCategory.FORMAT }) { uiText(R.string.epic_windows_installer) }
            name
        }) { name ->
            LunetSheet(activity, uiText(R.string.epic_confirm_installer))
                .text(name)
                .text(uiText(R.string.epic_installer_warning))
                .action(uiText(R.string.action_cancel)) {}
                .action(uiText(R.string.epic_run_installer), destructive = true) {
                    launch(EpicClientAction.Install(info, uri, exe = name.endsWith(".exe", ignoreCase = true)))
                }
                .show()
        }
    }

    fun <T> work(activity: Activity, label: String, discard: (T) -> Unit = {},
                 task: (() -> Boolean) -> T, done: (T) -> Unit) {
        val active = AtomicBoolean(true)
        val progress = LunetSheet(activity, label).onClosing { active.set(false) }.action(uiText(R.string.action_cancel)) {}.show()
        ComponentManager.submit({ task(active::get) }) { result ->
            activity.runOnUiThread {
                if (activity.isDestroyed || activity.isFinishing || !progress.isShowing || !active.get()) {
                    result.onSuccess(discard)
                    return@runOnUiThread
                }
                progress.dismiss()
                result.fold(done) { errorSheet(activity, it.message ?: uiText(R.string.epic_check_files)) }
            }
        }
    }

    private fun errorSheet(activity: Activity, message: String) {
        LunetSheet(activity, uiText(R.string.epic_open_failed)).text(message).show()
    }
}
