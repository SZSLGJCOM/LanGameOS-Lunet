package com.langame.lunet

import java.io.File
import java.io.IOException
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.security.MessageDigest
import java.util.Base64

/** A hint for a cold start after loss of the runtime. Only the current library supplies a launch
 * target. No executable, absolute path, display name, game state or Intent is persisted. */
@ConsistentCopyVisibility
internal data class SuspendedGame private constructor(
    val source: String, private val identity: String, val direct: Boolean,
) {
    fun findSteam(games: List<SteamGame>, defaultDir: File?): SteamGame? =
        if (source != STEAM) null else games.singleOrNull {
            it.installed && steam(it.appId, it.steamDir?.let(::File) ?: defaultDir, direct) == this
        }

    fun findTitle(rows: List<TitleRow>): TitleRow? =
        rows.singleOrNull { it.source.id == source && title(it.directTitle()) == this && HomeTitles.canLaunch(it) }

    fun save(directory: File) {
        val tmp = File.createTempFile("suspended-", ".tmp", directory)
        try {
            tmp.writeText("$source\t$identity\t$direct")
            Files.move(tmp.toPath(), File(directory, FILE).toPath(),
                StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
        } finally {
            Files.deleteIfExists(tmp.toPath())
        }
    }

    fun forget(directory: File) {
        if (read(directory) == this) Files.deleteIfExists(File(directory, FILE).toPath())
    }

    companion object {
        private const val FILE = "suspended-game-v1"
        private const val STEAM = "steam"

        private fun identity(source: String, id: String, dir: File): String {
            val bytes = listOf(source, id, dir.absolutePath).joinToString("\u0000").toByteArray()
            return Base64.getUrlEncoder().withoutPadding().encodeToString(MessageDigest.getInstance("SHA-256").digest(bytes))
        }

        fun steam(id: String?, dir: File?, direct: Boolean): SuspendedGame? {
            if (dir == null || id == null || !GameSettingsScope.isSteamAppId(id)) return null
            return SuspendedGame(STEAM, identity(STEAM, id, dir), direct)
        }

        fun title(game: DirectTitle) =
            SuspendedGame(game.source.id, identity(game.source.id, game.id, game.libraryDir), true)

        @Throws(IOException::class)
        fun read(directory: File): SuspendedGame? {
            val file = File(directory, FILE)
            if (!file.isFile || file.length() !in 1..80) return null
            val fields = file.readText().split('\t')
            if (fields.size != 3) return null
            val (source, identity, mode) = fields
            val direct = mode.toBooleanStrictOrNull() ?: return null
            if (source != STEAM && (!direct || TitleSource.fromId(source) == null)) return null
            if (!identity.matches(Regex("[A-Za-z0-9_-]{43}"))) return null
            return SuspendedGame(source, identity, direct)
        }
    }
}
