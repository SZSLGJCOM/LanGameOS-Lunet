package com.langame.lunet

import java.io.File
import java.io.IOException
import java.io.InputStream
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.security.MessageDigest
import java.util.Properties

internal const val MAX_ARCADE_PLAYERS = 4

internal data class ArcadeGame(
    val id: String,
    val path: String,
    val title: String,
    val board: String,
    val buttons: Int,
    val players: Int,
    val poster: String? = null,
) {
    // Keep the loader's title unchanged for LAN matching and the on-disk index.
    val displayTitle = if (poster == null || board == "Capcom CPS-1") title else
        poster.substringAfter('/').substringBefore(" (").substringBefore(" / ")
    val wallKey get() = "arcade:$id"
    // A LAN room still has two peers, even on a three- or four-seat cabinet.
    val supportsLan get() = players in 2..MAX_ARCADE_PLAYERS
}

/**
 * A content-addressed index and a flat media directory. Board loaders resolve sets by stem and
 * firmware by sibling name. The display name from SAF is never accepted as a relative path.
 * All operations, including [find], run on worker threads.
 */
internal object ArcadeLibrary {
    private val digestPattern = Regex("[0-9a-f]{64}")
    private const val RECORD_SUFFIX = ".properties"
    private const val MAX_ARCHIVE = 512L * 1024 * 1024
    private val firmware = mapOf(
        "qsound.zip" to 256L * 1024,
        "dl-1425.bin" to 0x6000L,
        "aes.zip" to MAX_ARCHIVE,
        "neogeo.zip" to MAX_ARCHIVE,
        "pgm.zip" to 256L * 1024 * 1024,
    )

    data class Imported(val game: ArcadeGame?, val added: Boolean)

    fun gamesDirectory(filesDir: File) = File(filesDir, "arcade/games")
    private fun index(filesDir: File) = File(filesDir, "arcade/index")
    fun isFirmware(name: String) = name.lowercase() in firmware

    fun list(filesDir: File): List<ArcadeGame> {
        val root = index(filesDir)
        if (!root.exists()) return emptyList()
        val records = root.list() ?: throw IOException(uiText(R.string.arcade_ui_library_error))
        return records.asSequence().filter { it.endsWith(RECORD_SUFFIX) }
            .mapNotNull { find(filesDir, it.removeSuffix(RECORD_SUFFIX)) }
            .toList()
    }

    /** Activity intents name only an id. Never take a file path or board capabilities from extras. */
    fun find(filesDir: File, id: String): ArcadeGame? {
        if (!digestPattern.matches(id)) return null
        val record = File(index(filesDir), id + RECORD_SUFFIX)
        if (!Files.isRegularFile(record.toPath(), NOFOLLOW_LINKS)) return null
        val data = Properties()
        record.inputStream().buffered().use { data.load(it) }
        val name = data.getProperty("name") ?: return null
        if (!validName(name) || isFirmware(name)) return null
        val path = File(gamesDirectory(filesDir), name)
        if (!Files.isRegularFile(path.toPath(), NOFOLLOW_LINKS)) return null
        return parseGame(id, path, data.getProperty("info") ?: return null)
    }

    private fun parseGame(id: String, media: File, json: String): ArcadeGame? {
        val info = MiniJson.parse(json, strict = true) as? Map<*, *> ?: return null
        val title = (info["title"] as? String)?.takeIf { it.isNotBlank() } ?: return null
        val board = (info["board"] as? String)?.takeIf { it.isNotBlank() } ?: return null
        val buttons = (info["buttons"] as? Long)?.takeIf { it in 0L..6L } ?: return null
        val players = (info["players"] as? Long)?.takeIf { it in 1L..MAX_ARCADE_PLAYERS.toLong() } ?: return null
        return ArcadeGame(id, media.absolutePath, title, board, buttons.toInt(), players.toInt())
    }

    private fun validName(name: String) =
        name.isNotBlank() && !name.startsWith('.') && name.toByteArray().size <= 255 &&
            name.none { it == '/' || it == '\\' || it == ':' || it.isISOControl() } &&
            (name.endsWith(".zip") || name.endsWith(".lgarc") || name in firmware)

    /** Copy first, then check the bytes with the same core that launches the game. */
    @Synchronized
    fun importFile(
        filesDir: File,
        displayName: String,
        input: InputStream,
        inspect: (String) -> String,
        validateFirmware: (String) -> Unit,
    ): Imported {
        val name = displayName.lowercase()
        require(validName(name)) { uiText(R.string.arcade_ui_invalid_archive) }
        val limit = firmware[name] ?: if (name.endsWith(".lgarc")) 256L * 1024 + 64 else MAX_ARCHIVE
        val games = gamesDirectory(filesDir)
        Files.createDirectories(games.toPath())
        val staging = Files.createTempDirectory(games.parentFile!!.toPath(), ".import-").toFile()
        val staged = File(staging, name)
        try {
            val id = staged.outputStream().buffered().use { digest(input, limit, it) }
            if (name !in firmware) find(filesDir, id)?.let { return Imported(it, false) }
            val destination = File(games, name)
            val exists = Files.exists(destination.toPath(), NOFOLLOW_LINKS)
            if (exists) {
                // A matching unindexed copy can remain after a crash between the two moves.
                require(Files.isRegularFile(destination.toPath(), NOFOLLOW_LINKS) &&
                    destination.length() == staged.length() &&
                    destination.inputStream().use { digest(it, limit, null) } == id
                ) { uiText(R.string.arcade_ui_conflict) }
            }
            if (name in firmware) {
                validateFirmware(staged.absolutePath)
                if (!exists) Files.move(staged.toPath(), destination.toPath())
                return Imported(null, !exists)
            }

            // Inspect at the final location so companion ZIPs and firmware are visible. The
            // player cannot discover this game until the complete index record is published.
            if (!exists) Files.move(staged.toPath(), destination.toPath())
            var committed = false
            try {
                val json = inspect(destination.absolutePath)
                val game = parseGame(id, destination, json) ?: error(uiText(R.string.arcade_ui_game_error))
                val record = File(staging, id + RECORD_SUFFIX)
                try {
                    record.outputStream().use {
                        Properties().apply {
                            setProperty("name", name)
                            setProperty("info", json)
                        }.store(it, null)
                    }
                    Files.createDirectories(index(filesDir).toPath())
                    Files.move(record.toPath(), File(index(filesDir), record.name).toPath())
                    committed = true
                    return Imported(game, true)
                } finally {
                    record.delete()
                }
            } finally {
                if (!committed && !exists) destination.delete()
            }
        } finally {
            staged.delete()
            staging.delete()
        }
    }

    private fun digest(input: InputStream, limit: Long, output: java.io.OutputStream?): String {
        val hash = MessageDigest.getInstance("SHA-256")
        val chunk = ByteArray(64 * 1024)
        var total = 0L
        while (true) {
            val count = input.read(chunk)
            if (count < 0) break
            total += count
            require(total <= limit) { uiText(R.string.arcade_ui_too_large) + (limit / 1024) + " KiB" }
            hash.update(chunk, 0, count)
            output?.write(chunk, 0, count)
        }
        require(total > 0) { uiText(R.string.arcade_ui_empty_file) }
        return hash.digest().joinToString("") { "%02x".format(it) }
    }
}
