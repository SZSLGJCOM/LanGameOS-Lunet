package com.langame.lunet

import android.app.Activity
import android.content.Context
import android.os.Environment
import android.os.StatFs
import android.os.storage.StorageManager
import java.io.File

/**
 * Where newly imported games go: the phone's own shared storage (default) or another storage
 * volume such as an SD card. Only the app's own directory on each volume is used
 * (`getExternalFilesDirs`), so no storage permission is involved.
 *
 * - The choice ([StorageLocationStore]) only affects later imports; games already imported stay
 *   where they are and are still listed from every volume ([libraryRoots]).
 * - A chosen volume that is no longer mounted (card removed) falls back to the phone's storage
 *   ([effective]); the choice is kept, so the card is used again once it is back.
 * - Saves and Wine prefixes always stay in the app's internal storage; only game files move.
 */
internal object StorageVolumes {
    /** Id of the phone's own shared storage (`/storage/emulated/<user>`). */
    const val PRIMARY = "primary"
    private const val STORAGE = "/storage"
    private const val APP_DATA = "/Android/data/"

    data class Volume(
        val id: String,
        val label: String,
        /** `…/Android/data/<pkg>/files` on this volume. */
        val filesDir: File,
        val removable: Boolean,
        val freeBytes: Long,
        val totalBytes: Long,
    )

    /** Volume id of an app-specific dir: [PRIMARY] under `/storage/emulated`, else the `/storage/<id>` part. */
    fun idOf(filesDir: File): String? {
        val path = unix(filesDir)
        if (!path.startsWith("$STORAGE/") || !path.contains(APP_DATA)) return null
        val first = path.removePrefix("$STORAGE/").substringBefore('/')
        return when {
            first.isEmpty() -> null
            first == "emulated" || first == "self" -> PRIMARY
            else -> first
        }
    }

    /**
     * The volume new imports go to: [chosen] when the developer switch is [enabled] and it is
     * among the mounted [volumes], otherwise the primary one (or the first mounted one when even
     * that is missing). Switched off, a stored choice is ignored: imports use the phone's storage.
     */
    fun effective(chosen: String?, volumes: List<Volume>, enabled: Boolean = true): Volume? =
        volumes.firstOrNull { it.id == ((if (enabled) chosen else null) ?: PRIMARY) }
            ?: volumes.firstOrNull { it.id == PRIMARY }
            ?: volumes.firstOrNull()

    /** True when [chosen] names a volume that is not mounted now (the import falls back). */
    fun fellBack(chosen: String?, volumes: List<Volume>): Boolean =
        chosen != null && chosen != PRIMARY && volumes.none { it.id == chosen }

    /**
     * App-specific files dirs on the other volumes, derived from the primary one's path:
     * `/storage/<id>/Android/data/<pkg>/files` for every `/storage/<id>` except `emulated` / `self`.
     * Needs no Context, so a library scan can include them; only existing ones matter there.
     */
    fun siblingFilesDirs(primary: File?, storageRoot: File = File(STORAGE)): List<File> {
        val path = primary?.let(::unix) ?: return emptyList()
        val at = path.indexOf(APP_DATA)
        if (at < 0 || !path.startsWith(unix(storageRoot) + "/")) return emptyList()
        val suffix = path.substring(at + 1)
        val names = storageRoot.list()?.sorted() ?: return emptyList()
        return names.filter { it != "emulated" && it != "self" && !it.startsWith(".") }
            .map { File(File(storageRoot, it), suffix) }
            .filter { unix(it) != path }
    }

    /** `/`-separated path (device paths already are; keeps the rules testable off-device). */
    private fun unix(file: File): String = file.path.replace('\\', '/')

    /**
     * Library directories named [name] (`games`, `epic`) on the other volumes, for the home scan:
     * listed before the primary external one so the directory shown for copying stays the same.
     */
    fun libraryRoots(name: String, primary: File?, storageRoot: File = File(STORAGE)): List<File> =
        siblingFilesDirs(primary, storageRoot).map { File(it, name) }

    /** Mounted volumes with an app-specific dir (main or worker thread; StatFs only). */
    fun list(context: Context): List<Volume> {
        val manager = context.getSystemService(StorageManager::class.java)
        val dirs = runCatching { context.getExternalFilesDirs(null).toList() }.getOrDefault(emptyList())
        return dirs.filterNotNull().mapNotNull { dir ->
            val mounted = runCatching { Environment.getExternalStorageState(dir) == Environment.MEDIA_MOUNTED }.getOrDefault(false)
            val id = idOf(dir) ?: return@mapNotNull null
            if (!mounted) return@mapNotNull null
            val volume = runCatching { manager?.getStorageVolume(dir) }.getOrNull()
            val removable = volume?.isRemovable ?: runCatching { Environment.isExternalStorageRemovable(dir) }.getOrDefault(id != PRIMARY)
            val stat = runCatching { StatFs(dir.absolutePath) }.getOrNull()
            Volume(
                id = id,
                label = StorageLocationText.label(id, removable, runCatching { volume?.getDescription(context) }.getOrNull()),
                filesDir = dir,
                removable = removable,
                freeBytes = stat?.availableBytes ?: 0L,
                totalBytes = stat?.totalBytes ?: 0L,
            )
        }
    }

    /** `…/files` of the volume new imports go to now; null without any mounted volume. */
    fun importBase(context: Context): File? {
        val store = StorageLocationStore(context)
        return effective(store.chosen(), list(context), store.enabled())?.filesDir
    }

    /** Storage page line for a low install location that is not the phone's storage; null otherwise. */
    fun lowSpaceNote(context: Context): String? {
        val store = StorageLocationStore(context)
        if (!store.enabled()) return null
        val volume = effective(store.chosen(), list(context)) ?: return null
        return StorageLocationText.lowSpace(volume)
    }

    /**
     * Library dirs named [name] on every external volume except [target] (where the import
     * goes): the primary external dir and the other volumes' ones, existing only.
     */
    fun otherLibraries(name: String, primary: File?, target: File?, storageRoot: File = File(STORAGE)): List<File> {
        val skip = target?.let(::canonical)
        return (listOfNotNull(primary?.let { File(it, name) }) + libraryRoots(name, primary, storageRoot))
            .distinctBy(::canonical)
            .filter { canonical(it) != skip && it.isDirectory }
    }

    fun otherLibraries(context: Context, name: String, target: File?): List<File> =
        otherLibraries(name, runCatching { context.getExternalFilesDir(null) }.getOrNull(), target)

    /** The first copy of Local game [id] in [dirs] (each a `games` dir), or null. */
    fun localCopy(id: String, dirs: List<File>): File? =
        dirs.map { File(it, id) }.firstOrNull { it.isDirectory }

    /** Where an Epic title already lives: its library ([epicDir]) and its install folder. */
    data class EpicCopy(val epicDir: File, val installDir: File)

    /** AppName -> first copy over [dirs] (each an `epic` dir); unreadable dirs are skipped. */
    fun epicCopies(dirs: List<File>, manifests: (File) -> List<EpicManifest>): Map<String, EpicCopy> {
        val out = linkedMapOf<String, EpicCopy>()
        for (dir in dirs) for (item in runCatching { manifests(dir) }.getOrDefault(emptyList())) {
            if (item.appName.isNotBlank() && item.appName !in out) out[item.appName] = EpicCopy(dir, epicInstallDir(dir, item))
        }
        return out
    }

    /**
     * Install folder of [item] in [epicDir]: its `InstallLocation` when that is an absolute path to
     * an existing folder on the same storage volume as [epicDir]; else the folder Rust
     * `EpicItem::folders` resolves inside [epicDir] (last part of `InstallLocation`, then
     * `MandatoryAppFolderName`), when it exists; else [epicDir] itself.
     */
    fun epicInstallDir(epicDir: File, item: EpicManifest): File {
        val location = item.installLocation.trim()
        val volume = volumeRoot(epicDir)
        if (location.isNotEmpty() && volume != null && File(location).isAbsolute) {
            val dir = File(location)
            val path = unix(File(canonical(dir)))
            if (path.startsWith("$volume/") && dir.isDirectory) return dir
        }
        return DirectTitleIds.epicFolders(item.installLocation, item.mandatoryAppFolderName)
            .map { File(epicDir, it) }.firstOrNull { it.isDirectory } ?: epicDir
    }

    /** `/storage/<id>` (or `/storage/emulated/<user>`) part of [dir]'s real path; null off a volume. */
    private fun volumeRoot(dir: File): String? {
        val path = unix(File(canonical(dir)))
        val at = path.indexOf(APP_DATA)
        return if (at > 0) path.substring(0, at) else null
    }

    /** The `.item` manifests in `<epicDir>/Manifests`, parsed with [parse]; unreadable ones are skipped. */
    fun epicManifests(epicDir: File, parse: (String) -> EpicManifest): List<EpicManifest> =
        File(epicDir, LocalGameImports.EPIC_MANIFESTS).listFiles().orEmpty()
            .filter { it.isFile && it.name.endsWith(".item", ignoreCase = true) }
            .mapNotNull { f -> runCatching { parse(f.readText().trimStart('\uFEFF')) }.getOrNull() }

    private fun canonical(file: File): String = runCatching { file.canonicalPath }.getOrDefault(file.absolutePath)
}

/** The player's choice for new imports. Reset by 「重置全部设置」 (back to the phone's storage). */
internal class StorageLocationStore(context: Context) {
    private val prefs = context.getSharedPreferences(PREFS, 0)
    private val lab = context.getSharedPreferences(ENABLED_PREFS, 0)

    /** Chosen volume id; null is the default ([StorageVolumes.PRIMARY]). */
    fun chosen(): String? = prefs.getString(KEY, null)?.takeIf { it.isNotBlank() }

    /** Developer switch for the whole feature; off by default and after 「重置全部设置」. */
    fun enabled(): Boolean = lab.getBoolean(ENABLED_KEY, false)

    fun setEnabled(on: Boolean) {
        lab.edit().putBoolean(ENABLED_KEY, on).apply()
    }

    fun choose(id: String) {
        prefs.edit().apply { if (id == StorageVolumes.PRIMARY) remove(KEY) else putString(KEY, id) }.apply()
    }

    companion object {
        const val PREFS = "storage-location"
        const val ENABLED_PREFS = "storage-location-enabled"
        private const val KEY = "volume"
        private const val ENABLED_KEY = "enabled"
    }
}

internal object StorageLocationText {
    val TITLE get() = uiText(R.string.storage_location_title)
    val ACTION_DESC get() = uiText(R.string.storage_location_description)
    val LAB_SECTION get() = uiText(R.string.storage_location_lab)
    val LAB_SWITCH get() = uiText(R.string.storage_location_lab_switch)

    fun labDescription(on: Boolean): String =
        if (on) uiText(R.string.storage_location_lab_on)
        else uiText(R.string.storage_location_lab_off)
    val ABOUT get() = listOf(
        uiText(R.string.storage_location_future),
        uiText(R.string.storage_location_prefixes),
        uiText(R.string.storage_location_speed),
        uiText(R.string.storage_location_removal),
    )

    fun label(id: String, removable: Boolean, description: String?): String = when {
        id == StorageVolumes.PRIMARY -> uiText(R.string.storage_location_phone)
        !description.isNullOrBlank() -> description
        removable -> uiText(R.string.storage_location_sd, id)
        else -> uiText(R.string.storage_location_other, id)
    }

    fun line(volume: StorageVolumes.Volume): String =
        uiText(R.string.storage_location_capacity, StoragePolicy.size(volume.freeBytes), StoragePolicy.size(volume.totalBytes))

    fun fellBack(chosenId: String): String = uiText(R.string.storage_location_fallback, chosenId)

    fun chosen(volume: StorageVolumes.Volume): String = uiText(R.string.storage_location_chosen, volume.label)

    /** Low-space line for a non-primary install location (the phone's storage has its own line). */
    fun lowSpace(volume: StorageVolumes.Volume): String? {
        if (volume.id == StorageVolumes.PRIMARY) return null
        val level = LowSpace.level(volume.freeBytes)
        if (level == LowSpace.Level.Ok) return null
        return uiText(R.string.storage_location_low_space, volume.label, LowSpace.title(level), StoragePolicy.size(volume.freeBytes))
    }
}

/** The 「新游戏安装位置」 sheet; [back] returns to the caller (the storage page). */
internal class StorageLocationScreen(private val activity: Activity) {
    fun show(back: () -> Unit) {
        val store = StorageLocationStore(activity)
        if (!store.enabled()) return back()
        val volumes = StorageVolumes.list(activity)
        val chosen = store.chosen()
        val effective = StorageVolumes.effective(chosen, volumes)
        val sheet = LunetSheet(activity, StorageLocationText.TITLE).text(StorageLocationText.ABOUT.joinToString("\n"))
        if (chosen != null && StorageVolumes.fellBack(chosen, volumes)) sheet.text(StorageLocationText.fellBack(chosen))
        effective?.let { sheet.text(StorageLocationText.chosen(it)) }
        sheet.section(uiText(R.string.storage_location_options))
        if (volumes.isEmpty()) sheet.text(uiText(R.string.storage_location_unavailable))
        for (volume in volumes) {
            sheet.action(volume.label, selected = volume.id == effective?.id, description = StorageLocationText.line(volume)) {
                store.choose(volume.id)
                show(back)
            }
        }
        if (volumes.none { it.removable }) sheet.text(uiText(R.string.storage_location_no_sd))
        sheet.action(uiText(R.string.action_back)) { back() }
        if (!activity.isFinishing && !activity.isDestroyed) sheet.show()
    }
}
