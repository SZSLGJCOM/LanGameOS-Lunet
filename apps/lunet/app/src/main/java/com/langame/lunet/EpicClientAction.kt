package com.langame.lunet

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import java.io.File
import java.util.UUID

internal data class EpicClientInfo(
    val separate: Boolean, val executable: String?, val activation: String?,
    val download: EpicProduct? = null, val installation: EpicInstall? = null,
) {
    companion object {
        fun read(context: Context, title: DirectTitle): EpicClientInfo {
            if (EpicStore.managed(context, title)) return EpicStore.resolve(context, title)
            val activation = ComponentManager.epicActivation(context, title)
            val key = title.settingsKey()
            val separate = ComponentManager.gameConfig(context, "vkcube", key)
                .getJSONObject("config").optBoolean("separatePrefix")
            val relative = if (separate) "vkcube.games/$key" else "vkcube"
            val prefix = File(ComponentManager.root(context).canonicalFile, "prefixes/$relative")
            val installed = EpicInstallIndex.scan(prefix).games.firstOrNull { it.appName == title.id }
            val product = EpicProduct.fromActivation(activation, title.id)
            val download = product?.takeIf { installed == null }
            val launch = activation?.takeUnless { installed?.complete == false }
            return EpicClientInfo(separate, EpicClientFiles.launcher(prefix), launch, download, installed)
        }
    }
}

/** Only the home process creates an action. The exported runtime Activity gets a one-shot
 * reference bound to the selected game. No command line, URL or SAF URI is read from its Intent. */
internal sealed class EpicClientAction(val info: EpicClientInfo) {
    class Launch(info: EpicClientInfo, val mirror: Boolean? = null) : EpicClientAction(info)
    class Library(info: EpicClientInfo) : EpicClientAction(info)
    class Browse(info: EpicClientInfo) : EpicClientAction(info)
    class Download(info: EpicClientInfo) : EpicClientAction(info)
    class Install(info: EpicClientInfo, val uri: Uri?, val staged: File? = null, val exe: Boolean = false,
                  val mono: File? = null) : EpicClientAction(info) {
        val files get() = listOfNotNull(staged, mono)
    }

    // Wine start /wait uses ShellExecuteEx and the protocol registered by the installed client.
    // One argv element per argument. Neither cmd.exe nor a shell interprets the URL.
    fun argv(): List<String> = when (this) {
        is Launch -> {
            checkNotNull(info.executable)
            listOf(WINE, "start", "/wait", checkNotNull(info.activation))
        }
        is Library -> listOf(WINE, checkNotNull(info.executable))
        is Browse -> listOf(WINE, checkNotNull(info.executable), "com.epicgames.launcher://store/library")
        is Download -> listOf(WINE, checkNotNull(info.executable), checkNotNull(info.download).installUri())
        is Install -> {
            val path = "Z:\\run\\lunet\\" + checkNotNull(staged).name
            // Wine Wayland presents the MSI dialog directly. A nested Explorer desktop can
            // consume the dialog without creating a visible toplevel on the Android surface.
            if (exe) listOf(WINE, path)
            else buildList {
                add(WINE)
                if (mono != null) {
                    add("--lunet-epic-mono")
                    add("Z:\\run\\lunet\\" + mono.name)
                }
                addAll(listOf("msiexec", "/i", path))
            }
        }
    }

    companion object {
        const val EXTRA = "com.langame.lunet.extra.EPIC_CLIENT"
        const val METHOD = "consumeEpicAction"
        const val GAME_TICKET = "launch-"
        const val CLOUD_TICKET = "launch-epic-cloud-"
        const val INSTALL_TICKET = "install-"
        private const val WINE = "/opt/lunet/bin/lunet-wine"
        private val EXPIRED: String get() = uiText(R.string.epic_expired)
        private data class Pending(val ticket: String, val key: String, val argv: List<String>, val files: List<String>)
        private var pending: Pending? = null // Main process
        private var runningInstallers = emptyList<File>() // Runtime process

        // Wine's architecture can differ from the Android ABI, including per-title Wine pins.
        internal fun monoPackage(context: Context, title: DirectTitle): EpicBootstrap.Package {
            val pinned = if (EpicStore.managed(context, title)) null else
                ComponentManager.gameConfig(context, "vkcube", title.settingsKey()).getJSONObject("config")
                    .optJSONObject("components")?.optString("wine")?.takeIf { it.isNotBlank() }
            val slots = ComponentManager.status(context).getJSONArray("slots")
            val slot = (0 until slots.length()).map { slots.getJSONObject(it) }.first { it.getString("slot") == "wine" }
            val id = pinned ?: slot.optString("active")
            val candidates = slot.getJSONArray("candidates")
            val wine = (0 until candidates.length()).map { candidates.getJSONObject(it) }.firstOrNull { it.getString("id") == id }
            return when (wine?.optString("abi")) {
                "arm64ec-linux", "arm64x-linux", "aarch64-linux" -> EpicBootstrap.Package.MonoArm64
                "x86_64-linux" -> EpicBootstrap.Package.MonoX86
                else -> throw EpicBootstrap.Failure(uiText(R.string.epic_wine_unknown))
            }
        }

        fun prepare(activity: Activity, title: DirectTitle, action: EpicClientAction?,
                    dispatch: (EpicClientAction?) -> Boolean) {
            if (action == null) {
                dispatch(null)
                return
            }
            val context = activity.applicationContext
            fun stage(downloaded: File?, active: () -> Boolean, mono: File? = null) = RuntimeDataLease.acquire(context.filesDir).use {
                val current = EpicClientInfo.read(context, title)
                check(current == action.info) { uiText(R.string.epic_data_changed) }
                if (action !is Install) return@use action
                EpicClientFiles.discardStale(context.filesDir)
                val input = if (downloaded != null) downloaded.inputStream()
                    else checkNotNull(context.contentResolver.openInputStream(requireNotNull(action.uri))) { uiText(R.string.epic_installer_unreadable) }
                val file = input.use {
                    EpicClientFiles.stage(context.filesDir, it, action.exe,
                        official = downloaded?.let { EpicBootstrap.Package.Launcher }, active = active)
                }
                val prerequisite = try {
                    mono?.inputStream()?.use {
                        EpicClientFiles.stage(context.filesDir, it, official = monoPackage(context, title), active = active)
                    }
                } catch (failure: Exception) {
                    file.delete()
                    throw failure
                }
                Install(current, action.uri, file, action.exe, prerequisite)
            }
            fun discard(prepared: EpicClientAction) { (prepared as? Install)?.files?.forEach { it.delete() } }
            fun done(prepared: EpicClientAction) {
                if (!dispatch(prepared)) discard(prepared)
            }
            if (action is Install && action.uri == null) {
                EpicTaskSheet.run(activity, uiText(R.string.epic_downloading), uiText(R.string.epic_pause_hint), uiText(R.string.epic_pause), ::discard,
                    task = { active, update ->
                        val mono = monoPackage(context, title)
                        fun download(pkg: EpicBootstrap.Package, name: String) =
                            EpicBootstrap.download(context.cacheDir, active, pkg) { bytes, size ->
                                update(if (bytes == size) uiText(R.string.epic_checking, name) else
                                    "$name  ·  ${bytes / 1048576} / ${size / 1048576} MiB")
                            }
                        val downloaded = download(EpicBootstrap.Package.Launcher, "Epic")
                        val runtime = download(mono, "Wine Mono")
                        if (context.filesDir.usableSpace < EpicBootstrap.SIZE + mono.size) {
                            throw EpicBootstrap.Failure(uiText(R.string.epic_space_required))
                        }
                        // Opening Wine does not mean installation succeeded. Keep the private cache
                        // across cancellation or a failed first frame. Each reuse verifies it again.
                        stage(downloaded, active, runtime)
                    }, done = ::done)
            } else EpicClientSheet.work(activity, if (action is Install) uiText(R.string.epic_preparing_installer) else uiText(R.string.epic_checking_game),
                discard = ::discard, task = { stage(null, it) }, done = ::done)
        }

        @Synchronized
        fun authorize(intent: Intent, title: DirectTitle, action: EpicClientAction) {
            require(title.source == TitleSource.Epic)
            val id = when {
                action is Install -> INSTALL_TICKET
                action !is Launch -> "client-"
                action.mirror == false -> CLOUD_TICKET
                else -> GAME_TICKET
            } + UUID.randomUUID()
            pending = Pending(id, title.settingsKey(), action.argv(), (action as? Install)?.files.orEmpty().map { it.name })
            intent.putExtra(EXTRA, id)
        }

        @Synchronized
        fun consume(id: String?, key: String?): Bundle? {
            val request = pending ?: return null
            if (request.ticket != id || request.key != key) return null
            pending = null
            return Bundle().apply {
                putStringArrayList("argv", ArrayList(request.argv))
                putStringArrayList("installers", ArrayList(request.files))
            }
        }

        fun program(context: Context, title: DirectTitle): List<String> {
            val extras = Bundle().apply { putString("title", title.settingsKey()) }
            val request = context.contentResolver.call(
                LocalRuntimeStateProvider.uri(context), METHOD, title.epicTicket, extras,
            ) ?: error(EXPIRED)
            val program = checkNotNull(request.getStringArrayList("argv")) { EXPIRED }
            runningInstallers = request.getStringArrayList("installers").orEmpty()
                .map { EpicClientFiles.staged(context.filesDir, it) }
            check(runningInstallers.all { it.isFile && it.canonicalFile == it }) { uiText(R.string.epic_installer_expired) }
            return program
        }

        fun cleanup(context: Context) {
            val files = runningInstallers
            runningInstallers = emptyList()
            for (file in files) {
                if (file.parentFile == File(context.filesDir.canonicalFile, "guest/run") && !file.delete() && file.exists()) {
                    android.util.Log.w("EpicClient", "Installer cleanup deferred")
                }
            }
        }
    }
}
