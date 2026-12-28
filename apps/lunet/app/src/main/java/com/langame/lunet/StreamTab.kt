package com.langame.lunet

import android.app.Activity
import android.graphics.Typeface
import android.view.Gravity
import android.view.View
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams as RowParams
import android.widget.ScrollView

internal class StreamTab(
    private val activity: Activity,
    private val controls: HomeActions,
    private val connect: () -> Unit,
    private val addHost: () -> Unit,
    private val hostDetails: () -> Unit,
    private val selectHost: (String) -> Unit,
) {
    private val streamArt by lazy { activity.getDrawable(R.drawable.lunet_stream) }
    private var grantHost: SavedHost? = null
    private var savedHosts = emptyList<SavedHost>()
    val hasSelection get() = grantHost != null
    val hasDevices get() = hasSelection || savedHosts.isNotEmpty()

    fun updateGrant(grant: NearbyGrant?): Boolean {
        val previous = grantHost
        grantHost = grant?.let { item ->
            savedHosts.firstOrNull { it.id == item.hostId }
                ?: SavedHost(item.hostId, item.endpoint, item.endpoint)
        }
        return grantHost != previous
    }

    fun updateHosts(hosts: List<SavedHost>, selectedId: String?): Boolean {
        val selected = hosts.firstOrNull { it.id == selectedId } ?: grantHost?.takeIf { it.id == selectedId }
        if (savedHosts == hosts && selected == grantHost) return false
        savedHosts = hosts
        grantHost = selected
        return true
    }

    fun render(content: FrameLayout, busy: Boolean): View? {
        val selected = grantHost
        val empty = !hasDevices
        val add = LunetStyle.pageAction(activity, R.drawable.ic_add, HomeUiText.addDevice, showLabel = empty, action = addHost)
        add.tag = "stream-add-host"
        add.isEnabled = !busy
        if (busy) add.alpha = LunetStyle.disabledAlpha
        if (empty) {
            val guide = LunetStyle.icon(activity, R.drawable.ic_info, HomeUiText.learnPairing, ::showGuide).apply {
                tag = "stream-guide"
            }
            val page = content.addScrollPage()
            page.gravity = Gravity.CENTER_VERTICAL
            val copy = homeIntroCopy(activity, HomeUiText.streamTitle, HomeUiText.streamEmptyBody, controls.row(add, guide))
            page.addView(homeIntro(copy, streamArt))
            return if (busy) guide else add
        }

        var entryDefault: View? = null
        val current = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(6), dp(6), dp(18), dp(12))
        }
        current.addView(LunetStyle.text(activity, HomeUiText.streamTitle, 13f, LunetStyle.secondary))
        current.addView(homeHeading(activity, selected?.name ?: HomeUiText.streamNoHost, 30f).apply {
            maxLines = 2
            ellipsize = android.text.TextUtils.TruncateAt.END
        }, RowParams(-1, -2).apply { topMargin = activity.dp(4) })
        if (selected != null) {
            val start = LunetStyle.pageAction(activity, R.drawable.ic_play, HomeUiText.connectHost, action = connect).apply {
                tag = "stream-connect"
                isEnabled = !busy
            }
            val details = LunetStyle.icon(activity, R.drawable.ic_info, HomeUiText.hostDetails, hostDetails).apply {
                tag = "stream-host-details"
                isEnabled = !busy
            }
            val actions = controls.row(start, details)
            if (busy) actions.alpha = LunetStyle.disabledAlpha
            current.addView(actions, RowParams(-2, -2).apply { topMargin = activity.dp(16) })
            entryDefault = start
        }

        val devices = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(8), 0, dp(6), dp(12))
        }
        val header = LinearLayout(activity).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(LunetStyle.text(activity, HomeUiText.savedHosts, 15f, LunetStyle.secondary), RowParams(0, -2, 1f))
            addView(controls.row(add), RowParams(-2, -2))
        }
        devices.addView(header, RowParams(-1, -2))
        val hosts = if (selected != null && savedHosts.none { it.id == selected.id }) listOf(selected) + savedHosts else savedHosts
        for (host in hosts) {
            val row = hostRow(host, selected = host.id == selected?.id, busy = busy)
            controls.bind(row, uiText(R.string.stream_choose_pc))
            devices.addView(row, RowParams(-1, -2).apply { topMargin = activity.dp(8) })
            if (entryDefault == null && row.isEnabled) entryDefault = row
        }
        val page = LinearLayout(activity).apply {
            isBaselineAligned = false
            addView(ScrollView(activity).apply { isFillViewport = true; addView(current) }, RowParams(0, -1, 1.1f))
            addView(ScrollView(activity).apply { isFillViewport = true; addView(devices) }, RowParams(0, -1, 1f))
        }
        content.addView(page, FrameLayout.LayoutParams(-1, -1))
        return entryDefault
    }

    private fun hostRow(host: SavedHost, selected: Boolean, busy: Boolean): View = LinearLayout(activity).apply {
        gravity = Gravity.CENTER_VERTICAL
        minimumHeight = dp(if (resources.configuration.screenHeightDp < 400) 56 else 64)
        setPadding(dp(14), dp(5), dp(14), dp(5))
        tag = "stream-host-${host.id}"
        val address = if (host.name == host.endpoint) "" else " · ${host.endpoint}"
        contentDescription = uiText(if (selected) R.string.stream_selected_host else R.string.stream_select_named_host, host.name, address)
        accessibilityDelegate = object : View.AccessibilityDelegate() {
            override fun onInitializeAccessibilityNodeInfo(view: View, info: android.view.accessibility.AccessibilityNodeInfo) {
                super.onInitializeAccessibilityNodeInfo(view, info)
                info.className = android.widget.Button::class.java.name
            }
        }
        background = LunetStyle.interactive(activity, if (selected) LunetStyle.border else LunetStyle.glass, 12,
            borderColor = if (selected) LunetStyle.accent else LunetStyle.border)
        isClickable = true
        isFocusable = true
        isFocusableInTouchMode = LunetStyle.gamepadNavigation
        isEnabled = !busy && !selected
        isSelected = selected
        alpha = if (busy && !selected) 0.55f else 1f
        LunetStyle.pressFeedback(this)
        setOnClickListener { selectHost(host.id) }
        addView(ImageView(activity).apply {
            setImageResource(R.drawable.ic_display)
            setColorFilter(if (selected) LunetStyle.accent else LunetStyle.secondary)
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        }, RowParams(dp(22), dp(22)))
        val text = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
        }
        text.addView(LunetStyle.text(activity, host.name, 15f).apply {
            typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
            maxLines = 1
            ellipsize = android.text.TextUtils.TruncateAt.END
        })
        if (host.name != host.endpoint) text.addView(LunetStyle.text(activity, host.endpoint, 12f, LunetStyle.secondary).apply {
            maxLines = 1
            ellipsize = android.text.TextUtils.TruncateAt.MIDDLE
        }, RowParams(-1, -2).apply { topMargin = activity.dp(3) })
        addView(text, RowParams(0, -2, 1f).apply { leftMargin = dp(12) })
        if (selected) addView(LunetStyle.text(activity, "✓", 18f, LunetStyle.foreground).apply {
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        }, RowParams(-2, -2).apply { leftMargin = dp(8) })
    }

    fun showGuide() {
        LunetSheet(activity, uiText(R.string.stream_pair_pc), compact = true)
            .text(HomeUiText.streamGuideBody1)
            .text(HomeUiText.streamGuideBody2)
            .text(HomeUiText.streamGuideBody3)
            .show()
    }
}
