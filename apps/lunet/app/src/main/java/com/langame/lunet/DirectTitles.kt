package com.langame.lunet

import org.json.JSONObject
import java.io.File

/** Library of a non-Steam direct launch; ids match Rust `title_library::TitleSource`. */
internal enum class TitleSource(val id: String, val libraryName: String) {
    Local("local", "games"),
    Epic("epic", "epic"),
    Gog("gog", "gog");

    companion object {
        fun fromId(id: String?): TitleSource? = entries.firstOrNull { it.id == id }
    }
}

/**
 * Non-Steam title identity under the pinned Wine. The default is a direct launch
 * (`localDirect` / `epicDirect` / `gogDirect` guest of [PlaySessionNative.linuxGuestSpec]). [id] is the `id`
 * of a [ComponentManager.titleLibrary] row and [libraryDir] the directory that listing scanned.
 * Native resolves the executable again at start; a refusal is `launch_error=<code> <detail>`
 * ([GuestLaunchStatus.parseStartFailure]) and never carries `launch_suggest=steam_client`.
 */
internal data class DirectTitle(
    val source: TitleSource, val libraryDir: File, val id: String,
    val epicTicket: String? = null,
) {
    // The provider verifies the entire one-time ticket before a session can start.
    val isGame: Boolean get() = epicTicket == null || epicTicket.startsWith(EpicClientAction.GAME_TICKET)
    val useSaveMirror: Boolean get() = epicTicket?.startsWith(EpicClientAction.CLOUD_TICKET) != true

    /** Store keys must also work for Unicode folder names and vendor ids that look like a Steam AppID. */
    fun settingsKey(): String {
        val root = runCatching { libraryDir.canonicalPath }.getOrDefault(libraryDir.absolutePath)
        val identity = listOf(source.id, root, id).joinToString("\u0000").toByteArray(Charsets.UTF_8)
        val digest = java.security.MessageDigest.getInstance("SHA-256").digest(identity)
        return source.id + "-" + digest.take(24).joinToString("") { "%02x".format(it) }
    }

    fun guestJson(): JSONObject {
        check(epicTicket == null) { uiText(R.string.files_epic_launcher) }
        return when (source) {
            TitleSource.Local -> JSONObject().put("localDirect", JSONObject()
                .put("hostGamesDir", libraryDir.absolutePath).put("game", id))
            TitleSource.Epic -> JSONObject().put("epicDirect", JSONObject()
                .put("hostEpicDir", libraryDir.absolutePath).put("game", id))
            TitleSource.Gog -> JSONObject().put("gogDirect", JSONObject()
                .put("hostGogDir", libraryDir.absolutePath).put("game", id))
        }
    }
}

/** Only app-owned paths can be bound into the guest. SAF imports must be copied first. */
internal object TitleLibraryLocations {
    private val storage = File("/storage")

    fun candidates(source: TitleSource, filesDir: File, externalFilesDir: File?): List<File> =
        roots(source.libraryName, filesDir, externalFilesDir)

    fun steam(filesDir: File, externalFilesDir: File?, storageRoot: File = storage): List<File> =
        roots("steam", filesDir, externalFilesDir, storageRoot)

    // Internal copies win. Keep primary external storage last for the copy destination.
    private fun roots(name: String, filesDir: File, primary: File?, storageRoot: File = storage): List<File> {
        val others = try {
            StorageVolumes.libraryRoots(name, primary, storageRoot)
        } catch (_: SecurityException) {
            emptyList()
        }
        return (listOf(File(filesDir, name)) + others + listOfNotNull(primary?.let { File(it, name) }))
            .distinctBy { dir ->
                try {
                    dir.canonicalPath
                } catch (_: java.io.IOException) {
                    dir.absolutePath
                } catch (_: SecurityException) {
                    dir.absolutePath
                }
            }
    }

    fun existing(dirs: List<File>): List<File> = dirs.filter { it.isDirectory }
}
