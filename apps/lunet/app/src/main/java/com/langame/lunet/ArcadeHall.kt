package com.langame.lunet

import android.app.Activity
import android.app.Application
import android.app.Dialog
import android.graphics.Color
import android.graphics.Typeface
import android.os.Bundle
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams as Row
import android.widget.TextView

internal val ArcadeOccupancy.label: Int get() = when (this) {
    ArcadeOccupancy.OPEN -> R.string.arcade_lan_take_guest
    ArcadeOccupancy.PREPARING -> R.string.arcade_hall_preparing
    ArcadeOccupancy.PLAYING -> R.string.arcade_hall_playing
}

/** Discovery belongs to the visible hall. The room code never appears in a listing. */
internal class ArcadeHall(
    private val activity: Activity,
    initial: ArcadeGame,
    private val games: List<ArcadeGame>,
    private val change: (((ArcadeGame) -> Unit) -> Unit)?,
    private val create: (ArcadeGame) -> Unit,
    private val join: (ArcadeGame) -> Unit,
    private val visit: (ArcadeLanRoom, ArcadeGame?, () -> Boolean) -> Unit,
) : Dialog(activity, android.R.style.Theme_Black_NoTitleBar_Fullscreen) {
    private val venue = ArcadeVenue(activity)
    private val compact = activity.resources.configuration.screenHeightDp < 365

    private val aisle = ArcadeAisle(games, initial)
    private val title = line("", if (compact) 15f else 17f)
    private val subtitle = line("", 13f, LunetStyle.accent)
    private val nearby = LunetStyle.button(activity, "") { openRooms() }
    private val action = LunetStyle.button(activity, "") { takeSeat(aisle.current) }
    private val floor = ArcadeFloor(activity, aisle, ::selectionChanged, ::takeSeat)
    private val previous = LunetStyle.icon(activity, R.drawable.ic_back, text(R.string.arcade_lan_previous)) {
        floor.move(-1)
    }
    private val next = LunetStyle.icon(activity, R.drawable.ic_arrow, text(R.string.arcade_lan_next)) {
        floor.move(1)
    }
    private var unavailable = false
    private var roomsSheet: Dialog? = null
    private var search: AutoCloseable? = null
    private var results = emptyList<ArcadeLanRoom>()
    private val lifetime = object : Application.ActivityLifecycleCallbacks {
        override fun onActivityStarted(a: Activity) = scan()
        override fun onActivityStopped(a: Activity) = stopScan()
        override fun onActivityDestroyed(a: Activity) = dismiss()
        override fun onActivityCreated(a: Activity, b: Bundle?) = Unit
        override fun onActivityPaused(a: Activity) = Unit
        override fun onActivityResumed(a: Activity) = Unit
        override fun onActivitySaveInstanceState(a: Activity, b: Bundle) = Unit
    }

    init {
        val c = activity
        val page = venue.content
        val bar = page.arcadeHeader(text(R.string.arcade_lan_hall), HomeUiText.close, ::dismiss)
        nearby.tag = "hall-nearby"
        nearby.accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        bar.addView(LunetStyle.compactButton(nearby), Row(-2, -2).apply { marginEnd = c.dp(8) })
        bar.addView(LunetStyle.icon(c, R.drawable.ic_info, text(R.string.arcade_lan_help)) {
            LunetSheet(c, text(R.string.arcade_lan_help))
                .text(text(R.string.arcade_lan_help_join))
                .text(text(R.string.arcade_lan_hint))
                .text(text(R.string.arcade_lan_help_visibility))
                .text(text(R.string.arcade_lan_help_network)).show()
        }, Row(c.dp(48), c.dp(48)))
        page.addView(FrameLayout(c).apply {
            addView(floor, FrameLayout.LayoutParams(-1, -1))
            addView(previous, FrameLayout.LayoutParams(dp(48), dp(48), Gravity.START or Gravity.CENTER_VERTICAL))
            addView(next, FrameLayout.LayoutParams(dp(48), dp(48), Gravity.END or Gravity.CENTER_VERTICAL))
        }, Row(-1, 0, 1f))
        val footer = LinearLayout(c).apply {
            gravity = Gravity.CENTER_VERTICAL
            isBaselineAligned = false
        }
        val select = LinearLayout(c).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER_VERTICAL
            minimumHeight = dp(48)
            setPadding(dp(10), dp(2), dp(10), dp(2))
            if (change != null) {
                background = LunetStyle.interactive(c, Color.TRANSPARENT, 9, borderColor = Color.TRANSPARENT)
                isFocusable = true
                setOnClickListener {
                    change.invoke { game ->
                        if (aisle.select(game.id)) floor.refresh()
                    }
                }
            }
            tag = "hall-select"
            title.typeface = Typeface.DEFAULT_BOLD
            addView(title, Row(-1, -2))
            addView(subtitle, Row(-1, -2).apply { topMargin = dp(2) })
        }
        footer.addView(select, Row(0, -2, 1f))
        action.tag = "hall-sit"
        footer.addView(action, Row(-2, -2).apply {
            marginStart = c.dp(8)
            marginEnd = c.dp(8)
        })
        val manual = LunetStyle.button(c, text(R.string.arcade_lan_manual)) { manualJoin() }
        manual.tag = "hall-manual"
        footer.addView(FrameLayout(c).apply {
            addView(if (resources.configuration.screenWidthDp < 650) LunetStyle.compactButton(manual)
                else LunetStyle.pageAction(manual, R.drawable.ic_keyboard, primary = false),
                FrameLayout.LayoutParams(-2, -2, Gravity.END or Gravity.CENTER_VERTICAL))
        }, Row(0, -2, 1f))
        page.addView(footer, Row(-1, -2).apply { topMargin = c.dp(4) })
        floor.refresh()
        setContentView(venue)
        setOnKeyListener { _, _, key ->
            if (GamepadUi.isBack(key)) { dismiss(); true } else GamepadUi.dispatchConfirm(venue, key)
        }
    }

    private fun takeSeat(station: ArcadeStation) {
        val room = station.room
        if (room == null) create(checkNotNull(station.game))
        else if (aisle.canJoin(room)) visit(room, station.game) { isShowing && aisle.canJoin(room) }
    }

    private fun manualJoin() {
        join(aisle.current.game ?: aisle.local)
    }

    private fun selectionChanged() {
        val station = aisle.current
        val room = station.room
        title.text = station.game?.displayTitle ?: room?.title
        val position = activity.getString(R.string.arcade_lan_position, aisle.index + 1, aisle.stations.size)
        subtitle.text = when {
            room != null -> listOfNotNull(station.game?.board ?: room.board, room.address).joinToString("  ·  ")
            change != null -> position + "    " + text(R.string.arcade_lan_switch) + "  ›"
            else -> station.game?.board
        }
        val controls = if (aisle.stations.size > 1) View.VISIBLE else View.GONE
        previous.visibility = controls
        next.visibility = controls
        action.isEnabled = station.canSit
        LunetStyle.compactButton(action, primary = station.canSit)
        if (station.canSit) {
            action.setText(room?.occupancy?.label ?: R.string.arcade_lan_take_host)
        } else {
            val state = checkNotNull(room).occupancy
            action.setTextColor(LunetStyle.muted)
            action.text = activity.getString(R.string.arcade_hall_full, text(state.label))
        }
        nearby.text = when {
            unavailable -> text(R.string.arcade_lan_no_scan)
            else -> activity.getString(R.string.arcade_lan_nearby_count, results.size)
        }
        nearby.setTextColor(if (results.isEmpty()) LunetStyle.secondary else LunetStyle.accent)
    }

    private fun openRooms() {
        val sheet = LunetSheet(activity, text(R.string.arcade_lan_nearby), compact = true)
        when {
            unavailable -> sheet.text(text(R.string.arcade_lan_scan_tip))
            results.isEmpty() -> sheet.text(text(R.string.arcade_lan_empty)).text(text(R.string.arcade_lan_empty_tip))
            else -> for (room in results) {
                val station = aisle.stations.firstOrNull { it.room == room } ?: continue
                sheet.section(station.game?.displayTitle ?: room.title)
                val label = text(room.occupancy.label)
                val status = if (room.open) label else activity.getString(R.string.arcade_hall_full, label)
                sheet.action(room.address + "    " + status, enabled = room.open) {
                    if (aisle.canJoin(room) && aisle.select(station.key)) {
                        floor.refresh()
                        takeSeat(station)
                    }
                }
            }
        }
        sheet.action(text(R.string.arcade_lan_manual)) { manualJoin() }
        roomsSheet = sheet.show()
    }

    override fun onStart() {
        super.onStart()
        activity.registerActivityLifecycleCallbacks(lifetime)
        window?.apply {
            layoutBehindSystemBars(allowShortEdgeCutout = false)
            hideLunetSystemBars(layoutBehindBarsOnAndroid10 = false)
        }
        scan()
    }

    override fun onStop() {
        activity.unregisterActivityLifecycleCallbacks(lifetime)
        stopScan()
        super.onStop()
    }

    private fun scan() {
        if (search != null) return
        unavailable = false
        listRooms(emptyList())
        selectionChanged()
        search = ArcadeLanDiscovery.browse(activity, ::listRooms) {
            unavailable = true
            listRooms(emptyList())
            selectionChanged()
        }
    }

    private fun stopScan() {
        search?.close()
        search = null
        roomsSheet?.dismiss()
        roomsSheet = null
    }

    private fun listRooms(list: List<ArcadeLanRoom>) {
        if (list == results) return
        results = list
        aisle.discover(list)
        floor.refresh()
        if (roomsSheet?.isShowing == true) {
            roomsSheet?.dismiss()
            openRooms()
        }
    }

    private fun text(id: Int) = activity.getString(id)
    private fun line(label: String, size: Float, color: Int = Color.WHITE): TextView =
        LunetStyle.text(activity, label, size, color).apply {
            setSingleLine()
            ellipsize = TextUtils.TruncateAt.END
        }
}
