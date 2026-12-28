package com.langame.lunet

import android.content.Context
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.widget.Toast
import org.json.JSONObject
import java.io.File
import java.util.UUID

/** The exported guest Activity receives only a single-use reference bound to this game and library. */
internal object SteamProtonDownloads {
    const val EXTRA = "com.langame.lunet.extra.PROTON_SETUP"
    private data class Ticket(val id: String, val game: String, val dir: String, val tools: List<String>)
    private var pending: Ticket? = null

    @Synchronized
    fun authorize(game: String, dir: String, tools: List<String>): String {
        require(SteamClientAction.validAppId(game))
        SteamProtonQueue(tools)
        val id = UUID.randomUUID().toString()
        pending = Ticket(id, game, dir, tools)
        return id
    }

    @Synchronized
    fun consume(id: String?, args: Bundle?): Bundle? {
        val ticket = pending ?: return null
        if (ticket.id != id || ticket.game != args?.getString("game") || ticket.dir != args.getString("dir")) return null
        pending = null
        return Bundle().apply { putStringArrayList("tools", ArrayList(ticket.tools)) }
    }

    fun redeem(context: Context, token: String, game: String, dir: File): List<String>? {
        val args = Bundle().apply { putString("game", game); putString("dir", dir.absolutePath) }
        return context.contentResolver.call(LocalRuntimeStateProvider.uri(context), EXTRA, token, args)
            ?.getStringArrayList("tools")
    }

    fun missing(reply: JSONObject): List<String> {
        val ids = reply.getJSONArray("missing")
        return List(ids.length()) { ids.getString(it).also(SteamProtonPlan::dependencyName) }
    }
}

/** Keep the original game pins and Steam process. Only the first install goes on argv. */
internal class SteamProtonDownloadsWatch(
    private val service: LinuxSessionService,
    private val dir: File,
    private val game: String,
    tools: List<String>,
) : Runnable {
    private val handle = service.handle
    private val queue = SteamProtonQueue(tools)
    private val main = Handler(Looper.getMainLooper())
    private val deadline = SystemClock.elapsedRealtime() + 60 * 60_000L
    @Volatile private var stopped = false
    fun stop() {
        stopped = true
        main.removeCallbacks(this)
    }

    override fun run() {
        if (stopped || service.handle != handle || handle == 0L) return
        if (SystemClock.elapsedRealtime() >= deadline) {
            message(uiText(R.string.steam_waiting_install))
            return
        }
        ComponentManager.submit({
            val missing = SteamProtonDownloads.missing(ComponentManager.steamProton(service, dir, game, "dependencies"))
            synchronized(service) {
                if (stopped || service.handle != handle) return@submit true
                val mailbox = File(service.filesDir, "guest/run")
                queue.advance(missing,
                    install = { SteamClientChannel.enqueue(mailbox, SteamClientAction.Install(it)) },
                    launch = { SteamClientChannel.launchInstalled(mailbox, game) })
            }
        }) { result ->
            main.post {
                if (stopped || service.handle != handle) return@post
                result.fold(
                    onSuccess = { if (!it) main.postDelayed(this, 2000L) },
                    onFailure = { message(it.message ?: uiText(R.string.steam_prepare_failed)) },
                )
            }
        }
    }

    private fun message(text: String) = Toast.makeText(service, text, Toast.LENGTH_LONG).show()
}
