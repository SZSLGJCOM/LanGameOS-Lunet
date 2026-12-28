package com.langame.lunet

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.util.AtomicFile
import java.io.File
import java.io.IOException

/** The player's copy belongs to the game, independently of downloadable posters and captures. */
internal class ArcadeCoverFile(filesDir: File, game: ArcadeGame) {
    private val file = AtomicFile(File(filesDir, "arcade/covers/${game.id}.png"))

    fun exists() = file.baseFile.isFile

    fun read(): Bitmap? = if (exists()) BitmapFactory.decodeFile(file.baseFile.path) else null

    fun replace(source: ImageDecoder.Source): Bitmap {
        val bitmap = ImageDecoder.decodeBitmap(source) { decoder, info, _ ->
            decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            val edge = maxOf(info.size.width, info.size.height)
            if (edge > 900) {
                decoder.setTargetSize((info.size.width * 900L / edge).toInt().coerceAtLeast(1),
                    (info.size.height * 900L / edge).toInt().coerceAtLeast(1))
            }
        }
        val stream = file.startWrite()
        try {
            if (!bitmap.compress(Bitmap.CompressFormat.PNG, 100, stream)) throw IOException(uiText(R.string.arcade_ui_save_cover_failed))
            file.finishWrite(stream)
        } catch (error: IOException) {
            file.failWrite(stream)
            throw error
        }
        return bitmap
    }

    fun clear() {
        file.delete()
        if (exists()) throw IOException(uiText(R.string.arcade_ui_remove_cover_failed))
    }
}
