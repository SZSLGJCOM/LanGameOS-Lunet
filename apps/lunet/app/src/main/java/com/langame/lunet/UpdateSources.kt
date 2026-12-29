package com.langame.lunet

import android.content.Context
import android.net.ConnectivityManager
import android.net.Uri
import android.provider.DocumentsContract
import java.io.File
import java.io.FileNotFoundException
import java.io.InputStream
import java.net.URI
import java.net.URL
import java.util.Locale

/** A completed package is better evidence than a small feed response on the same network. */
internal class DownloadRoutes {
    private var network: Long? = null
    private var provider: String? = null
    private var fromPackage = false

    @Synchronized
    fun remember(network: Long?, url: String, downloaded: Boolean) {
        if (network == null || !UpdateProtocol.https(url)) return
        if (this.network == network && fromPackage && !downloaded) return
        this.network = network
        provider = UpdateProtocol.provider(url)
        fromPackage = downloaded
    }

    @Synchronized
    fun order(urls: List<String>, network: Long?, country: String): List<String> {
        val preferred = provider.takeIf { network == this.network }
        val regional = if (country == "CN") "gitcode.com" else "github.com"
        val first = preferred?.let { name -> urls.firstOrNull { UpdateProtocol.provider(it) == name } }
            ?: urls.firstOrNull { UpdateProtocol.provider(it) == regional }
        if (first == null || first == urls.firstOrNull()) return urls
        return listOf(first) + (urls - first)
    }
}

internal object UpdateSources {
    const val AUTO = "auto"
    const val CUSTOM = "custom"
    const val FOLDER = "folder"
    const val CONFIG = "lunet-update/config.json"
    val routes = DownloadRoutes()

    fun network(context: Context) = context.getSystemService(ConnectivityManager::class.java)?.activeNetwork?.networkHandle

    fun prefs(context: Context) = context.getSharedPreferences("lunet.updates", Context.MODE_PRIVATE)
    fun channel(context: Context, config: UpdateConfig) = config.channel(prefs(context).getString("channel", null))
    fun mode(context: Context) = when (prefs(context).getString("source", null)) {
        FOLDER -> FOLDER
        CUSTOM -> CUSTOM
        else -> AUTO
    }
    fun folder(context: Context) = if (mode(context) == FOLDER) prefs(context).getString(FOLDER, null)?.let(Uri::parse) else null

    fun config(context: Context): UpdateConfig? {
        val input = try { context.assets.open(CONFIG) } catch (_: FileNotFoundException) { return null }
        return input.use {
            UpdateProtocol.config(UpdateTransfer.readDocument(it).decodeToString(throwOnInvalidSequence = true))
        }
    }

    fun mirror(value: String): String {
        val base = value.trim().trimEnd('/')
        require(UpdateProtocol.https(base) && URI(base).rawQuery == null)
        return base
    }

    fun select(context: Context, mode: String, value: String? = null) {
        val previous = folder(context)
        val editor = prefs(context).edit().putString("source", mode)
        if (mode == CUSTOM) editor.putString(CUSTOM, mirror(requireNotNull(value)))
        if (mode == FOLDER) editor.putString(FOLDER, requireNotNull(value)) else editor.remove(FOLDER)
        editor.apply()
        if (previous != null && previous.toString() != value) {
            try {
                context.contentResolver.releasePersistableUriPermission(previous, android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION)
            } catch (_: SecurityException) {
                // The picker may already have revoked the old grant.
            }
        }
    }

    fun order(context: Context, urls: List<String>, network: Long?): List<String> {
        if (urls.isEmpty() || !urls.all { UpdateProtocol.https(it) }) return urls
        if (mode(context) == CUSTOM) {
            val custom = prefs(context).getString(CUSTOM, null) ?: return urls
            val name = runCatching { UpdateProtocol.fileName(urls.first()) }.getOrNull() ?: return urls
            return (listOf("$custom/$name") + urls).distinct()
        }
        return routes.order(urls, network, GuestLanguage.systemLocale(context).country)
    }

    fun allowed(context: Context, config: UpdateConfig, address: String): Boolean {
        if (config.allows(address)) return true
        if (mode(context) != CUSTOM || !UpdateProtocol.https(address)) return false
        val base = prefs(context).getString(CUSTOM, null) ?: return false
        return URI(base).host.equals(URI(address).host, ignoreCase = true)
    }

    fun allowsRedirect(context: Context, urls: List<String>, target: URL): Boolean {
        val config = config(context) ?: return false
        return urls.isNotEmpty() && urls.all { allowed(context, config, it) } && allowed(context, config, target.toString())
    }

    /** Read only an exact child, never accept paths or a document URI from the downloaded catalog. */
    fun child(context: Context, tree: Uri, name: String): InputStream {
        require(name.isNotBlank() && '/' !in name && '\\' !in name && name !in setOf(".", ".."))
        val resolver = context.contentResolver
        val children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree))
        val columns = arrayOf(DocumentsContract.Document.COLUMN_DISPLAY_NAME, DocumentsContract.Document.COLUMN_DOCUMENT_ID)
        val document = resolver.query(children, columns, null, null, null)?.use { cursor ->
            var id: String? = null
            while (cursor.moveToNext()) {
                if (cursor.getString(0) == name) {
                    check(id == null) { uiText(R.string.update_duplicate_files) }
                    id = cursor.getString(1)
                }
            }
            id
        } ?: error(uiText(R.string.update_missing_file, name))
        return checkNotNull(resolver.openInputStream(DocumentsContract.buildDocumentUriUsingTree(tree, document))) {
            uiText(R.string.update_unreadable_file)
        }
    }

    fun fromFolder(
        context: Context, urls: List<String>, part: File, offset: Long, total: Long, partSize: Long?,
        cancelled: () -> Boolean, progress: (Long, Long) -> Unit,
    ): Boolean {
        val tree = folder(context) ?: return false
        val name = UpdateProtocol.fileName(urls.first())
        val chunk = partSize ?: total
        require(chunk > 0 && offset in 0..total)
        val transfer = UpdateTransfer({ false }, cancelled)
        var start = offset
        while (start < total) {
            val index = start / chunk
            val end = minOf((index + 1) * chunk, total)
            val suffix = if (partSize == null) "" else String.format(Locale.ROOT, ".part%04d", index + 1)
            child(context, tree, name + suffix).use { input ->
                transfer.copy(input, part, start, end, skip = start % chunk) { progress(it, total) }
            }
            start = end
        }
        return true
    }
}
