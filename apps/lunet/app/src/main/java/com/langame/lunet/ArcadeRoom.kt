package com.langame.lunet

import android.app.Activity
import android.app.Dialog
import android.graphics.Typeface
import android.os.SystemClock
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams as Row

/** UI reflects only the worker's confirmed state, including withdrawal and re-entry. */
internal class ArcadeRoom(
    private val activity: Activity,
    private val game: ArcadeGame,
    private val invitation: ArcadeLan,
    leave: () -> Unit,
    private val send: (Int) -> Unit,
) : AutoCloseable {
    val view = ArcadeVenue(activity, sign = false)
    private val compact = activity.resources.configuration.screenHeightDp < 365
    private val host = invitation.hosting
    private val count = label(14f, LunetStyle.secondary)
    private val hostSeat = Seat(1)
    private val guestSeat = Seat(2)
    private val machine = ArcadeMachine(activity, game, game.id, game.displayTitle, wide = true)
    private val headline = label(if (compact) 15f else 17f, LunetStyle.foreground)
    private val detail = label(13f, LunetStyle.secondary)
    private val action = LunetStyle.button(activity, "") { act() }
    private var phase = -1
    private var openSeatHint = R.string.arcade_lan_wait
    private val roomId = ArcadeLanRecord.newId()
    private var advertisement: AutoCloseable? = null
    private var advertised: ArcadeOccupancy? = null
    private var inviteSheet: Dialog? = null
    private var phaseStarted = 0L
    private val elapsed = object : Runnable {
        override fun run() {
            val ms = SystemClock.elapsedRealtime() - phaseStarted
            val label = when {
                phase < 0 -> R.string.arcade_hall_loading_time
                host -> R.string.arcade_hall_waiting_time
                else -> R.string.arcade_hall_connecting_time
            }
            count.text = activity.getString(label, ms / 1000)
            count.postDelayed(this, 1000 - ms % 1000)
        }
    }

    init {
        val page = view.content
        page.arcadeHeader(game.displayTitle, text(R.string.arcade_lan_leave), leave).apply {
            addView(count, Row(-2, -2).apply { marginStart = dp(8) })
        }
        val stage = LinearLayout(activity).apply {
            gravity = Gravity.CENTER
            isBaselineAligned = false
            addView(hostSeat, Row(0, -2, .25f))
            addView(machine, Row(0, -1, .50f))
            addView(guestSeat, Row(0, -2, .25f))
        }
        page.addView(stage, Row(-1, 0, 1f))
        val controls = LinearLayout(activity).apply {
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(12), dp(4), dp(6), 0)
            addView(LinearLayout(activity).apply {
                orientation = LinearLayout.VERTICAL
                headline.typeface = Typeface.create(Typeface.DEFAULT, 700, false)
                headline.accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
                addView(headline, Row(-1, -2))
                addView(detail, Row(-1, -2).apply { topMargin = dp(3) })
            }, Row(0, -2, 1f).apply { marginEnd = dp(8) })
            action.tag = "room-action"
            addView(action, Row(-2, -2))
        }
        page.addView(controls, Row(-1, -2))
        render(-1)
    }

    private inner class Seat(number: Int) : LinearLayout(activity) {
        private val name = label(if (compact) 16f else 19f, LunetStyle.foreground)
        private val status = label(if (compact) 13f else 15f, LunetStyle.secondary)
            .apply {
                setSingleLine(false)
                maxLines = 2
                if (number == 2 && host) accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
            }
        private val waiting = LunetStyle.shape(activity, radius = 7)
        private val ready = LunetStyle.shape(activity, LunetStyle.accent, 7, LunetStyle.accent)
        private val badge = label(if (compact) 34f else 49f, arcadeSeatColor(number)).apply {
            text = if (number == 1) "1P" else "2P"
            gravity = Gravity.CENTER
            typeface = Typeface.create("sans-serif-black", Typeface.ITALIC)
            setShadowLayer(dp(6).toFloat(), 0f, dp(2).toFloat(), LunetStyle.background)
        }

        init {
            orientation = VERTICAL
            gravity = Gravity.CENTER
            name.typeface = Typeface.create(Typeface.DEFAULT, 700, false)
            name.setShadowLayer(dp(5).toFloat(), 0f, dp(1).toFloat(), LunetStyle.background)
            name.gravity = Gravity.CENTER
            addView(badge)
            addView(name, Row(-1, -2))
            status.gravity = Gravity.CENTER
            status.setPadding(dp(11), dp(5), dp(11), dp(5))
            addView(status, Row(-2, -2).apply { topMargin = dp(8) })
        }

        fun show(who: Int, state: Int, vacant: Boolean = false) {
            name.setText(who)
            status.setText(state)
            badge.alpha = if (vacant) .7f else 1f
            val prepared = state == R.string.arcade_lan_ready
            status.background = if (prepared) ready else waiting
            status.setTextColor(if (prepared) LunetStyle.onAccent else LunetStyle.secondary)
        }
    }

    // A failed join keeps the invitation alive. Do not restart the timer,
    // move focus away from Invite or re-register the discovery service.
    fun showOpenSeatHint(hint: Int) {
        if (!host || phase != 0 || hint == openSeatHint) return
        openSeatHint = hint
        guestSeat.show(R.string.arcade_lan_free, hint, vacant = true)
    }

    fun render(state: Int) {
        phase = state
        openSeatHint = R.string.arcade_lan_wait
        val joined = state in 3..7
        val countdown = if (state in 5..7) 8 - state else 0
        val waiting = host && state == 0
        val connecting = !joined && !host
        val loading = if (state < 0) R.string.arcade_lan_opening else R.string.arcade_lan_connect
        count.removeCallbacks(elapsed)
        if (joined) {
            count.text = activity.getString(R.string.arcade_lan_party_size, 2)
        } else {
            phaseStarted = SystemClock.elapsedRealtime()
            elapsed.run()
        }
        machine.occupy(!connecting, joined || !host, waiting, countdown)
        hostSeat.show(if (host) R.string.arcade_lan_host_me else R.string.arcade_lan_host,
            when {
                connecting -> loading
                countdown > 0 -> R.string.arcade_lan_ready
                else -> R.string.arcade_lan_taken
            }, vacant = connecting)
        guestSeat.show(when {
            !host -> R.string.arcade_lan_guest_me
            !joined -> R.string.arcade_lan_free
            else -> R.string.arcade_lan_guest
        }, when {
            connecting -> loading
            !joined -> R.string.arcade_lan_wait
            state == 3 -> R.string.arcade_lan_not_ready
            else -> R.string.arcade_lan_ready
        }, vacant = !joined && host)

        headline.text = when {
            state < 0 || connecting -> text(loading)
            waiting -> text(R.string.arcade_lan_room_code) + "   " + invitation.code
            countdown > 0 -> activity.getString(R.string.arcade_lan_countdown, countdown)
            state == 3 -> text(if (host) R.string.arcade_lan_wait_ready else R.string.arcade_lan_prompt_ready)
            host -> text(R.string.arcade_lan_can_start)
            else -> text(R.string.arcade_lan_wait_start)
        }
        detail.text = when {
            !joined -> activity.getString(R.string.arcade_lan_room_address, invitation.address)
            game.sf2StartHint -> text(R.string.arcade_lan_sf2_rules)
            else -> text(R.string.arcade_lan_room_rules)
        }
        action.visibility = if (waiting || (state in 3..4 && (!host || state == 4))) View.VISIBLE else View.GONE
        machine.isClickable = action.visibility == View.VISIBLE
        if (machine.isClickable) {
            machine.setOnClickListener { act() }
            action.setText(when {
                waiting -> R.string.arcade_lan_invite
                host -> R.string.arcade_lan_start
                state == 3 -> R.string.arcade_lan_prepare
                else -> R.string.arcade_lan_unready
            })
            LunetStyle.compactButton(action, primary = host || state != 4)
            machine.contentDescription = action.text
            if (!view.isInTouchMode) action.requestFocus()
        } else {
            machine.contentDescription = null
        }
        if (host) advertise(when {
            waiting -> ArcadeOccupancy.OPEN
            joined -> ArcadeOccupancy.PREPARING
            else -> null
        })
    }

    private fun advertise(next: ArcadeOccupancy?) {
        if (advertised == next) return
        advertisement?.close()
        advertised = next
        inviteSheet?.dismiss()
        inviteSheet = null
        advertisement = next?.let {
            ArcadeLanDiscovery.publish(activity, game, invitation.address, roomId, it) {
                if (phase == 0) detail.setText(R.string.arcade_lan_not_published)
            }
        }
    }

    private fun act() {
        when {
            host && phase == 0 -> invite()
            host && phase == 4 -> send(3)
            !host && phase == 3 -> send(1)
            !host && phase == 4 -> send(2)
        }
    }

    private fun invite() {
        if (inviteSheet?.isShowing == true) return
        inviteSheet = LunetSheet(activity, text(R.string.arcade_lan_invite), compact = true)
            .text(text(R.string.arcade_lan_invite_hint))
            .section(text(R.string.arcade_lan_room_code))
            .view(label(32f, LunetStyle.foreground).apply {
                typeface = Typeface.MONOSPACE
                letterSpacing = .14f
                text = invitation.code
                setPadding(dp(12), dp(4), 0, dp(4))
            })
            .text(activity.getString(R.string.arcade_lan_room_address, invitation.address))
            .text(text(R.string.arcade_lan_help_network))
            .show()
    }

    fun stopAdvertising() {
        count.removeCallbacks(elapsed)
        advertise(null)
    }

    /** Transfer only the game's public listing to the activity, never the room UI or invitation. */
    fun beginPlay(): AutoCloseable? {
        close()
        if (!host) return null
        return ArcadeLanDiscovery.publish(activity.applicationContext, game, invitation.address, roomId,
            ArcadeOccupancy.PLAYING) {
            android.util.Log.w("Arcade", "Could not publish occupied cabinet")
        }
    }

    override fun close() {
        stopAdvertising()
        (view.parent as? android.view.ViewGroup)?.removeView(view)
    }

    private fun label(size: Float, color: Int) = LunetStyle.text(activity, "", size, color).apply {
        setSingleLine()
        ellipsize = TextUtils.TruncateAt.END
    }

    private fun text(id: Int) = activity.getString(id)
}
