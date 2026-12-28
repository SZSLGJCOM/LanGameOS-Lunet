package com.langame.lunet

import android.app.Activity
import android.app.Dialog
import android.content.Context
import android.net.wifi.WifiManager
import android.os.Bundle
import android.util.Log
import android.widget.Toast

/** The game owns its sockets, packet format and ports. Only lift Wi-Fi multicast filtering
 * while the player has opted in and the corresponding game is visible. */
internal class GameMulticast(private val acquire: () -> AutoCloseable?) : AutoCloseable {
    private var lease: AutoCloseable? = null
    val held: Boolean get() = lease != null

    fun update(visible: Boolean, granted: Boolean, enabled: Boolean) {
        if (!visible || !granted || !enabled) close()
        else if (!held) lease = acquire()
    }

    override fun close() {
        val previous = lease
        lease = null
        previous?.close()
    }
}

/** Owned by LinuxSessionService across surface changes. Preferences belong to the home
 * process, so a settings reset or a change from the library is visible on re-entry. */
internal class PcGameLan(private val context: Context) {
    var key: String? = null
        private set
    private var visible = false
    private val multicast = GameMulticast {
        try {
            val wifi = context.applicationContext.getSystemService(WifiManager::class.java)
            wifi?.createMulticastLock("Lunet:game-discovery")?.run {
                setReferenceCounted(false)
                acquire()
                AutoCloseable {
                    try {
                        release()
                    } catch (error: RuntimeException) {
                        Log.w(TAG, "Wi-Fi service could not release multicast", error)
                    }
                }
            }
        } catch (error: RuntimeException) {
            // Missing/denied Wi-Fi service must not prevent a title from starting.
            Log.w(TAG, "Wi-Fi multicast unavailable", error)
            null
        }
    }

    fun session(game: String?) {
        if (game != key) multicast.close()
        key = game
        refresh()
    }

    fun visible(value: Boolean) {
        visible = value
        refresh()
    }

    private fun refresh() {
        val game = key
        val granted = game != null && visible && LocalNetworkPermission.granted(context)
        multicast.update(visible, granted, granted && setting(context, game) == true)
    }

    companion object {
        private const val TAG = "PcGameLan"
        const val PREFS = "pc-game-lan"
        const val METHOD = "gameLanDiscovery"
        const val STEAM_CLIENT = "steam-client"
        private const val ENABLED = "enabled"

        // Called only by the non-exported, same-UID LocalRuntimeStateProvider.
        fun preference(context: Context, key: String?, extras: Bundle?): Bundle? {
            if (key.isNullOrBlank()) return null
            val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            if (extras?.containsKey(ENABLED) == true) {
                val enabled = extras.getBoolean(ENABLED)
                if (enabled && !LocalNetworkPermission.granted(context)) return null
                val edit = prefs.edit()
                if (enabled) edit.putBoolean(key, true) else edit.remove(key)
                edit.apply()
            }
            return Bundle().apply { putBoolean(ENABLED, prefs.getBoolean(key, false)) }
        }

        internal fun setting(context: Context, key: String, enable: Boolean? = null): Boolean? {
            val extras = enable?.let { Bundle().apply { putBoolean(ENABLED, it) } }
            return try {
                context.contentResolver.call(LocalRuntimeStateProvider.uri(context), METHOD, key, extras)
                    ?.getBoolean(ENABLED)
            } catch (error: RuntimeException) {
                Log.w(TAG, "Game discovery preferences unavailable", error)
                null
            }
        }

        fun show(activity: Activity, key: String, request: (() -> Unit) -> Unit,
                 session: PcGameLan? = null, shown: (Dialog) -> Unit = {}) {
            fun current() = !activity.isFinishing && !activity.isDestroyed &&
                (session == null || session.key == key)
            if (!current()) return
            val allowed = LocalNetworkPermission.granted(activity)
            val enabled = setting(activity, key)
            fun reopen() {
                if (!current()) return
                session?.refresh()
                show(activity, key, request, session, shown)
            }
            fun enable(value: Boolean) {
                if (!current()) return
                if (setting(activity, key, value) != value) {
                    Toast.makeText(activity, uiText(R.string.games_lan_save_failed), Toast.LENGTH_LONG).show()
                }
                reopen()
            }
            val sheet = LunetSheet(activity, uiText(R.string.games_lan), compact = true)
                .text(uiText(R.string.games_lan_hint))
            if (!allowed) {
                sheet.text(uiText(R.string.games_lan_permission_hint))
                    .action(uiText(R.string.games_lan_permission)) { request(::reopen) }
            } else {
                val addresses = LunetStyle.text(activity, uiText(R.string.games_lan_reading_ip), 16f, LunetStyle.accent).apply {
                    tag = "game-lan-addresses"
                    setTextIsSelectable(true)
                }
                sheet.view(addresses)
                sheet.action(uiText(R.string.games_lan_refresh)) { reopen() }
                if (enabled == true) {
                    if (session != null && !session.multicast.held) {
                        sheet.text(uiText(R.string.games_lan_no_multicast))
                    }
                    sheet.action(uiText(R.string.games_lan_discovery_disable), description = uiText(R.string.games_lan_discovery_disable_hint)) { enable(false) }
                } else if (enabled == false) {
                    sheet.action(uiText(R.string.games_lan_discovery_enable), description = uiText(R.string.games_lan_discovery_enable_hint)) { enable(true) }
                } else sheet.text(uiText(R.string.games_lan_discovery_failed))
                sheet.text(uiText(R.string.games_lan_troubleshoot))
                val app = activity.applicationContext
                ComponentManager.submit({ lanIpv4Addresses(app) }) { result ->
                    activity.runOnUiThread {
                        if (!current() || !addresses.isAttachedToWindow) return@runOnUiThread
                        addresses.text = result.fold({ ips ->
                            if (ips.isEmpty()) uiText(R.string.games_lan_no_ip)
                            else uiText(R.string.games_lan_ip, ips.joinToString("   ·   "))
                        }, { uiText(R.string.games_lan_ip_failed) })
                    }
                }
            }
            sheet.action(if (session == null) uiText(R.string.games_lan_back_details) else uiText(R.string.games_lan_back_game)) {}
            shown(sheet.show())
        }
    }
}
