package com.langame.lunet

import java.io.DataInputStream
import java.io.File
import java.io.IOException
import java.nio.file.DirectoryIteratorException
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS

internal data class EpicInstall(
    val appName: String,
    val title: String,
    val namespace: String?,
    val catalogId: String?,
    val version: String?,
    val size: Long?,
    val directory: File,
    val complete: Boolean,
    val previousVersion: String? = null,
)

internal data class EpicInstallScan(val games: List<EpicInstall>, val invalid: Int = 0)

/**
 * Read only the launcher's own installation records inside this Wine prefix. An installation
 * says nothing about the active account or entitlement. The client handles both at launch.
 */
internal object EpicInstallIndex {
    private const val MANIFESTS = "ProgramData/Epic/EpicGamesLauncher/Data/Manifests"
    private const val LAUNCHER = "AppData/Local/Epic Games/Launcher/EpicGamesLauncher.exe"
    private const val LOG_DIR = "AppData/Local/com.epicgames.eglv2"
    private const val MAX_ITEM_BYTES = 1024 * 1024
    private const val MAX_LOG_BYTES = 8 * 1024 * 1024
    private const val MAX_INSTALLS = 4096
    private val identifier = Regex("[A-Za-z0-9][A-Za-z0-9._-]{0,254}")

    fun scan(prefix: File): EpicInstallScan {
        val drive = driveC(prefix) ?: return EpicInstallScan(emptyList())
        val index = Scan(drive)
        for (user in users(drive)) {
            val local = directory(user, LOG_DIR) ?: continue
            val log = File(local, "installations.jsonl")
            if (Files.exists(log.toPath(), NOFOLLOW_LINKS)) index.readLog(log)
        }
        // Prefer the current per-user record, including an unfinished update, over a stale .item.
        directory(drive, MANIFESTS)?.let { manifests ->
            for (file in children(manifests).filter { it.extension.equals("item", true) }.take(256)) {
                index.readItem(file)
            }
        }
        return EpicInstallScan(index.games.values.sortedBy { it.title.lowercase() }, index.invalid)
    }

    fun userDirs(prefix: File): List<File> = driveC(prefix)?.let(::users).orEmpty()

    fun modernLauncher(prefix: File): String? {
        for (user in userDirs(prefix)) {
            if (ExecutableDetector.isWindowsProgram(user, LAUNCHER)) {
                return "C:\\users\\" + user.name + "\\" + LAUNCHER.replace('/', '\\')
            }
        }
        return null
    }

    private class Scan(val drive: File) {
        val games = linkedMapOf<String, EpicInstall>()
        var invalid = 0
        private var remainingBytes = 32 * 1024 * 1024

        private fun read(file: File, limit: Int): String? {
            val path = file.toPath()
            if (!Files.isRegularFile(path, NOFOLLOW_LINKS)) return null
            return try {
                val size = Files.size(path)
                if (size !in 1L..minOf(limit, remainingBytes).toLong()) return null
                remainingBytes -= size.toInt()
                val bytes = ByteArray(size.toInt())
                DataInputStream(Files.newInputStream(path, NOFOLLOW_LINKS)).use { input ->
                    input.readFully(bytes)
                    if (input.read() != -1) return null
                }
                bytes.decodeToString(throwOnInvalidSequence = true).removePrefix("\uFEFF")
            } catch (_: IOException) {
                null
            }
        }

        fun readItem(file: File) {
            val item = read(file, MAX_ITEM_BYTES)?.let(::json)
            if (item?.get("bIsApplication") == false || item?.get("bIsExecutable") == false) return
            add(item, modern = false)
        }

        fun readLog(file: File) {
            val lines = read(file, MAX_LOG_BYTES)?.lineSequence()?.iterator()
            if (lines == null || !lines.hasNext() || json(lines.next())?.get("version") != 1L) {
                invalid++
                return
            }
            // EGLv2 writes a v1 header followed by an append-only log. The header's entries
            // count can be zero even after installation. Resolve paths only for the last state.
            // https://github.com/PhilipK/BoilR/issues/641
            val latest = linkedMapOf<String, String>()
            for (line in lines) {
                if (line.isBlank()) continue
                val id = json(line)?.id("installationId")
                if (id == null) {
                    invalid++
                    continue
                }
                latest.remove(id)
                if (latest.size >= MAX_INSTALLS) {
                    invalid++
                    return
                }
                latest[id] = line
            }
            for (line in latest.values.reversed()) {
                val row = json(line)
                if (row?.get("platform") != null && row["platform"] != "Windows") continue
                add(row, modern = true)
            }
        }

        private fun add(row: Map<*, *>?, modern: Boolean) {
            val game = row?.let { install(drive, it, modern) }
            if (game == null || games.size >= MAX_INSTALLS) invalid++
            else games.putIfAbsent(game.appName, game)
        }
    }

    private fun json(text: String): Map<*, *>? =
        if (text.length > MAX_ITEM_BYTES) null else MiniJson.parse(text, strict = true) as? Map<*, *>

    private fun Map<*, *>.id(key: String) = (get(key) as? String)?.takeIf(identifier::matches)

    private fun Map<*, *>.label(key: String) = (get(key) as? String)?.trim()
        ?.takeIf { it.length in 1..512 && it.none(Char::isISOControl) }

    private fun install(drive: File, row: Map<*, *>, modern: Boolean): EpicInstall? {
        val appName = row.id(if (modern) "artifactId" else "AppName") ?: return null
        val complete = if (modern) {
            row["complete"] as? Boolean ?: return null
        } else {
            for (flag in listOf("bIsIncompleteInstall", "bIsApplication", "bIsExecutable")) {
                if (flag in row && row[flag] !is Boolean) return null
            }
            row["bIsIncompleteInstall"] != true
        }
        val location = row[if (modern) "dir" else "InstallLocation"] as? String ?: return null
        val path = location.replace('\\', '/').trimEnd('/')
        if (!path.startsWith("C:/", ignoreCase = true)) return null
        val folder = directory(drive, path.substring(3)) ?: return null
        val exe = row[if (modern) "launchExecutable" else "LaunchExecutable"]
        val present = programPresent(folder, exe) ?: return null
        val version = row.label(if (!modern) "AppVersionString" else if (complete) "version" else "pendingVersion")
        return EpicInstall(
            appName = appName,
            title = row.label(if (modern) "displayName" else "DisplayName") ?: folder.name,
            namespace = row.id(if (modern) "namespace" else "CatalogNamespace"),
            catalogId = row.id(if (modern) "itemId" else "CatalogItemId"),
            version = version,
            size = (row[if (modern) "installSize" else "InstallSize"] as? Long)?.takeIf { it >= 0 },
            directory = folder,
            complete = complete && present,
            previousVersion = if (modern && !complete && version != null)
                row.label("version")?.takeUnless { it == version } else null,
        )
    }

    private fun driveC(prefix: File): File? = try {
        if (prefix.canonicalFile != prefix.absoluteFile || !isDirectory(prefix)) null
        else File(prefix, "drive_c").takeIf(::isDirectory)
    } catch (_: IOException) {
        null
    }

    private fun users(drive: File): List<File> = directory(drive, "users")?.let { root ->
        children(root).filter { safePart(it.name) && isDirectory(it) }.take(32)
    }.orEmpty()

    private fun children(parent: File): List<File> = try {
        Files.newDirectoryStream(parent.toPath()).use { stream ->
            stream.asSequence().take(4096).map { it.toFile() }.sortedBy { it.name }.toList()
        }
    } catch (_: IOException) {
        emptyList()
    } catch (_: DirectoryIteratorException) {
        emptyList()
    }

    private fun isDirectory(file: File) = Files.isDirectory(file.toPath(), NOFOLLOW_LINKS)

    private fun safePart(part: String): Boolean =
        part.isNotBlank() && !part.endsWith('.') && !part.endsWith(' ') && part.toByteArray().size <= 255 &&
            part.none { it.isISOControl() || it in "/\\:*?\"<>|" } &&
            part.codePoints().noneMatch { it in 0xD800..0xDFFF }

    // A Windows record can spell Wine's drive_c/users as C:\Users. Never use an ambiguous match.
    private fun child(parent: File, name: String): File? {
        val exact = File(parent, name)
        return if (Files.exists(exact.toPath(), NOFOLLOW_LINKS)) exact
        else children(parent).singleOrNull { it.name.equals(name, ignoreCase = true) }
    }

    private fun directory(root: File, relative: String): File? {
        if (relative.length !in 1..4096) return null
        var current = root
        for (part in relative.split('/')) {
            if (!safePart(part)) return null
            current = child(current, part)?.takeIf(::isDirectory) ?: return null
        }
        return current
    }

    /** Missing files can be repaired in the client. Unsafe paths (null) disqualify the record. */
    private fun programPresent(folder: File, exe: Any?): Boolean? {
        if (exe == null) return true
        if (exe !is String || exe.length > 4096) return null
        if (exe.isBlank()) return true
        val parts = exe.replace('\\', '/').removePrefix("./").split('/')
        if (!parts.all(::safePart)) return null
        var current = folder
        for ((i, part) in parts.withIndex()) {
            current = child(current, part) ?: return false
            if (i == parts.lastIndex) return if (Files.isRegularFile(current.toPath(), NOFOLLOW_LINKS)) true else null
            if (!isDirectory(current)) return null
        }
        return null
    }
}
