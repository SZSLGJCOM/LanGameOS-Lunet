package com.langame.lunet

import android.content.Context

/** The header remains available when a physical gamepad hides the on-screen controls. */
internal class ArcadeChrome(
    context: Context,
    private val pad: ArcadePad,
    private val game: ArcadeGame,
    private val multiplayer: Boolean,
    private val pause: () -> Unit,
    exit: () -> Unit,
) : GameChrome(context, context.getString(R.string.arcade_player_back), exit, uiText(R.string.arcade_ui_menu),
    GameMenuAction(R.drawable.ic_arcade_exit, context.getString(R.string.arcade_player_exit),
        context.getString(if (multiplayer) R.string.arcade_lan_exit_note else R.string.arcade_player_exit_note), exit)) {
    private val picture = tool(R.drawable.ic_arcade_expand, context.getString(R.string.arcade_player_expand)) {
        pad.togglePicture()
        updatePicture()
    }.apply { tag = "arcade-picture" }

    init {
        followWindowInsets()
        pad.onPictureAvailabilityChanged = ::syncPictureVisibility
        syncPictureVisibility()
        tool(R.drawable.ic_arcade_pause, context.getString(R.string.arcade_player_pause), pause).tag = "arcade-pause"
        setWaiting(false)
    }

    fun setWaiting(waiting: Boolean, linkStatus: String? = null) {
        val status = linkStatus ?: when {
            waiting -> uiText(R.string.arcade_ui_waiting)
            multiplayer -> uiText(R.string.arcade_ui_playing)
            else -> uiText(R.string.arcade_ui_local)
        }
        identify(game.displayTitle, status, !waiting)
    }

    override fun menuItems() = buildList {
        add(GameMenuAction(R.drawable.ic_arcade_pause, uiText(R.string.arcade_ui_pause_menu),
            if (multiplayer) uiText(R.string.arcade_ui_pause_hint) else uiText(R.string.arcade_ui_pause_local), pause))
        if (picture.visibility == VISIBLE) {
            add(GameMenuAction(if (pad.expanded) R.drawable.ic_arcade_fit else R.drawable.ic_arcade_expand,
                if (pad.expanded) uiText(R.string.arcade_ui_shrink) else uiText(R.string.arcade_ui_expand),
                if (pad.expanded) uiText(R.string.arcade_ui_shrink_hint) else uiText(R.string.arcade_ui_expand_hint)) { picture.performClick() })
        }
    }

    private fun updatePicture() {
        picture.isSelected = pad.expanded
        picture.setImageResource(if (pad.expanded) R.drawable.ic_arcade_fit else R.drawable.ic_arcade_expand)
        picture.label(context.getString(if (pad.expanded) R.string.arcade_player_fit else R.string.arcade_player_expand))
    }

    private fun syncPictureVisibility() {
        picture.visibility = if (pad.visibility == VISIBLE && pad.adjustable) VISIBLE else GONE
    }
}
