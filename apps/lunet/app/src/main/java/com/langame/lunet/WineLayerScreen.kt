package com.langame.lunet

import android.app.Activity
import android.app.Dialog
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.os.StatFs

/**
 * 「Windows 兼容层」: shows whether [WineLayer] is complete and installs the missing parts after a
 * confirmation that lists each part with its size and what is kept. Installing is refused while a
 * Linux session runs; reading and installing both go through [ComponentThreadGate], so nothing
 * queues behind another install.
 */
internal class WineLayerScreen(private val activity: Activity) {
    private val main = Handler(Looper.getMainLooper())
    private val app = activity.applicationContext
    @Volatile private var cancelled = false

    fun show(onReady: (() -> Unit)? = null) {
        val checking = present(LunetSheet(activity, WineLayerText.TITLE).text(uiText(R.string.setup_wine_checking))) ?: return
        ComponentThreadGate.run({ load(app) to freeBytes(app) }, busy = {
            checking.dismiss()
            failed(StoragePolicy.INSTALLING)
        }) { result ->
            checking.dismiss()
            result.fold({ (state, free) -> render(state, free, onReady) }) {
                failed(uiText(R.string.setup_wine_check_failed, it.message ?: it.javaClass.simpleName))
            }
        }
    }

    private fun render(state: WineLayerState, free: Long, onReady: (() -> Unit)?) {
        val sheet = LunetSheet(activity, WineLayerText.TITLE)
            .text(WineLayerText.ABOUT)
            .section(uiText(R.string.setup_wine_status)).text(WineLayerText.status(state))
        when (state) {
            is WineLayerState.Ready -> {
                sheet.text(WineLayerText.STEAM)
                onReady?.let { ready ->
                    sheet.action(uiText(R.string.action_continue), description = uiText(R.string.setup_wine_ready_desc)) { ready() }
                }
            }
            is WineLayerState.Installable -> sheet.action(uiText(R.string.setup_wine_install_missing),
                description = uiText(R.string.setup_wine_download_size, StoragePolicy.size(state.downloadBytes))) { confirm(state, free, onReady) }
            else -> Unit
        }
        sheet.action(HomeUiText.components, description = uiText(R.string.setup_wine_versions), icon = R.drawable.ic_settings) {
            ComponentsSheet.showDetails(activity)
        }
        present(sheet)
    }

    private fun confirm(state: WineLayerState.Installable, free: Long, onReady: (() -> Unit)?) {
        val space = SetupSpace.of(state.items, free)
        val effect = RepairStep.InstallWineLayer.effect
        val sheet = LunetSheet(activity, uiText(R.string.setup_wine_install, WineLayerText.TITLE))
            .text(state.items.joinToString("\n") {
                uiText(R.string.setup_label_value, "${WineLayerText.slot(it.slot)} ${it.version}", StoragePolicy.size(it.remaining)) +
                    if (it.downloaded > 0) uiText(R.string.setup_wine_downloaded, StoragePolicy.size(it.downloaded)) else ""
            })
            .text(uiText(R.string.setup_wine_space, StoragePolicy.size(space.installBytes),
                StoragePolicy.size(space.requiredBytes), StoragePolicy.size(free)))
            .text(effect.lines())
        if (space.installShortfall > 0) {
            sheet.text(uiText(R.string.setup_wine_shortfall, StoragePolicy.size(space.installShortfall)))
                .action(StorageScreen.TITLE) { StorageScreen(activity).show() }
        } else {
            sheet.action(uiText(R.string.setup_wine_start)) { install(state.items, onReady) }
        }
        sheet.action(uiText(R.string.action_cancel)) {}
        present(sheet)
    }

    private fun install(items: List<SetupItem>, onReady: (() -> Unit)?) {
        if (StorageScreen.sessionLive()) return failed(StoragePolicy.SESSION_LIVE)
        cancelled = false
        val line = LunetStyle.text(activity, ComponentSetupText.connecting, 13f, LunetStyle.secondary)
        val progress = present(LunetSheet(activity, uiText(R.string.setup_wine_install, WineLayerText.TITLE)).view(line)
            .action(uiText(R.string.setup_wine_cancel), description = uiText(R.string.setup_wine_cancel_desc)) {
                cancelled = true
                ComponentManager.cancel()
            }) ?: return
        fun say(text: String) = main.post { line.text = text }
        ComponentThreadGate.run({
            check(SetupSpace.of(items, freeBytes(app)).installShortfall == 0L) { uiText(R.string.setup_wine_no_space) }
            items.forEachIndexed { index, item ->
                if (cancelled) throw DownloadCancelled()
                val step = "${index + 1}/${items.size} ${WineLayerText.slot(item.slot)}"
                say(uiText(R.string.setup_wine_connecting, step))
                ComponentManager.downloadAndInstall(app, item.id, progress = { bytes, total ->
                    say(uiText(R.string.setup_label_value, step, "${StoragePolicy.size(bytes)} / ${StoragePolicy.size(total)}"))
                }, installing = { say(uiText(R.string.setup_wine_verifying, step)) })
            }
            load(app)
        }, busy = {
            progress.dismiss()
            failed(StoragePolicy.INSTALLING)
        }) { result ->
            progress.dismiss()
            result.fold({ state ->
                if (state is WineLayerState.Ready) {
                    val sheet = LunetSheet(activity, uiText(R.string.setup_wine_installed, WineLayerText.TITLE))
                        .text(WineLayerText.status(state)).text(WineLayerText.STEAM)
                    onReady?.let { ready -> sheet.action(uiText(R.string.action_continue)) { ready() } }
                    present(sheet.action(uiText(R.string.action_done)) {})
                } else {
                    failed(uiText(R.string.setup_wine_incomplete, WineLayerText.status(state)))
                }
            }) {
                failed(if (it is DownloadCancelled) uiText(R.string.setup_wine_cancelled)
                    else uiText(R.string.setup_wine_failed, it.message ?: it.javaClass.simpleName))
            }
        }
    }

    private fun failed(message: String) {
        present(LunetSheet(activity, WineLayerText.TITLE).text(message))
    }

    private fun present(sheet: LunetSheet): Dialog? = if (activity.isFinishing || activity.isDestroyed) null else sheet.show()

    internal companion object {
        /** Reads the layer from Rust `status` (component thread). */
        fun load(context: Context): WineLayerState = GameRuntimeSetup.read(ComponentManager.status(context)).windows

        private fun freeBytes(context: Context): Long {
            val root = ComponentManager.root(context).takeIf { it.isDirectory } ?: context.filesDir
            return StatFs(root.absolutePath).availableBytes
        }
    }
}
