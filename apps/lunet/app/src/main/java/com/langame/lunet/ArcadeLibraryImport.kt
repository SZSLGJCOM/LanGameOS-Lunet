package com.langame.lunet

import android.content.ContentResolver
import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import java.io.IOException

/** The selected documents are copied while their transient read grants are valid. */
internal class ArcadeLibraryImport(private val app: Context) {
    data class Report(
        val summary: String,
        val issues: List<String>,
        val firstGameId: String?,
    )

    private val resolver = app.contentResolver

    /** Install companions before games even when the picker returned them last. */
    fun run(selection: List<Uri>): Report {
        val issues = mutableListOf<String>()
        val unreadable = uiText(R.string.arcade_library_unreadable)
        if (selection.isEmpty()) issues += unreadable
        val documents = selection.mapNotNull { uri ->
            val name = try {
                displayName(uri)
            } catch (_: RuntimeException) {
                null // A document provider may revoke access or disappear between pick and query.
            }
            if (name == null) { issues += unreadable; null } else name to uri
        }.sortedBy { (name, _) -> !ArcadeLibrary.isFirmware(name) }

        var games = 0
        var firmware = 0
        var duplicates = 0
        var firstAddedId: String? = null
        var firstExistingId: String? = null
        for ((name, uri) in documents) {
            try {
                val result = resolver.openInputStream(uri)?.use {
                    ArcadeLibrary.importFile(app.filesDir, name, it, ArcadeNative::inspect, ArcadeNative::validateFirmware)
                } ?: throw IOException(unreadable)
                if (!result.added) {
                    duplicates++
                    if (firstExistingId == null) firstExistingId = result.game?.id
                } else if (result.game == null) {
                    firmware++
                } else {
                    games++
                    if (firstAddedId == null) firstAddedId = result.game.id
                }
            } catch (_: LinkageError) {
                issues += name + " · " + uiText(R.string.arcade_library_core_error)
            } catch (error: Exception) {
                val reason = when (error) {
                    is SecurityException -> unreadable
                    else -> error.message?.replace(app.filesDir.absolutePath, "")?.take(300) ?: unreadable
                }
                issues += name.take(120) + " · " + reason
            }
        }
        val summary = buildList {
            if (games > 0) add(uiText(R.string.arcade_library_new_games, games))
            if (firmware > 0) add(uiText(R.string.arcade_library_new_firmware, firmware))
            if (duplicates > 0) add(uiText(R.string.arcade_library_duplicates, duplicates))
        }.joinToString(" · ")
        return Report(summary, issues, firstAddedId ?: firstExistingId)
    }

    private fun displayName(uri: Uri): String? {
        if (uri.scheme != ContentResolver.SCHEME_CONTENT) return null
        return resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
            if (it.moveToFirst()) it.getString(it.getColumnIndexOrThrow(OpenableColumns.DISPLAY_NAME)) else null
        }
    }
}
