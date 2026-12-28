package com.langame.lunet

import android.content.ActivityNotFoundException
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import java.io.IOException

/**
 * Saves an already prepared diagnostic ZIP to a location the user picks through the system UI.
 * The temporary package is removed once saved or when the user backs out of the picker.
 */
class DiagnosticExportActivity : LunetActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val name = intent.getStringExtra(EXTRA_FILE)
        if (name == null || !DiagnosticPackage.FILE_NAME.matches(name)) { finish(); return }
        if (savedInstanceState != null) return
        val pick = Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
            .setType(DiagnosticPackage.MIME_TYPE).putExtra(Intent.EXTRA_TITLE, name)
        try {
            @Suppress("DEPRECATION") startActivityForResult(pick, REQUEST_SAVE)
        } catch (_: ActivityNotFoundException) {
            Toast.makeText(this, uiText(R.string.diag_no_file_manager), Toast.LENGTH_LONG).show()
            finish()
        }
    }

    @Deprecated("Platform Activity result API; this app has no AndroidX dependency.")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        @Suppress("DEPRECATION") super.onActivityResult(requestCode, resultCode, data)
        val target = data?.data
        val name = intent.getStringExtra(EXTRA_FILE)
        if (requestCode != REQUEST_SAVE || resultCode != RESULT_OK || target == null || name == null) {
            if (requestCode == REQUEST_SAVE && name != null && DiagnosticPackage.FILE_NAME.matches(name)) {
                DiagnosticShareProvider.shareDirectory(this).resolve(name).delete()
            }
            finish(); return
        }
        val source = DiagnosticShareProvider.shareDirectory(this).resolve(name)
        val app = applicationContext
        val main = Handler(Looper.getMainLooper())
        Thread({
            val message = try {
                copy(app.contentResolver, source, target)
                source.delete()
                uiText(R.string.diag_saved)
            } catch (_: IOException) {
                uiText(R.string.diag_save_io)
            } catch (_: SecurityException) {
                uiText(R.string.diag_save_permission)
            }
            main.post { Toast.makeText(app, message, Toast.LENGTH_LONG).show() }
        }, "Lunet-diagnostic-export").start()
        finish()
    }

    private fun copy(resolver: android.content.ContentResolver, source: java.io.File, target: Uri) {
        if (!source.isFile) throw IOException("diagnostic package no longer exists")
        val output = resolver.openOutputStream(target, "wt") ?: throw IOException("target unavailable")
        output.use { out -> source.inputStream().use { it.copyTo(out) } }
    }

    internal companion object {
        const val EXTRA_FILE = "com.langame.lunet.extra.DIAGNOSTIC_FILE"
        private const val REQUEST_SAVE = 1
    }
}
