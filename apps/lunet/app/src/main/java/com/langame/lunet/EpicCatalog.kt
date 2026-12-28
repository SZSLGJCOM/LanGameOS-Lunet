package com.langame.lunet

import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.net.URI
import java.net.URISyntaxException
import java.nio.file.DirectoryIteratorException
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.StandardCopyOption.ATOMIC_MOVE
import java.nio.file.StandardCopyOption.REPLACE_EXISTING
import java.security.MessageDigest
import java.util.Base64

/** [owned] means listed in a library snapshot. Only Epic can authorize a launch. */
internal data class EpicCatalogEntry(
    val appName: String,
    val title: String,
    val namespace: String,
    val catalogId: String,
    val coverUrl: String?,
    val owned: Boolean = false,
    val clientLibrary: Boolean = false,
) {
    val product = EpicProduct.from(namespace, catalogId, appName)

    /** A lower-priority record may fill missing art, but never supplies ownership or the title. */
    fun withArtworkFrom(other: EpicCatalogEntry?): EpicCatalogEntry =
        if (coverUrl == null && other?.coverUrl != null && product != null && product == other.product)
            copy(coverUrl = other.coverUrl) else this
}

internal data class EpicLibraryAccount(val key: String, val label: String)

internal object EpicCatalog {
    private const val CLASSIC = "drive_c/ProgramData/Epic/EpicGamesLauncher/Data/Catalog/catcache.bin"
    private const val PROD = "AppData/Local/com.epicgames.eglv2/cache/prod"
    private const val MODERN = "$PROD/catalog-cache.json"
    private val accountId = Regex("[0-9a-fA-F]{32}")
    private const val SNAPSHOT = "epic-library.bin"
    private const val FORMAT = "Lunet Epic library 1"
    private const val MAX_GAMES = 8192
    private val INVALID: String get() = uiText(R.string.epic_invalid_record)
    private val images = setOf("cdn1.epicgames.com", "cdn2.epicgames.com", "cdn2.unrealengine.com")
    private val artwork = listOf("DieselGameBoxTall", "OfferImageTall", "DieselStoreFrontTall",
        "DieselGameBox", "OfferImageWide", "DieselStoreFrontWide", "Thumbnail")

    /** Only original Epic URLs belong in a snapshot. Never keep signed links or user info. */
    fun validCover(url: String): Boolean {
        if (url.length !in 1..1024 || url.any { it.isWhitespace() || it.isISOControl() }) return false
        val uri = try { URI(url) } catch (_: URISyntaxException) { return false }
        val path = uri.path ?: return false
        return uri.scheme == "https" && uri.rawAuthority?.lowercase() in images &&
            uri.rawQuery == null && uri.rawFragment == null && path.startsWith('/') && path.length > 1 &&
            path.none { it == '\\' || it.isISOControl() } && path.split('/').none { it == ".." || it == "." }
    }

    /**
     * These two catalog files may include suggestions or items from an
     * earlier sign-in. They must never mark a game as owned or installed. Cache formats:
     * https://github.com/JosefNemec/PlayniteExtensions/tree/8da2ff8b666290c395c3072c544fd6e521252f9f/source/Libraries/EpicLibrary
     */
    fun scan(prefix: File): List<EpicCatalogEntry> {
        var games = linkedMapOf<EpicProduct, EpicCatalogEntry>()
        var remaining = 2L * EpicCatalogJson.MAX_BYTES
        fun addCache(file: File, source: EpicCatalogJson.Source) {
            if (games.size >= MAX_GAMES || remaining <= 0) return
            try {
                val path = file.toPath()
                if (!Files.isRegularFile(path, NOFOLLOW_LINKS) || file.canonicalFile != file.absoluteFile) return
                val size = Files.size(path)
                if (size !in 1L..minOf(remaining, EpicCatalogJson.MAX_BYTES.toLong())) return
                remaining -= size
                val batch = LinkedHashMap(games)
                Files.newInputStream(path, NOFOLLOW_LINKS).use { stream ->
                    EpicCatalogJson.read(stream, source) { item ->
                        val info = details(item) ?: return@read
                        for (release in item["releaseInfo"] as? List<*> ?: emptyList<Any>()) {
                            if (release !is Map<*, *> || !windows(release)) continue
                            val app = release.id("appId") ?: continue
                            val entry = info.copy(appName = app)
                            val product = requireNotNull(entry.product)
                            val existing = batch[product]
                            if (existing != null) batch[product] = existing.withArtworkFrom(entry)
                            else if (batch.size < MAX_GAMES) batch[product] = entry
                        }
                    }
                }
                games = batch
            } catch (_: IOException) {
                // The client can replace a cache mid-read. Installed games remain usable.
                return
            } catch (_: IllegalArgumentException) {
                // Discard this whole malformed cache, not the other catalog or the player's list.
                return
            }
        }
        for (user in EpicInstallIndex.userDirs(prefix)) addCache(File(user, MODERN), EpicCatalogJson.Source.Modern)
        addCache(File(prefix, CLASSIC), EpicCatalogJson.Source.Classic)
        return games.values.toList()
    }

    /** Account choice is local. It is not a claim about the current launcher sign-in. */
    fun accounts(prefix: File): List<EpicLibraryAccount> {
        val accounts = accountFiles(prefix).keys.toList()
        val counts = accounts.groupingBy { it.label }.eachCount()
        return accounts.mapIndexed { index, account ->
            if (counts[account.label] == 1) account
            else account.copy(label = uiText(R.string.epic_account_index, account.label, index + 1))
        }
    }

    private fun accountFiles(prefix: File): Map<EpicLibraryAccount, File> {
        val files = linkedMapOf<EpicLibraryAccount, File>()
        for (user in EpicInstallIndex.userDirs(prefix)) {
            val root = File(user, "$PROD/account")
            if (!Files.isDirectory(root.toPath(), NOFOLLOW_LINKS) || root.canonicalFile != root.absoluteFile) continue
            try {
                Files.newDirectoryStream(root.toPath()).use { dirs ->
                    for ((index, dir) in dirs.withIndex()) {
                        require(index < 1024) { uiText(R.string.epic_account_folder_large) }
                        val id = dir.fileName.toString()
                        if (!accountId.matches(id) || !Files.isDirectory(dir, NOFOLLOW_LINKS)) continue
                        val cache = dir.resolve("library-cache.json")
                        if (!Files.isRegularFile(cache, NOFOLLOW_LINKS)) continue
                        val digest = MessageDigest.getInstance("SHA-256").digest((user.name + "/" + id).encodeToByteArray())
                        val key = Base64.getUrlEncoder().withoutPadding().encodeToString(digest)
                        val label = uiText(R.string.epic_account, id.takeLast(4))
                        files[EpicLibraryAccount(key, label)] = cache.toFile()
                    }
                }
            } catch (e: DirectoryIteratorException) {
                throw IOException(uiText(R.string.epic_account_folder_failed), e)
            }
        }
        return files.toSortedMap(compareBy({ it.label }, { it.key }))
    }

    /**
     * The EGLv2 library records ownership separately from the store catalog. Do not combine
     * caches or guess the active player by timestamp, including after their account disappears.
     * https://github.com/Raicuparta/rai-pal/tree/main/crates/backend/tests/fixtures/epic/modern-library-basic
     */
    fun library(prefix: File, catalog: List<EpicCatalogEntry>, accountKey: String? = null): List<EpicCatalogEntry> {
        val accounts = accountFiles(prefix)
        val selected = if (accountKey == null) accounts.keys.singleOrNull()
            else accounts.keys.singleOrNull { it.key == accountKey }
        val file = selected?.let { accounts[it] } ?: return emptyList()
        require(file.canonicalFile == file.absoluteFile && file.length() in 1L..EpicCatalogJson.MAX_BYTES.toLong()) {
            uiText(R.string.epic_cache_failed)
        }
        val metadata = catalog.associateBy { it.product }
        val games = linkedMapOf<String, EpicCatalogEntry>()
        Files.newInputStream(file.toPath(), NOFOLLOW_LINKS).use { input ->
            EpicCatalogJson.read(input, EpicCatalogJson.Source.Library) { item ->
                if (item["owned"] != true || item["recordType"] != "APPLICATION") return@read
                val app = item["appId"] as? Map<*, *> ?: return@read
                val name = app.id("appName") ?: return@read
                val namespace = app.id("namespaceId") ?: return@read
                val id = app.id("itemId") ?: return@read
                val data = metadata[EpicProduct(namespace, id, name)]
                val title = (item["title"] as? String)?.trim()?.takeIf(::validTitle) ?: data?.title ?: name
                val game = EpicCatalogEntry(name, title, namespace, id, data?.coverUrl, owned = true, clientLibrary = true)
                val prior = games.putIfAbsent(name, game)
                require(prior == null || (prior.namespace == namespace && prior.catalogId == id)) { INVALID }
                require(games.size <= MAX_GAMES) { uiText(R.string.epic_library_too_large, MAX_GAMES) }
            }
        }
        return games.values.toList()
    }

    /** Import an existing Legendary list --json export. Never persist the original JSON. */
    fun importLibrary(input: InputStream): List<EpicCatalogEntry> {
        val games = linkedMapOf<String, EpicCatalogEntry>()
        EpicCatalogJson.read(input, EpicCatalogJson.Source.Export) { row ->
            val app = row.id("app_name") ?: return@read
            val metadata = row["metadata"] as? Map<*, *> ?: return@read
            val info = details(metadata, row["app_title"] as? String) ?: return@read
            val assets = row["asset_infos"] as? Map<*, *>
            if (assets != null && assets.isNotEmpty()) {
                val win = assets["Windows"] as? Map<*, *> ?: return@read
                if (win["app_name"] != app || win["catalog_item_id"] != info.catalogId ||
                    win["namespace"] != info.namespace) return@read
            } else {
                val releases = metadata["releaseInfo"] as? List<*> ?: return@read
                if (releases.none { it is Map<*, *> && it["appId"] == app && windows(it) }) return@read
            }
            val entry = info.copy(appName = app, owned = true)
            val existing = games[app]
            require(existing == null || existing.product == entry.product) { uiText(R.string.epic_conflicting_ids) }
            games[app] = existing?.withArtworkFrom(entry) ?: entry
            require(games.size <= MAX_GAMES) { uiText(R.string.epic_library_too_large, MAX_GAMES) }
        }
        require(games.isNotEmpty()) { uiText(R.string.epic_no_games) }
        return games.values.toList()
    }

    private fun windows(release: Map<*, *>): Boolean {
        val platforms = release["platform"] ?: return true
        return platforms is List<*> && platforms.any { it == "Windows" || it == "Win64" || it == "Win32" }
    }

    private fun Map<*, *>.id(key: String) = (get(key) as? String)?.takeIf { EpicProduct.validId(it) }

    private fun validTitle(title: String) = title.length in 1..512 && title.isNotBlank() &&
        title.codePoints().noneMatch { Character.getType(it) in invalidCharacters }

    private val invalidCharacters = setOf(Character.CONTROL.toInt(), Character.FORMAT.toInt(), Character.SURROGATE.toInt())

    private fun details(item: Map<*, *>, fallback: String? = null): EpicCatalogEntry? {
        if (item["mainGameItem"] != null || (item["mainGameItemList"] as? List<*>)?.isNotEmpty() == true) return null
        val namespace = item.id("namespace") ?: return null
        val id = item.id("id") ?: return null
        val title = ((item["title"] as? String) ?: fallback)?.trim()?.takeIf(::validTitle) ?: return null
        val categories = item["categories"] as? List<*>
        if (categories?.any { ((it as? Map<*, *>)?.get("path") as? String) in excluded } == true) return null
        return EpicCatalogEntry("", title, namespace, id, image(item))
    }

    fun image(item: Map<*, *>): String? {
        val images = item["keyImages"] as? List<*> ?: return null
        return artwork.firstNotNullOfOrNull { type ->
            images.firstNotNullOfOrNull { img ->
                if (img is Map<*, *> && img["type"] == type) (img["url"] as? String)?.takeIf(::validCover)
                else null
            }
        }
    }

    private val excluded = setOf("addons", "dlc", "mods", "plugins", "assets", "editors", "engines")

    private fun validate(game: EpicCatalogEntry) {
        require(game.owned && !game.clientLibrary && validTitle(game.title) && EpicProduct.validId(game.appName) &&
            EpicProduct.validId(game.namespace) && EpicProduct.validId(game.catalogId) &&
            (game.coverUrl == null || validCover(game.coverUrl))) { INVALID }
    }

    /** The app's noBackupFilesDir contains a replaceable local snapshot, not an online account. */
    @Synchronized fun save(filesDir: File, entries: List<EpicCatalogEntry>) {
        require(entries.size in 1..MAX_GAMES && entries.distinctBy { it.appName }.size == entries.size) { INVALID }
        val target = File(filesDir, SNAPSHOT)
        val temp = File.createTempFile("epic-library-", ".tmp", filesDir)
        try {
            DataOutputStream(temp.outputStream().buffered()).use { out ->
                out.writeUTF(FORMAT)
                out.writeInt(entries.size)
                for (entry in entries) {
                    validate(entry)
                    out.writeUTF(entry.appName)
                    out.writeUTF(entry.title)
                    out.writeUTF(entry.namespace)
                    out.writeUTF(entry.catalogId)
                    out.writeUTF(entry.coverUrl.orEmpty())
                }
            }
            Files.move(temp.toPath(), target.toPath(), ATOMIC_MOVE, REPLACE_EXISTING)
        } finally {
            Files.deleteIfExists(temp.toPath())
        }
    }

    @Synchronized fun load(filesDir: File): List<EpicCatalogEntry> {
        val path = File(filesDir, SNAPSHOT).toPath()
        if (Files.notExists(path, NOFOLLOW_LINKS)) return emptyList()
        require(Files.isRegularFile(path, NOFOLLOW_LINKS)) { INVALID }
        DataInputStream(Files.newInputStream(path, NOFOLLOW_LINKS).buffered()).use { input ->
            require(input.readUTF() == FORMAT) { INVALID }
            val count = input.readInt()
            require(count in 1..MAX_GAMES) { INVALID }
            val ids = hashSetOf<String>()
            val result = List(count) {
                val game = EpicCatalogEntry(input.readUTF(), input.readUTF(), input.readUTF(), input.readUTF(),
                    input.readUTF().ifEmpty { null }, owned = true)
                validate(game)
                require(ids.add(game.appName)) { INVALID }
                game
            }
            require(input.read() == -1) { INVALID }
            return result
        }
    }

    @Synchronized fun clear(filesDir: File) {
        Files.deleteIfExists(File(filesDir, SNAPSHOT).toPath())
    }
}
