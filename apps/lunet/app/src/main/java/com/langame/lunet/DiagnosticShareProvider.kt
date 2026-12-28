package com.langame.lunet

import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import java.io.File
import java.io.FileNotFoundException

/**
 * Read-only access to the single diagnostic ZIP the user chose to share. Not exported; receivers
 * only get a per-intent read grant for that one file.
 */
class DiagnosticShareProvider : ContentProvider() {
    override fun onCreate() = true

    override fun getType(uri: Uri) = DiagnosticPackage.MIME_TYPE

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        if (mode != "r") throw SecurityException("diagnostic packages are read-only")
        return ParcelFileDescriptor.open(file(uri), ParcelFileDescriptor.MODE_READ_ONLY)
    }

    override fun query(uri: Uri, projection: Array<out String>?, selection: String?,
        selectionArgs: Array<out String>?, sortOrder: String?): Cursor {
        val file = file(uri)
        val columns = projection?.filter { it == OpenableColumns.DISPLAY_NAME || it == OpenableColumns.SIZE }
            ?.toTypedArray() ?: arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
        return MatrixCursor(columns, 1).apply {
            addRow(columns.map { if (it == OpenableColumns.DISPLAY_NAME) file.name else file.length() })
        }
    }

    override fun insert(uri: Uri, values: ContentValues?): Uri? = throw UnsupportedOperationException()
    override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<out String>?) =
        throw UnsupportedOperationException()
    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?) =
        throw UnsupportedOperationException()

    private fun file(uri: Uri): File {
        val context = context ?: throw FileNotFoundException("provider not attached")
        val name = uri.pathSegments.singleOrNull()
        if (uri.authority != authority(context) || name == null || !DiagnosticPackage.FILE_NAME.matches(name)) {
            throw FileNotFoundException("unknown diagnostic package")
        }
        val file = shareDirectory(context).resolve(name)
        if (!file.isFile) throw FileNotFoundException("diagnostic package no longer exists")
        return file
    }

    internal companion object {
        fun authority(context: Context) = "${context.packageName}.diagnostics"
        fun shareDirectory(context: Context) = File(context.cacheDir, DiagnosticPackage.SHARE_DIRECTORY)
        fun uri(context: Context, file: File): Uri =
            Uri.Builder().scheme("content").authority(authority(context)).appendPath(file.name).build()
    }
}
