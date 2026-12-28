package com.langame.lunet

import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import java.io.File
import java.io.InputStream
import java.io.OutputStream
import java.util.UUID
import org.json.JSONObject

/** The picker grants one tree. No conversion from provider URI to a local path. */
internal class SaveTree(private val resolver: ContentResolver, private val tree: Uri) : SaveDirectory {
    private val root = DocumentsContract.getTreeDocumentId(tree)
    private fun document(id: String) = DocumentsContract.buildDocumentUriUsingTree(tree, id)
    private val children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, root)

    private fun listing(): List<Pair<String, String>> {
        val columns = arrayOf(Document.COLUMN_DISPLAY_NAME, Document.COLUMN_DOCUMENT_ID)
        return checkNotNull(resolver.query(children, columns, null, null, null)) { uiText(R.string.saves_sync_folder_unavailable) }.use { cursor ->
            val name = cursor.getColumnIndexOrThrow(columns[0])
            val id = cursor.getColumnIndexOrThrow(columns[1])
            val rows = mutableListOf<Pair<String, String>>()
            while (cursor.moveToNext()) {
                require(rows.size < 4096 && !cursor.isNull(name) && !cursor.isNull(id)) { uiText(R.string.saves_sync_dedicated_folder) }
                rows += cursor.getString(name) to cursor.getString(id)
            }
            check(!cursor.extras.getBoolean(DocumentsContract.EXTRA_LOADING) &&
                cursor.extras.getString(DocumentsContract.EXTRA_ERROR) == null) { uiText(R.string.saves_sync_loading) }
            rows
        }
    }

    override fun names() = listing().map { it.first }

    override fun open(name: String): InputStream {
        val row = requireNotNull(listing().singleOrNull { it.first == name }) { uiText(R.string.saves_sync_version_changed) }
        return checkNotNull(resolver.openInputStream(document(row.second))) { uiText(R.string.saves_sync_read_failed) }
    }

    override fun publish(name: String, write: (OutputStream) -> Unit, verify: (InputStream) -> Unit) {
        val prior = listing()
        check(prior.none { it.first == name }) { uiText(R.string.saves_sync_already_exists) }
        val temporary = "upload-" + UUID.randomUUID() + ".zip"
        val uri = checkNotNull(DocumentsContract.createDocument(resolver, document(root), "application/zip", temporary)) {
            uiText(R.string.saves_sync_create_failed)
        }
        val id = DocumentsContract.getDocumentId(uri)
        check(id != root && prior.none { it.second == id } && uri.authority == tree.authority) { uiText(R.string.saves_sync_existing_file) }
        // Never overwrite a committed document. An interrupted upload has an unrelated
        // temporary name. Never delete a URI if the provider's rename outcome is unknown.
        checkNotNull(resolver.openOutputStream(uri, "wt")) { uiText(R.string.saves_sync_write_failed) }.use(write)
        checkNotNull(resolver.openInputStream(uri)) { uiText(R.string.saves_sync_read_back_failed) }.use(verify)
        checkNotNull(DocumentsContract.renameDocument(resolver, uri, name)) { uiText(R.string.saves_sync_commit_failed) }
    }
}

/** Only the application process owns these bindings. The runtime reports the game ID via
 * the existing private ContentProvider. ComponentManager serializes bindings and file I/O. */
internal object SaveSyncStorage {
    private const val PREFS = "save-sync-v1"
    private const val ACCESS = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
    private fun prefs(context: Context) = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    data class Binding(
        val title: TransferTitle, val prefix: String, val folder: String, val tree: Uri?,
        val base: SaveMirror.Base? = null, val status: String = SaveSyncStatus.Waiting.stored,
        val webDav: String? = null,
    ) {
        init { require((tree == null) != (webDav == null)) { uiText(R.string.saves_sync_invalid_access) } }

        fun encode() = JSONObject().put("source", title.source).put("id", title.id)
            .put("prefix", prefix).put("folder", folder).put("tree", tree?.toString()).put("webDav", webDav)
            .put("status", status).put("revision", base?.revision).put("local", base?.local).toString()
    }

    fun binding(context: Context, key: String): Binding? {
        val item = JSONObject(prefs(context).getString(key, null) ?: return null)
        return Binding(TransferTitle(item.getString("source"), item.getString("id")),
            item.getString("prefix"), item.getString("folder"), if (item.has("tree")) Uri.parse(item.getString("tree")) else null,
            if (item.has("revision")) SaveMirror.Base(item.getString("revision"), item.getString("local")) else null,
            item.getString("status"), if (item.has("webDav")) item.getString("webDav") else null)
    }

    fun enabled(context: Context, key: String) = prefs(context).contains(key)

    private fun update(context: Context, key: String, value: Binding?) {
        check(prefs(context).edit().putString(key, value?.encode()).commit()) { uiText(R.string.saves_sync_progress_failed) }
    }

    fun bind(context: Context, key: String, value: Binding) {
        check(!enabled(context, key)) { uiText(R.string.saves_sync_unlink_first) }
        val tree = requireNotNull(value.tree)
        require(tree.scheme == "content" && DocumentsContract.isTreeUri(tree)) { uiText(R.string.saves_sync_use_picker) }
        val resolver = context.contentResolver
        resolver.takePersistableUriPermission(tree, ACCESS)
        try {
            update(context, key, value)
        } catch (failure: Exception) {
            releaseIfUnused(context, tree)
            throw failure
        }
    }

    private fun scope(key: String, title: TransferTitle, prefix: String, folder: String) =
        listOf(key, title.source, title.id, prefix, folder).joinToString("\u0000")

    fun bindWebDav(context: Context, key: String, title: TransferTitle, prefix: String, folder: String,
                   login: SaveDavLogin, active: () -> Boolean) {
        check(!enabled(context, key)) { uiText(R.string.saves_sync_unlink_first) }
        SaveWebDav.transfer {
            SaveWebDav(login, title, folder, context.cacheDir, active).checkWritable()
            val encrypted = SaveDavVault.seal(login, scope(key, title, prefix, folder))
            check(active()) { uiText(R.string.saves_sync_connection_stopped) }
            update(context, key, Binding(title, prefix, folder, tree = null, webDav = encrypted))
        }
    }

    fun forget(context: Context, key: String) {
        val prior = binding(context, key) ?: return
        update(context, key, null)
        prior.tree?.let { releaseIfUnused(context, it) }
    }

    private fun releaseIfUnused(context: Context, tree: Uri) {
        if (prefs(context).all.keys.any { binding(context, it)?.tree == tree }) return
        // Local game libraries can retain read access to the same tree.
        val readElsewhere = tree.toString() in LocalGameStore(context).folderUris()
        val flags = if (readElsewhere) Intent.FLAG_GRANT_WRITE_URI_PERMISSION else ACCESS
        try {
            context.contentResolver.releasePersistableUriPermission(tree, flags)
        } catch (_: SecurityException) {
            // The provider may already have revoked it.
        }
    }

    fun sync(context: Context, key: String, choice: SaveMirror.Choice? = null, uploadOnly: Boolean = false,
             active: () -> Boolean = { true }): SaveMirror.Outcome {
        val binding = checkNotNull(binding(context, key)) { uiText(R.string.saves_sync_disabled) }
        try {
            val outcome = RuntimeDataLease.acquire(context.filesDir).use {
                check(LinuxSessionService.currentHandle() == 0L) { uiText(R.string.saves_sync_exit_first) }
                val kind = if (binding.title.source == "steam") "steam" else "vkcube"
                val config = ComponentManager.gameConfig(context, kind, key).getJSONObject("config")
                val expected = if (config.optBoolean("separatePrefix")) "$kind.games/$key" else kind
                check(binding.prefix == expected) { uiText(R.string.saves_point_prefix_changed) }
                val root = File(ComponentManager.root(context).canonicalFile, "prefixes/$expected")
                val backups = File(context.filesDir, "save-backups/$kind-$key/$expected")
                fun reconcile(directory: SaveDirectory) =
                    SaveMirror(binding.title, binding.folder, root, backups, context.cacheDir.canonicalFile,
                        directory, active).sync(binding.base, choice, uploadOnly)
                if (binding.tree != null) reconcile(SaveTree(context.contentResolver, binding.tree))
                else SaveWebDav.transfer {
                    val login = SaveDavVault.unseal(checkNotNull(binding.webDav),
                        scope(key, binding.title, binding.prefix, binding.folder))
                    reconcile(SaveWebDav(login, binding.title, binding.folder, context.cacheDir, active))
                }
            }
            val next = when (outcome) {
                is SaveMirror.Outcome.Done -> binding.copy(base = outcome.base, status = outcome.status.stored)
                is SaveMirror.Outcome.Conflict -> binding.copy(status = outcome.status.stored)
            }
            update(context, key, next)
            return outcome
        } catch (error: Exception) {
            update(context, key, binding.copy(status = SaveSyncStatus.Incomplete.stored))
            throw error
        }
    }
}
