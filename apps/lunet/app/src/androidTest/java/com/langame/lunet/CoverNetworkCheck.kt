package com.langame.lunet

import android.content.Context
import android.graphics.Bitmap
import java.io.IOException
import java.nio.file.Files

/** Opt-in check using public catalog records. Never opens or changes a player's library. */
internal fun verifyCoverNetwork(context: Context): String {
    val dir = Files.createTempDirectory(context.cacheDir.toPath(), "cover-test-").toFile()
    val cache = RemoteCoverCache(dir, EpicArtwork::regionalImage)
    fun checkImage(name: String, urls: () -> Sequence<String>): String {
        val image = try {
            checkNotNull(cache.load(name, sources = urls)) { "$name has no decodable image" }
        } catch (e: IOException) {
            error("$name fetch failed (${e.javaClass.simpleName}, ${e.cause?.javaClass?.simpleName})")
        }
        check(image.height in 128..901 && image.width in 96..901 && image.hasColor()) { "$name poster" }
        val hit = checkNotNull(cache.load(name) { error("Unnecessary network access for $name") })
        check(hit.sameAs(image)) { "$name cached pixels changed" }
        return "$name ${image.width}x${image.height}"
    }
    try {
        val catalog = context.resources.openRawResource(R.raw.arcade_posters).bufferedReader().use {
            ArcadePosterCatalog(it.readText())
        }
        val arcade = checkImage("Arcade") {
            ArcadePosterCatalog.sources(checkNotNull(catalog.entry("SNK Neo Geo MVS", "mslug")))
        }
        val direct = checkImage("Arcade API") {
            val entry = checkNotNull(catalog.entry("Capcom CPS-1", "Street Fighter II"))
            sequenceOf(ArcadePosterCatalog.sources(entry).single { it.startsWith("https://api.github.com/") })
        }
        val epic = checkImage("Epic") {
            val product = EpicProduct("min", "d6c3519c087c4a5e92e7ab3fee2dd4f5", "Min")
            sequenceOf(checkNotNull(EpicArtwork.lookup(product)) { "Missing Epic store art" })
        }
        check(dir.listFiles().orEmpty().none { it.extension == "part" })
        return "$arcade, $direct, $epic. Color and disk cache verified.\n"
    } finally {
        dir.deleteRecursively()
    }
}

private fun Bitmap.hasColor(): Boolean {
    for (y in 0 until height step 10) for (x in 0 until width step 10) {
        val pixel = getPixel(x, y)
        if (kotlin.math.abs(android.graphics.Color.red(pixel) - android.graphics.Color.blue(pixel)) > 40) return true
    }
    return false
}
