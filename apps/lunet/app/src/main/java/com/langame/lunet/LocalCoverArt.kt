package com.langame.lunet

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Shader
import android.os.Handler
import android.os.Looper
import java.io.File
import java.security.MessageDigest
import java.util.concurrent.Executors

/** Image files and executable icons shipped with a game. Online artwork is resolved separately. */
internal object LocalCoverArt {
    val IMAGE_EXTENSIONS = setOf("jpg", "jpeg", "png", "webp")
    const val MIN_BYTES = 4 * 1024L
    const val MAX_BYTES = 16 * 1024 * 1024L
    /** Name hints, best first: portrait box art, then wide art; plain icons/logos are last. */
    private val HINTS = listOf(
        "cover", "poster", "boxart", "box_art", "box-art", "capsule", "library_600x900", "folder", "keyart", "key_art",
        "grid", "header", "hero", "banner", "background", "splash", "title",
    )
    private val AVOID = listOf("screenshot", "screen_", "thumb", "icon", "logo", "button", "font", "cursor", "mask", "normal", "lut")

    /** An image file in the install folder: [path] relative to it (`/`-separated), [bytes] its size. */
    data class Candidate(val path: String, val bytes: Long)

    /**
     * The best shipped image among [files] (the install folder's top level and its first level of
     * sub-folders), or null. Only hinted names count: random textures are not covers.
     */
    fun pick(files: List<Candidate>): Candidate? = files
        .filter { it.bytes in MIN_BYTES..MAX_BYTES && it.path.substringAfterLast('.', "").lowercase() in IMAGE_EXTENSIONS }
        .mapNotNull { c -> score(c.path)?.let { c to it } }
        .minWithOrNull(compareBy<Pair<Candidate, Int>>({ it.second }, { it.first.path.count { ch -> ch == '/' } }, { -it.first.bytes }))
        ?.first

    /** Lower is better; null when the name has no hint or looks like a UI texture. */
    fun score(path: String): Int? {
        val name = path.substringAfterLast('/').substringBeforeLast('.').lowercase()
        if (AVOID.any { name.contains(it) }) return null
        val hint = HINTS.indexOfFirst { name == it || name.startsWith(it) || name.endsWith(it) }
        if (hint < 0) return null
        val depth = path.count { it == '/' }
        return hint * 2 + depth
    }

    /** Files [pick] looks at: top level and one level down, bounded. */
    fun candidates(installDir: File, limit: Int = 400): List<Candidate> {
        val out = ArrayList<Candidate>()
        val top = installDir.listFiles()?.sortedBy { it.name } ?: return out
        for (f in top) {
            if (out.size >= limit) break
            if (f.isFile) out += Candidate(f.name, f.length())
        }
        for (d in top) {
            if (!d.isDirectory || d.name.startsWith(".")) continue
            for (f in d.listFiles()?.sortedBy { it.name } ?: continue) {
                if (out.size >= limit) return out
                if (f.isFile) out += Candidate("${d.name}/${f.name}", f.length())
            }
        }
        return out
    }

    /**
     * Cache key: changes when the folder, the executable or the folder's top level changes, and
     * with the player's [chosen] cover ([TitleEdit.cover]; null keeps the keys of the automatic cover).
     */
    fun key(installDir: String, exe: String?, folderModifiedMs: Long, chosen: String? = null): String {
        val base = "$installDir\u0000${exe.orEmpty()}\u0000$folderModifiedMs"
        val text = if (chosen == null) base else "$base\u0000cover\u0000$chosen"
        val digest = MessageDigest.getInstance("SHA-256").digest(text.toByteArray())
        return digest.take(12).joinToString("") { "%02x".format(it) }
    }

    fun memoryKey(row: TitleRow, picked: String?): String = buildString {
        append(row.installDir).append('\u0000').append(row.exe.orEmpty()).append('\u0000').append(picked.orEmpty())
        row.epicProduct?.let {
            append('\u0000').append(it.namespace).append(':').append(it.catalogId).append(':').append(it.appName)
            append('\u0000').append(row.epicCoverUrl.orEmpty())
        }
    }

    /** Where an icon goes on a 2:3 card of [w]×[h]: centred a little above the middle, at most 45 % wide, never upscaled past 4×. */
    fun iconRect(w: Int, h: Int, iconW: Int, iconH: Int): Box {
        val side = minOf(w * 45 / 100, maxOf(iconW, iconH) * 4).coerceAtLeast(1)
        val scale = side.toFloat() / maxOf(iconW, iconH).coerceAtLeast(1)
        val dw = (iconW * scale).toInt()
        val dh = (iconH * scale).toInt()
        val left = (w - dw) / 2
        val top = h * 42 / 100 - dh / 2
        return Box(left, top, left + dw, top + dh)
    }

    data class Box(val left: Int, val top: Int, val right: Int, val bottom: Int)
}

/**
 * Loads [LocalCoverArt] for a [TitleRow] off the main thread and caches the result as a PNG in
 * `cacheDir/local-covers` (safe to delete; rebuilt on demand). [load] calls back on the main
 * thread with null when the game has neither a shipped image nor an icon. A cover the player
 * picked ([TitleEditStore]) comes first while it is still a valid image in the folder.
 */
internal class LocalCoverStore(context: Context) {
    private val epicCovers = EpicCovers(context)
    private val dir = File(context.cacheDir, DIR)
    private val io = Executors.newSingleThreadExecutor()
    private val main = Handler(Looper.getMainLooper())
    private val missing = java.util.Collections.synchronizedSet(HashSet<String>())
    private val edits = TitleEditStore(context)

    fun memoryKey(row: TitleRow) = LocalCoverArt.memoryKey(row, edits.get(row)?.cover)

    /** Images in [row]'s folder the player can pick ([TitleEditRules.choices]); on the main thread, empty when none. */
    fun choices(row: TitleRow, done: (List<LocalCoverArt.Candidate>) -> Unit) {
        if (row.installDir.isBlank()) { done(emptyList()); return }
        io.execute {
            val list = runCatching {
                File(row.installDir).takeIf { it.isDirectory }?.let { TitleEditRules.choices(LocalCoverArt.candidates(it)) }
            }.getOrNull().orEmpty()
            main.post { done(list) }
        }
    }

    /** A temporary fallback must not replace the online image in the wall's memory cache. */
    fun load(row: TitleRow, done: (bitmap: Bitmap?, cacheable: Boolean) -> Unit) {
        fun automatic() {
            val product = row.epicProduct
            if (product == null) {
                loadLocal(row, null) { done(it, true) }
                return
            }
            epicCovers.load(product, row.epicCoverUrl) { image ->
                if (image != null) done(image, true)
                else loadLocal(row, null) { done(it, false) }
            }
        }
        val picked = edits.get(row)?.cover
        if (picked == null) automatic()
        else loadLocal(row, picked) { image -> if (image != null) done(image, true) else automatic() }
    }

    private fun loadLocal(row: TitleRow, picked: String?, done: (Bitmap?) -> Unit) {
        if (row.installDir.isBlank()) { done(null); return }
        io.execute {
            val bitmap = runCatching { build(row, picked) }.getOrNull()
            main.post { if (!io.isShutdown) done(bitmap) }
        }
    }

    private fun build(row: TitleRow, picked: String?): Bitmap? {
        val install = File(row.installDir)
        if (!install.isDirectory) return null
        val chosen = picked?.let { TitleEditRules.coverFile(install, it) ?: return null }
        val key = LocalCoverArt.key(row.installDir, row.exe, install.lastModified(),
            chosen?.let { "$picked\u0000${it.length()}\u0000${it.lastModified()}" })
        if (key in missing) return null
        val cached = File(dir, "$key.png")
        if (cached.isFile) BitmapFactory.decodeFile(cached.absolutePath)?.let { return it }
        val art = if (chosen != null) decodeBounded(chosen) else
            LocalCoverArt.pick(LocalCoverArt.candidates(install))?.let { decodeBounded(File(install, it.path)) }
            ?: row.exe?.let { File(install, it) }?.takeIf { it.isFile }?.let(PeIcon::read)?.let(::iconCard)
        if (art == null) { missing += key; return null }
        runCatching {
            dir.mkdirs()
            val tmp = File(dir, "$key.png.part")
            tmp.outputStream().use { art.compress(Bitmap.CompressFormat.PNG, 100, it) }
            if (!tmp.renameTo(cached)) tmp.delete()
        }
        return art
    }

    /** A shipped image scaled down to at most [MAX_SIDE] on its long side. */
    private fun decodeBounded(file: File): Bitmap? {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(file.absolutePath, bounds)
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
        var sample = 1
        while (maxOf(bounds.outWidth, bounds.outHeight) / (sample * 2) >= MAX_SIDE) sample *= 2
        return BitmapFactory.decodeFile(file.absolutePath, BitmapFactory.Options().apply { inSampleSize = sample })
    }

    /** The executable's icon centred on a dark 2:3 card. */
    private fun iconCard(bytes: ByteArray): Bitmap? {
        val icon = BitmapFactory.decodeByteArray(bytes, 0, bytes.size) ?: return null
        val card = Bitmap.createBitmap(CARD_W, CARD_H, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(card)
        canvas.drawPaint(Paint().apply {
            shader = LinearGradient(0f, 0f, 0f, CARD_H.toFloat(), LunetStyle.border, LunetStyle.panel, Shader.TileMode.CLAMP)
        })
        val box = LocalCoverArt.iconRect(CARD_W, CARD_H, icon.width, icon.height)
        canvas.drawBitmap(icon, null, android.graphics.Rect(box.left, box.top, box.right, box.bottom), Paint(Paint.FILTER_BITMAP_FLAG))
        icon.recycle()
        return card
    }

    fun cancelEpicLoads() = epicCovers.cancel()

    fun shutdown() {
        epicCovers.shutdown()
        io.shutdownNow()
    }

    companion object {
        const val DIR = "local-covers"
        private const val MAX_SIDE = 900
        private const val CARD_W = 400
        private const val CARD_H = 600
    }
}
