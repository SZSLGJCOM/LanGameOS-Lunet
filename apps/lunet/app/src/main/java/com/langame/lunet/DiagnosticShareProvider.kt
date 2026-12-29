package com.langame.lunet

import android.content.Context
import android.net.Uri
import java.io.File
import java.io.FileNotFoundException

class DiagnosticShareProvider : ReadOnlyFileProvider() {
    override fun getType(uri: Uri) = DiagnosticPackage.MIME_TYPE

    override fun file(uri: Uri): File {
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
