package com.langame.lunet

import java.io.Closeable
import java.io.File
import java.io.RandomAccessFile
import java.security.MessageDigest

/** Shares a process-scoped fcntl lock with the native :runtime worker. */
internal object RuntimeDataLease {
    // Lock acquisition also runs in headless processes. Resolve copy only for a UI consumer.
    class Busy : IllegalStateException() {
        override val message get() = uiText(R.string.saves_transfer_busy)
    }
    private val held = mutableMapOf<File, RandomAccessFile>()

    @Synchronized fun acquire(filesDir: File): Closeable {
        // On Linux, closing even a rejected second descriptor releases our first lock.
        val path = File(filesDir, "lunet-game-data.lock").canonicalFile
        if (path in held) throw Busy()
        val file = RandomAccessFile(path, "rw")
        try {
            val lock = try { file.channel.tryLock() } catch (_: java.nio.channels.OverlappingFileLockException) { null }
            if (lock == null) throw Busy()
            held[path] = file
            return Closeable { release(path, file) }
        } catch (failure: Throwable) {
            file.close()
            throw failure
        }
    }

    @Synchronized private fun release(path: File, file: RandomAccessFile) {
        if (held.remove(path, file)) file.close()
    }
}

/** The native settings key remains install-specific. Transfers identify the store and title only. */
internal data class TransferTitle(val source: String, val id: String) {
    companion object {
        fun of(game: String, title: DirectTitle?): TransferTitle? {
            if (title == null) return if (game.toUIntOrNull()?.toString() == game && game != "0")
                TransferTitle("steam", game) else null
            if (title.settingsKey() != game || title.id.isBlank()) return null
            val hash = MessageDigest.getInstance("SHA-256").digest(title.id.toByteArray())
            return TransferTitle(title.source.id, hash.joinToString("") { "%02x".format(it) })
        }
    }
}

internal object SaveTransfer {
    // Deliberately limited to user saves, even if an imported manifest names a different root.
    private val blocked = setOf("exe", "dll", "sys", "so", "com", "bat", "cmd", "reg", "msi", "lnk",
        "url", "ps1", "vbs", "scr", "sh", "desktop", "jar", "js", "hta", "pif", "asi")
    fun allowed(entry: SaveEntry): Boolean {
        if (entry.root != SaveRoot.Prefix || SaveExclusions.excluded(entry.path)) return false
        val parts = SavePaths.safe(entry.path)?.split('/') ?: return false
        if (parts.size < 6 || parts[0] != "drive_c" || parts[1] != "users" ||
            parts[2].equals("Public", true) || parts.any { it.endsWith('.') }) return false
        val suffix = parts.drop(3).joinToString("/")
        return SaveLocations.BASES.any { base ->
            suffix.startsWith("$base/") && suffix.removePrefix("$base/").contains('/')
        } && parts.none { it.substringAfterLast('.', "").lowercase() in blocked } &&
            parts.none { it.equals("Microsoft", true) || it.equals("Startup", true) || it.startsWith(".") }
    }

    fun validate(manifest: SaveManifest, title: TransferTitle) {
        require(manifest.source == title.source && manifest.gameId == title.id) { uiText(R.string.saves_transfer_mismatch) }
        require(manifest.entries.isNotEmpty() && manifest.entries.all(::allowed)) { uiText(R.string.saves_transfer_scope) }
        require(folders(manifest).size == 1) { uiText(R.string.saves_transfer_one_folder) }
    }

    fun folders(manifest: SaveManifest) = manifest.entries.map { entry ->
        val parts = entry.path.split('/')
        parts.take(if (parts[3] == "Saved Games") 5 else 6).joinToString("/")
    }.distinct()
}

/** Only portable game tuning is exchanged. Never accept arbitrary env, paths or component pins. */
internal object PortableSettings {
    val choices = mapOf(
        "translator" to setOf("auto", "box64", "fex"),
        "preset" to setOf("default", "performance", "compatibility", "stable"),
        "perfProfile" to setOf("balanced", "battery", "performance"),
        "syncMode" to setOf("auto", "esync", "fsync", "ntsync", "disabled"),
        "cpuAffinity" to setOf("auto", "allCores", "performanceCores"),
        "displayMode" to GameDisplayMode.entries.map { it.key }.toSet(),
        "upscaleMode" to setOf("off", "auto", "fsr1", "cas"),
        "frameGen" to setOf("off", "auto", "2x", "3x"),
        "windowsVersion" to setOf("auto", "win7", "win10", "win11"),
        "gpuSpoof" to setOf("native", "nvidiaRtx3060", "nvidiaGtx1060", "amdRx6600"),
        "dxvkHud" to setOf("auto", "off", "fps", "compact", "full"),
    )
    private val toggles = setOf("dxvk", "vkd3d", "turnipSysmem", "panvkNoafbc", "dxvkAsync", "shaderWarmup")
    val fields = choices.keys + toggles + setOf("fpsLimit", "renderScale", "resolution")
    fun valid(key: String, value: Any): Boolean = when (key) {
        in toggles -> value is Boolean
        "fpsLimit" -> value is Int && value in 15..240
        "renderScale" -> value is Int && value in 50..100
        "resolution" -> value is String && Regex("[1-9][0-9]{2,4}x[1-9][0-9]{2,4}").matches(value) &&
            value.substringBefore('x').toInt() in 320..7680 && value.substringAfter('x').toInt() in 240..4320
        else -> value is String && choices[key]?.contains(value) == true
    }
}
