package com.langame.lunet

import android.app.Activity
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.os.Handler
import android.os.Looper
import android.text.InputFilter
import android.view.View
import android.view.inputmethod.EditorInfo
import android.widget.LinearLayout
import java.io.File

/** ACF counters are observations, not a second download queue. Steam confirms and owns transfers. */
internal class SteamDownloads(
    private val activity: Activity,
    private val launch: (SteamClientAction, String?) -> Unit,
    private val rescan: () -> Unit,
) {
    private val main = Handler(Looper.getMainLooper())
    var clients: Map<File, SteamClientSnapshot> = emptyMap()
    var primary: File? = null
    private val active get() = clients[primary]
    private val count get() = clients.values.sumOf { it.downloads.size }

    fun button(readOnly: Boolean): View? {
        val pending = count
        if (readOnly && pending == 0) return null
        val label = when {
            readOnly -> uiText(R.string.steam_progress_count, pending)
            pending > 0 -> uiText(R.string.steam_downloads_count, pending)
            else -> uiText(R.string.steam_downloads)
        }
        val open = { if (readOnly) downloads(readOnly = true) else show() }
        return LunetStyle.icon(activity, R.drawable.ic_download, "Steam $label", open).apply {
            tag = "steam-downloads"
            isSelected = pending > 0
        }
    }

    private fun show() {
        val sheet = LunetSheet(activity, uiText(R.string.steam_downloads_title), compact = true)
        val account = active?.account
        if (account != null) sheet.text(uiText(R.string.steam_last_account, account.personaName ?: account.steamId64))
        sheet.action(uiText(R.string.steam_install_game), description = uiText(R.string.steam_install_game_hint)) { prompt() }
        sheet.action(if (count == 0) uiText(R.string.steam_updates) else uiQuantity(R.plurals.steam_updates_count, count, count), description = uiText(R.string.steam_updates_hint)) {
            downloads(readOnly = false)
        }
        sheet.show()
    }

    private fun prompt() {
        val input = LunetStyle.input(activity, uiText(R.string.steam_app_id)).apply {
            tag = "steam-install-id"
            filters = arrayOf(InputFilter.LengthFilter(2048))
        }
        val error = LunetStyle.text(activity, uiText(R.string.steam_invalid_input), 13f, LunetStyle.warning).apply {
            setPadding(activity.dp(12), activity.dp(8), activity.dp(12), 0)
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
            visibility = View.GONE
        }
        val sheet = LunetSheet(activity, uiText(R.string.steam_install_game), compact = true)
            .text(uiText(R.string.steam_confirm_hint))
            .view(input).view(error)
        fun submit() {
            val action = SteamClientAction.fromInput(input.text.toString())
            if (action == null) {
                error.visibility = View.VISIBLE
                input.requestFocus()
                return
            }
            sheet.dialog.dismiss()
            launch(action, null)
        }
        input.onTextEdited { error.visibility = View.GONE }
        input.setOnEditorActionListener { _, action, _ ->
            (action == EditorInfo.IME_ACTION_DONE).also { if (it) submit() }
        }
        sheet.action(uiText(R.string.steam_confirm), dismissBeforeAction = false) { submit() }.show()
        input.requestFocus()
    }

    private fun downloads(readOnly: Boolean) {
        val sheet = LunetSheet(activity, if (readOnly) uiText(R.string.steam_download_progress) else uiText(R.string.steam_updates), compact = true)
        val list = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
        val roots = (listOfNotNull(primary) + clients.keys.filter { clients[it]?.downloads?.isNotEmpty() == true }).distinct()
        var displayed = clients.values.flatMap { it.downloads }
        fun draw(rows: List<SteamClientSnapshot.Download>) {
            list.removeAllViews()
            fun line(value: String, muted: Boolean = false) {
                list.addView(LunetStyle.text(activity, value, 14f,
                    if (muted) LunetStyle.secondary else LunetStyle.foreground).apply {
                    setPadding(activity.dp(12), activity.dp(6), activity.dp(12), activity.dp(6))
                })
            }
            if (rows.isEmpty()) line(uiText(R.string.steam_no_downloads), true)
            for (item in rows) {
                line(item.name + " · " + (if (item.installed) uiText(R.string.steam_update) else uiText(R.string.steam_install)))
                line(description(item), true)
                item.percent?.let { percent ->
                    list.addView(android.widget.ProgressBar(activity, null, android.R.attr.progressBarStyleHorizontal).apply {
                        progressTintList = android.content.res.ColorStateList.valueOf(LunetStyle.accent)
                        progress = percent
                        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                    }, LinearLayout.LayoutParams(-1, activity.dp(10)).apply {
                        marginStart = activity.dp(12)
                        marginEnd = activity.dp(12)
                        bottomMargin = activity.dp(6)
                    })
                }
            }
        }
        draw(displayed)
        val warning = LunetStyle.text(activity, uiText(R.string.steam_refresh_failed), 13f, LunetStyle.warning).apply {
            visibility = View.GONE
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
        sheet.view(warning).view(list)
        if (readOnly) {
            sheet.text(uiText(R.string.steam_read_only))
        } else {
            if (roots.size <= 1) sheet.action(uiText(R.string.steam_open_downloads)) { launch(SteamClientAction.Downloads, primary?.path) }
            else for (dir in roots) sheet.action(uiText(R.string.steam_open_downloads), description = dir.path) {
                launch(SteamClientAction.Downloads, dir.path)
            }
            val network = activity.getSystemService(ConnectivityManager::class.java)
            val vpn = network?.getNetworkCapabilities(network.activeNetwork)
                ?.hasTransport(NetworkCapabilities.TRANSPORT_VPN) == true
            sheet.text(uiText(if (vpn || network?.defaultProxy != null) R.string.steam_download_network
                else R.string.steam_progress_delay))
        }
        val refresh = object : Runnable {
            override fun run() {
                if (!sheet.dialog.isShowing || activity.isDestroyed) return
                ComponentManager.submit({
                    roots.flatMap { ComponentManager.steamLibrary(activity, it, transfersOnly = true).downloads }
                }) { result ->
                    main.post {
                        if (!sheet.dialog.isShowing || activity.isDestroyed) return@post
                        warning.visibility = if (result.isFailure) View.VISIBLE else View.GONE
                        result.onSuccess { rows ->
                            if (rows != displayed) {
                                displayed = rows
                                draw(rows)
                            }
                        }
                        main.postDelayed(this, 3000)
                    }
                }
            }
        }
        sheet.onClosing { main.removeCallbacks(refresh); rescan() }.show()
        if (roots.isNotEmpty()) main.post(refresh)
    }

    companion object {
        fun description(item: SteamClientSnapshot.Download): String {
            val phase = when (item.phase) {
                SteamClientSnapshot.Phase.Downloading -> uiText(R.string.steam_download)
                SteamClientSnapshot.Phase.Staging -> uiText(R.string.steam_staging)
                SteamClientSnapshot.Phase.Pending -> uiText(R.string.steam_waiting)
            }
            val done = item.done
            val total = item.total
            if (item.percent == null || done == null || total == null) return phase
            return "$phase ${item.percent}% · ${ComponentSetupText.size(done)} / ${ComponentSetupText.size(total)}"
        }
    }
}
