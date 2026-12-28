package com.langame.lunet

import android.content.Context
import java.io.File

/**
 * The player's own edits of an imported (local / Epic) title: a display
 * [name] instead of the scanned one, and a [cover] picked from the game's own folder (a path
 * relative to the install folder, `/`-separated). Null means "as scanned". Neither touches the
 * game's files, its manifest or how it starts: launching still goes by source + id.
 */
internal data class TitleEdit(val name: String? = null, val cover: String? = null) {
    val isEmpty: Boolean get() = name == null && cover == null
}

/** Pure rules for [TitleEdit]: keys, cleaning, the cover path check and the stored form. */
internal object TitleEditRules {
    const val MAX_NAME = 64
    const val MAX_CHOICES = 60
    private const val MAX_COVER_PATH = 512
    private const val NAME = "name:"
    private const val COVER = "cover:"

    /** Same source + same id is the same game, on whichever volume it lives. */
    fun key(source: TitleSource, id: String): String = "${source.id}:$id"
    fun key(row: TitleRow): String = key(row.source, row.id)

    /**
     * A typed name: control and format characters dropped, white space runs folded to one space,
     * trimmed, at most [MAX_NAME] code points. Null when nothing is left (that restores the scanned name).
     */
    fun cleanName(raw: String?): String? {
        if (raw == null) return null
        val out = StringBuilder()
        var space = false
        var count = 0
        for (cp in raw.codePoints().toArray()) {
            if (Character.isWhitespace(cp) || Character.isSpaceChar(cp)) { space = out.isNotEmpty(); continue }
            if (Character.isISOControl(cp) || Character.getType(cp) == Character.FORMAT.toInt()) continue
            if (count >= MAX_NAME) break
            if (space) { if (count + 1 >= MAX_NAME) break; out.append(' '); count++; space = false }
            out.appendCodePoint(cp); count++
        }
        return out.toString().takeIf { it.isNotEmpty() }
    }

    /**
     * A cover path as [LocalCoverArt.candidates] lists it: relative, `/`-separated, the top level or
     * one folder down (not a hidden folder), no `.` / `..` / empty parts, no drive or NUL, an image extension.
     */
    fun validCoverPath(path: String?): Boolean {
        if (path.isNullOrEmpty() || path.length > MAX_COVER_PATH) return false
        if (path.startsWith("/") || '\\' in path || ':' in path || '\u0000' in path) return false
        val parts = path.split('/')
        if (parts.size > 2 || parts.any { it.isEmpty() || it == "." || it == ".." }) return false
        if (parts.size == 2 && parts[0].startsWith(".")) return false
        return parts.last().substringAfterLast('.', "").lowercase() in LocalCoverArt.IMAGE_EXTENSIONS
    }

    /** The chosen image as a file, or null when the path is invalid, leaves [installDir], is gone or has an odd size. */
    fun coverFile(installDir: File, path: String?): File? {
        if (!validCoverPath(path)) return null
        return runCatching {
            val root = installDir.canonicalFile
            val file = File(root, path!!).canonicalFile
            file.takeIf {
                it.path.startsWith(root.path + File.separator) && it.isFile &&
                    it.length() in LocalCoverArt.MIN_BYTES..LocalCoverArt.MAX_BYTES
            }
        }.getOrNull()
    }

    /** Images the player can choose from, cover-like names first, then by path; at most [MAX_CHOICES]. */
    fun choices(files: List<LocalCoverArt.Candidate>): List<LocalCoverArt.Candidate> = files
        .filter { validCoverPath(it.path) && it.bytes in LocalCoverArt.MIN_BYTES..LocalCoverArt.MAX_BYTES }
        .sortedWith(compareBy<LocalCoverArt.Candidate>({ LocalCoverArt.score(it.path) ?: Int.MAX_VALUE }, { it.path.lowercase() }))
        .take(MAX_CHOICES)

    fun apply(row: TitleRow, edit: TitleEdit?): TitleRow =
        edit?.name?.takeIf { it != row.title }?.let { row.copy(title = it) } ?: row

    /** [scan] with every row's edited name; shadowed copies and failures stay as scanned. */
    fun apply(scan: TitleScan, edits: Map<String, TitleEdit>): TitleScan =
        if (edits.isEmpty()) scan else scan.copy(rows = scan.rows.map { apply(it, edits[key(it)]) })

    /** Stored values (`name:<key>`, `cover:<key>`) back to edits; anything invalid is ignored. */
    fun decode(values: Map<String, *>): Map<String, TitleEdit> {
        val out = LinkedHashMap<String, TitleEdit>()
        for ((k, v) in values) {
            val text = v as? String ?: continue
            when {
                k.startsWith(NAME) -> cleanName(text)?.let { n ->
                    val key = k.removePrefix(NAME)
                    if (key.isNotEmpty()) out[key] = (out[key] ?: TitleEdit()).copy(name = n)
                }
                k.startsWith(COVER) -> if (validCoverPath(text)) {
                    val key = k.removePrefix(COVER)
                    if (key.isNotEmpty()) out[key] = (out[key] ?: TitleEdit()).copy(cover = text)
                }
            }
        }
        return out
    }

    fun nameKey(key: String) = NAME + key
    fun coverKey(key: String) = COVER + key
}

/**
 * [TitleEdit]s in SharedPreferences `title-edits`. Library data, not a setting: a settings reset
 * keeps it ([SettingsRegistry]). Writes report whether they were saved.
 */
internal class TitleEditStore(context: Context) {
    private val prefs = context.applicationContext.getSharedPreferences(PREFS, 0)

    fun all(): Map<String, TitleEdit> = TitleEditRules.decode(prefs.all)

    fun get(row: TitleRow): TitleEdit? = all()[TitleEditRules.key(row)]

    /** A blank or invalid name removes the edit, so the scanned name comes back. */
    fun setName(row: TitleRow, raw: String?): Boolean {
        val key = TitleEditRules.nameKey(TitleEditRules.key(row))
        val name = TitleEditRules.cleanName(raw)
        return prefs.edit().apply { if (name == null) remove(key) else putString(key, name) }.commit()
    }

    /** Null (or an invalid path) goes back to the automatic cover. */
    fun setCover(row: TitleRow, path: String?): Boolean {
        val key = TitleEditRules.coverKey(TitleEditRules.key(row))
        val cover = path?.takeIf(TitleEditRules::validCoverPath)
        return prefs.edit().apply { if (cover == null) remove(key) else putString(key, cover) }.commit()
    }

    companion object {
        const val PREFS = "title-edits"
    }
}
