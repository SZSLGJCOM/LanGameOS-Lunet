package com.langame.lunet

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.widget.Toast
import java.util.concurrent.Executors

internal interface RemoteClipboardSession {
    fun sessionIdentity(): Long
    fun inputPermissions(): Int
    fun readClipboard(generation: Long): String
    fun writeClipboard(generation: Long, text: String)
}

/** User initiated plain-text transfers; one bounded operation and no background clipboard polling. */
internal class RemoteClipboard(private val activity: Activity, private val current: () -> RemoteClipboardSession?) : AutoCloseable {
    private val worker = Executors.newSingleThreadExecutor()
    private var closed = false
    var busy = false
        private set

    fun transfer(toHost: Boolean) {
        if (busy || closed) return
        val player = current() ?: return
        val id = player.sessionIdentity()
        if (id == 0L || player.inputPermissions() and 8 == 0) { report(uiText(R.string.stream_clipboard_denied)); return }
        val clipboard = activity.getSystemService(ClipboardManager::class.java)
        val outgoing = if (toHost) clipboard.primaryClip?.let { clip ->
            if (clip.itemCount > 0) clip.getItemAt(0).text?.toString() else null
        } else null
        if (toHost && outgoing == null) { report(uiText(R.string.stream_clipboard_empty)); return }
        if (outgoing != null) {
            if (outgoing.toByteArray(Charsets.UTF_8).size > 768) {
                report(uiText(R.string.stream_clipboard_too_long)); return
            }
            if (outgoing.any { it.isISOControl() && it !in "\r\n\t" }) {
                report(uiText(R.string.stream_clipboard_unsupported)); return
            }
        }
        busy = true
        worker.execute {
            val result = runCatching {
                if (toHost) { player.writeClipboard(id, requireNotNull(outgoing)); null }
                else player.readClipboard(id)
            }
            activity.runOnUiThread {
                busy = false
                if (closed || current() !== player || player.sessionIdentity() != id || player.inputPermissions() and 8 == 0) return@runOnUiThread
                result.fold(onSuccess = { incoming ->
                    if (incoming != null) clipboard.setPrimaryClip(ClipData.newPlainText("LanGameOS", incoming))
                    report(if (toHost) uiText(R.string.stream_copied_to_host) else uiText(R.string.stream_copied_to_device))
                }, onFailure = { report(uiText(R.string.stream_clipboard_failed)) })
            }
        }
    }

    private fun report(message: String) { Toast.makeText(activity, message, Toast.LENGTH_LONG).show() }
    override fun close() { closed = true; worker.shutdownNow() }
}
