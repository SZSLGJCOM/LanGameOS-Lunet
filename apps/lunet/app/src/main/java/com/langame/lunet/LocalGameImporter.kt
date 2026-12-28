package com.langame.lunet

import android.content.ContentResolver
import android.content.Context
import android.net.Uri
import android.os.Environment
import android.provider.DocumentsContract
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.io.InputStream

/** SAF documents and the install volume used by one import. Call from a worker thread. */
internal class LocalGameImporter(private val context: Context) {
    // Pin the volume for both the duplicate check and the copy.
    val base: File? by lazy {
        val volume = runCatching { StorageVolumes.importBase(context) }.getOrNull()
            ?: runCatching { context.getExternalFilesDir(null) }.getOrNull() ?: return@lazy null
        volume.takeIf {
            runCatching { Environment.getExternalStorageState(it) == Environment.MEDIA_MOUNTED }.getOrDefault(false)
        }
    }

    fun node(treeUri: Uri): ImportNode {
        val id = DocumentsContract.getTreeDocumentId(treeUri)
        val resolver = context.contentResolver
        val uri = DocumentsContract.buildDocumentUriUsingTree(treeUri, id)
        val cursor = resolver.query(uri, arrayOf(COL_NAME, COL_MIME, COL_SIZE), null, null, null)
            ?: throw IOException(uiText(R.string.files_folder_unreadable))
        return cursor.use {
            if (!it.moveToFirst()) throw IOException(uiText(R.string.files_folder_missing))
            SafImportNode(resolver, treeUri, id, it.getString(0) ?: id, it.getString(1) == DocumentsContract.Document.MIME_TYPE_DIR,
                if (it.isNull(2)) -1 else it.getLong(2))
        }
    }

    /** A document of a granted SAF tree. */
    private class SafImportNode(
        private val resolver: ContentResolver,
        private val tree: Uri,
        private val documentId: String,
        override val name: String,
        override val isDirectory: Boolean,
        override val size: Long,
    ) : ImportNode {
        override fun children(): List<ImportNode> {
            val uri = DocumentsContract.buildChildDocumentsUriUsingTree(tree, documentId)
            val cursor = resolver.query(uri, arrayOf(COL_ID, COL_NAME, COL_MIME, COL_SIZE), null, null, null)
                ?: throw IOException(uiText(R.string.files_list_folder, name))
            return cursor.use {
                val out = mutableListOf<ImportNode>()
                while (it.moveToNext()) {
                    val id = it.getString(0) ?: throw IOException(uiText(R.string.files_unknown, name))
                    val child = it.getString(1)
                        ?: throw ImportFailure(ImportFailureReason.UnsafeEntry, uiText(R.string.files_unnamed, name))
                    val dir = it.getString(2) == DocumentsContract.Document.MIME_TYPE_DIR
                    out += SafImportNode(resolver, tree, id, child, dir, if (it.isNull(3)) -1 else it.getLong(3))
                }
                out.sortedBy { node -> node.name }
            }
        }

        override fun open(): InputStream =
            resolver.openInputStream(DocumentsContract.buildDocumentUriUsingTree(tree, documentId))
                ?: throw IOException(uiText(R.string.files_open, name))
    }

    companion object {
        private const val COL_ID = DocumentsContract.Document.COLUMN_DOCUMENT_ID
        private const val COL_NAME = DocumentsContract.Document.COLUMN_DISPLAY_NAME
        private const val COL_MIME = DocumentsContract.Document.COLUMN_MIME_TYPE
        private const val COL_SIZE = DocumentsContract.Document.COLUMN_SIZE

        /** Reads an Epic `.item` manifest like Rust `EpicItem::parse` (missing fields default). */
        fun parseEpicManifest(text: String): EpicManifest {
            val json = JSONObject(text)
            fun flag(key: String): Boolean? = if (json.has(key)) json.optBoolean(key, true) else null
            return EpicManifest(
                appName = json.optString("AppName"),
                installLocation = json.optString("InstallLocation"),
                mandatoryAppFolderName = json.optString("MandatoryAppFolderName"),
                incomplete = json.optBoolean("bIsIncompleteInstall", false),
                isTitle = flag("bIsApplication") != false && flag("bIsExecutable") != false,
            )
        }
    }
}
