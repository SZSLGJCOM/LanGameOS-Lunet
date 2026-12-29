package com.langame.lunet

import android.content.ContentValues
import android.content.Context
import android.content.ContextWrapper
import android.content.pm.ProviderInfo
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileNotFoundException
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

/** Exercise both per-file URI grants in a temporary cache, separate from the user's files. */
internal class DiagnosticShareProviderContractTest {
    fun verify(context: Context) {
        val cacheRoot = uniqueCacheRoot()
        try {
            val isolated = object : ContextWrapper(context) {
                override fun getCacheDir(): File = cacheRoot
            }
            verifyUpdateGrant(isolated)
            val authority = DiagnosticShareProvider.authority(isolated)
            val shareDirectory = DiagnosticShareProvider.shareDirectory(isolated)
            check(shareDirectory.mkdirs()) { "isolated share directory was not created" }
            check(underRoot(shareDirectory, cacheRoot)) { "share directory left the isolated root" }

            val legalName = LEGAL_FIXTURE_NAME
            val legalFile = shareDirectory.resolve(legalName)
            val escapedFile = cacheRoot.resolve(ESCAPE_DIR).resolve(legalName)
            val siblingFile = cacheRoot.resolve(legalName)
            check(requireNotNull(escapedFile.parentFile).mkdirs()) { "isolated escape directory was not created" }
            check(!underRoot(escapedFile, shareDirectory)) { "escape fixture placed in diagnostic-share" }
            check(!underRoot(siblingFile, shareDirectory)) { "sibling fixture placed in diagnostic-share" }

            val zipBytes = syntheticZip(PAYLOAD_SHARE)
            val escapeBytes = syntheticZip(PAYLOAD_ESCAPE)
            val siblingBytes = syntheticZip(PAYLOAD_SIBLING)
            check(!escapeBytes.contentEquals(zipBytes) && !siblingBytes.contentEquals(zipBytes))
            legalFile.writeBytes(zipBytes)
            escapedFile.writeBytes(escapeBytes)
            siblingFile.writeBytes(siblingBytes)

            val provider = attachedProvider(isolated)
            val legalUri = shareUri(authority, legalName)
            verifyLegalReadOnlyShare(provider, legalUri, legalName, zipBytes, shareDirectory, legalFile)
            verifyWrongAuthority(provider, isolated.packageName, legalName)
            verifyRejectedNamesAndPaths(provider, authority, legalName, zipBytes)
            verifyWritesRejected(provider, legalUri, zipBytes)
            verifyFixtureBytes(escapedFile, escapeBytes, "escape fixture")
            verifyFixtureBytes(siblingFile, siblingBytes, "sibling fixture")
            verifyMissingShare(provider, legalUri, legalFile, zipBytes)
        } finally {
            check(cacheRoot.name.startsWith("lunet-diag-share-contract-")) {
                "refusing to delete a directory that is not the unique fixture root"
            }
            cacheRoot.deleteRecursively()
        }
    }

    private fun verifyUpdateGrant(context: Context) {
        val authority = context.packageName + ".updates"
        val provider = UpdateApkProvider().apply {
            attachInfo(context, ProviderInfo().apply { this.authority = authority })
        }
        val directory = File(context.cacheDir, "updates").apply { check(mkdir()) }
        val bytes = "verified update".toByteArray()
        val apk = File(directory, UpdateProtocol.sha(bytes) + ".apk").apply { writeBytes(bytes) }
        val uri = shareUri(authority, apk.name)
        check(provider.getType(uri) == "application/vnd.android.package-archive")
        check(readShare(provider, uri).contentEquals(bytes))
        check(runCatching { provider.openFile(uri, "rw").close() }.exceptionOrNull() is SecurityException)
        val catalog = File(directory, apk.nameWithoutExtension + ".json").apply { writeBytes(bytes) }
        for (other in listOf(shareUri(authority, catalog.name), shareUri(authority, "../" + apk.name),
            shareUri(DiagnosticShareProvider.authority(context), apk.name))) {
            check(runCatching { readShare(provider, other) }.exceptionOrNull() is FileNotFoundException)
        }
        apk.writeBytes(ByteArray(bytes.size))
        check(runCatching { readShare(provider, uri) }.exceptionOrNull() is FileNotFoundException)
    }

    private fun uniqueCacheRoot(): File {
        val marker = File.createTempFile("lunet-diag-share-contract-", ".tmp")
        val root = File(marker.parentFile, "${marker.name}-root")
        check(marker.delete()) { "could not convert the temp marker into a directory" }
        check(root.mkdirs()) { "could not create the isolated cache root" }
        return root.canonicalFile
    }

    private fun attachedProvider(isolated: Context): DiagnosticShareProvider {
        val provider = DiagnosticShareProvider()
        val info = ProviderInfo().apply {
            authority = DiagnosticShareProvider.authority(isolated)
            exported = false
            grantUriPermissions = true
        }
        provider.attachInfo(isolated, info)
        return provider
    }

    private fun verifyLegalReadOnlyShare(
        provider: DiagnosticShareProvider,
        uri: Uri,
        legalName: String,
        zipBytes: ByteArray,
        shareDirectory: File,
        legalFile: File,
    ) {
        assertPublicMime(provider, uri, "legal share")
        provider.query(uri, null, null, null, null).use { cursor ->
            check(cursor.moveToFirst() && cursor.count == 1)
            check(cursor.getString(cursor.getColumnIndexOrThrow(OpenableColumns.DISPLAY_NAME)) == legalName)
            check(cursor.getLong(cursor.getColumnIndexOrThrow(OpenableColumns.SIZE)) == zipBytes.size.toLong())
        }
        check(readShare(provider, uri).contentEquals(zipBytes)) { "legal openFile(r) did not return the synthetic ZIP" }
        val canonical = legalFile.canonicalFile
        check(canonical.isFile)
        check(canonical.parentFile == shareDirectory.canonicalFile) {
            "legal share file left diagnostic-share"
        }
        check(underRoot(canonical, shareDirectory))
    }

    private fun verifyWrongAuthority(provider: DiagnosticShareProvider, packageName: String, legalName: String) {
        val wrong = listOf(
            "$packageName.diagnostic",
            "$packageName.Diagnostics",
            "$packageName.diagnostics.",
            "$packageName.diagnostics.share",
            "$packageName.fileprovider",
            packageName,
            "com.example.diagnostics",
            "android.diagnostics",
            "",
        )
        for (authority in wrong) {
            val uri = Uri.Builder().scheme("content").authority(authority).appendPath(legalName).build()
            assertQueryAndOpenRejected(provider, uri, "wrong authority $authority")
        }
    }

    private fun verifyRejectedNamesAndPaths(
        provider: DiagnosticShareProvider,
        authority: String,
        legalName: String,
        zipBytes: ByteArray,
    ) {
        val illegalNames = listOf(
            "lunet-diagnostics.zip",
            "lunet-diagnostics-19900101-000000.ZIP",
            "lunet-diagnostics-19900101-000000.Zip",
            "LUNET-DIAGNOSTICS-19900101-000000.zip",
            "lunet-diagnostics-19900101-000000.zip.bak",
            "lunet-diagnostics-19900101-000000.zip.exe",
            "lunet-diagnostics-19900101-00000.zip",
            "lunet-diagnostics-19900101-0000000.zip",
            "lunet-diagnostics-199011-000000.zip",
            "lunet-diagnostics-199001010-000000.zip",
            "lunet-diagnostics-19900101_000000.zip",
            "lunet-diagnostics-1990-0101-000000.zip",
            "lunet-diagnostics-abcdefgh-ijklmn.zip",
            "x-lunet-diagnostics-19900101-000000.zip",
            "lunet-diagnostics-19900101-000000.zip ",
            " lunet-diagnostics-19900101-000000.zip",
            ".",
            "..",
            "lunet-diagnostics-19900101-000000.zip\u0000.txt",
        )
        for (name in illegalNames) {
            assertQueryAndOpenRejected(provider, shareUri(authority, name), "illegal name $name")
        }
        for (raw in listOf(
            "content://$authority/lunet-diagnostics-19900101-000000.zip%00.txt",
            "content://$authority/lunet-diagnostics-19900101-000000%2ezip.bak",
        )) {
            assertQueryAndOpenRejected(provider, Uri.parse(raw), "encoded name $raw")
        }

        // Traversal and encoding variants must not escape diagnostic-share. A
        // URI normalizer may collapse some of these to the legal single-segment
        // share; that is acceptable only when the exact synthetic share bytes
        // are returned. query/open rejection is required otherwise.
        val parsed = listOf(
            "content://$authority/../$legalName",
            "content://$authority/..%2F$legalName",
            "content://$authority/%2e%2e/$legalName",
            "content://$authority/%2e%2e%2f$legalName",
            "content://$authority/%2E%2E%2F$legalName",
            "content://$authority/..%5C$legalName",
            "content://$authority/..\\$legalName",
            "content://$authority/....//$legalName",
            "content://$authority/./$legalName",
            "content://$authority/diagnostic-share/$legalName",
            "content://$authority/$legalName/extra",
            "content://$authority/foo/$legalName",
            "content://$authority/$legalName/..",
            "content://$authority//$legalName",
            "content://$authority/$legalName/../../$ESCAPE_DIR/$legalName",
            "content://$authority/%2F$legalName",
            "content://$authority/$legalName%2f..%2f..%2f$ESCAPE_DIR%2f$legalName",
        )
        for (raw in parsed) {
            assertRejectedOrExactShare(provider, Uri.parse(raw), zipBytes, "parsed $raw")
        }
        val built = listOf(
            Uri.Builder().scheme("content").authority(authority).appendPath("..").appendPath(legalName).build(),
            Uri.Builder().scheme("content").authority(authority).appendEncodedPath("%2e%2e/$legalName").build(),
            Uri.Builder().scheme("content").authority(authority).appendEncodedPath("..%2F$legalName").build(),
            Uri.Builder().scheme("content").authority(authority).appendPath(legalName).appendPath("extra").build(),
            Uri.Builder().scheme("content").authority(authority).appendPath("diagnostic-share").appendPath(legalName).build(),
            Uri.Builder().scheme("content").authority(authority)
                .appendPath(legalName).appendPath("..").appendPath("..")
                .appendPath(ESCAPE_DIR).appendPath(legalName).build(),
        )
        for (uri in built) {
            assertRejectedOrExactShare(provider, uri, zipBytes, "built $uri")
        }
    }

    private fun verifyWritesRejected(provider: DiagnosticShareProvider, uri: Uri, zipBytes: ByteArray) {
        val values = ContentValues().apply { put("display_name", LEGAL_FIXTURE_NAME) }
        val insert = runCatching { provider.insert(uri, values) }
        check(insert.exceptionOrNull() is UnsupportedOperationException) {
            "insert expected UnsupportedOperationException, got ${insert.exceptionOrNull() ?: insert.getOrNull()}"
        }
        val update = runCatching { provider.update(uri, values, null, null) }
        check(update.exceptionOrNull() is UnsupportedOperationException) {
            "update expected UnsupportedOperationException, got ${update.exceptionOrNull() ?: update.getOrNull()}"
        }
        val delete = runCatching { provider.delete(uri, null, null) }
        check(delete.exceptionOrNull() is UnsupportedOperationException) {
            "delete expected UnsupportedOperationException, got ${delete.exceptionOrNull() ?: delete.getOrNull()}"
        }
        for (mode in listOf("w", "wt", "wa", "rw", "rwt", "rws")) {
            val open = runCatching { provider.openFile(uri, mode)?.close() }
            check(open.exceptionOrNull() is SecurityException) {
                "openFile($mode) expected SecurityException, got ${open.exceptionOrNull() ?: "success"}"
            }
        }
        check(readShare(provider, uri).contentEquals(zipBytes)) {
            "write rejection mutated or replaced the synthetic share ZIP"
        }
    }

    private fun verifyMissingShare(
        provider: DiagnosticShareProvider,
        uri: Uri,
        legalFile: File,
        zipBytes: ByteArray,
    ) {
        check(legalFile.isFile && legalFile.readBytes().contentEquals(zipBytes))
        check(legalFile.delete()) { "failed to remove the isolated legal fixture" }
        try {
            assertQueryAndOpenRejected(provider, uri, "missing legal share")
        } finally {
            legalFile.writeBytes(zipBytes)
        }
        check(readShare(provider, uri).contentEquals(zipBytes))
    }

    private fun assertPublicMime(provider: DiagnosticShareProvider, uri: Uri, label: String) {
        check(provider.getType(uri) == DiagnosticPackage.MIME_TYPE) {
            "$label getType should be the public ZIP MIME, got ${provider.getType(uri)}"
        }
    }

    private fun assertQueryAndOpenRejected(provider: DiagnosticShareProvider, uri: Uri, label: String) {
        val query = runCatching { provider.query(uri, null, null, null, null)?.close() }
        check(query.exceptionOrNull() is FileNotFoundException) {
            "$label query expected FileNotFoundException, got ${query.exceptionOrNull() ?: "success"}"
        }
        val open = runCatching { provider.openFile(uri, "r")?.close() }
        check(open.exceptionOrNull() is FileNotFoundException) {
            "$label openFile(r) expected FileNotFoundException, got ${open.exceptionOrNull() ?: "success"}"
        }
        assertPublicMime(provider, uri, label)
    }

    private fun assertRejectedOrExactShare(
        provider: DiagnosticShareProvider,
        uri: Uri,
        zipBytes: ByteArray,
        label: String,
    ) {
        val query = runCatching { provider.query(uri, null, null, null, null) }
        val open = runCatching { readShare(provider, uri) }
        assertPublicMime(provider, uri, label)
        if (open.isSuccess) {
            check(open.getOrThrow().contentEquals(zipBytes)) {
                "$label openFile(r) escaped diagnostic-share and returned a non-share payload"
            }
            query.getOrThrow().use { cursor ->
                check(cursor.moveToFirst())
                check(cursor.getString(cursor.getColumnIndexOrThrow(OpenableColumns.DISPLAY_NAME)) == LEGAL_FIXTURE_NAME)
                check(cursor.getLong(cursor.getColumnIndexOrThrow(OpenableColumns.SIZE)) == zipBytes.size.toLong())
            }
            return
        }
        query.getOrNull()?.close()
        check(query.exceptionOrNull() is FileNotFoundException) {
            "$label query expected FileNotFoundException or exact share, got ${query.exceptionOrNull() ?: "success"}"
        }
        check(open.exceptionOrNull() is FileNotFoundException) {
            "$label openFile(r) expected FileNotFoundException or exact share, got ${open.exceptionOrNull()}"
        }
    }

    private fun verifyFixtureBytes(file: File, expected: ByteArray, label: String) {
        check(file.isFile && file.readBytes().contentEquals(expected)) { "$label was mutated" }
    }

    private fun readShare(provider: ReadOnlyFileProvider, uri: Uri): ByteArray {
        return ParcelFileDescriptor.AutoCloseInputStream(provider.openFile(uri, "r")).use { it.readBytes() }
    }

    private fun shareUri(authority: String, name: String): Uri {
        return Uri.Builder().scheme("content").authority(authority).appendPath(name).build()
    }

    private fun underRoot(file: File, root: File): Boolean {
        val child = file.canonicalFile.path
        val parent = root.canonicalFile.path
        return child == parent || child.startsWith(parent + File.separator)
    }

    private fun syntheticZip(payload: String): ByteArray {
        val output = ByteArrayOutputStream()
        ZipOutputStream(output).use { zip ->
            zip.putNextEntry(ZipEntry("fixture.txt"))
            zip.write(payload.toByteArray(Charsets.UTF_8))
            zip.closeEntry()
        }
        return output.toByteArray()
    }

    private companion object {
        const val LEGAL_FIXTURE_NAME = "lunet-diagnostics-19900101-000000.zip"
        const val ESCAPE_DIR = "lunet-diag-share-contract-isolation"
        const val PAYLOAD_SHARE = "lunet-diag-share-contract-share-19900101"
        const val PAYLOAD_ESCAPE = "lunet-diag-share-contract-escape-19900101"
        const val PAYLOAD_SIBLING = "lunet-diag-share-contract-sibling-19900101"
    }
}
