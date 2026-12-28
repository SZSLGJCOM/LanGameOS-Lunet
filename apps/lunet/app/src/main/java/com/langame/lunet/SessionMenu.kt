package com.langame.lunet

import android.app.Activity
import android.app.Dialog
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.widget.LinearLayout

internal object SessionMenuText {
    val menuTitle get() = uiText(R.string.session_menu)
    val menuBody get() = uiText(R.string.session_menu_help, HomeUiText.controlsChordKeys)
    val resume get() = HomeUiText.resumeSession
    val home get() = uiText(R.string.session_home)
    val homeDescription get() = uiText(R.string.session_background)
    val input get() = uiText(R.string.stream_input)
    val inputDescription get() = uiText(R.string.session_input_help)
    val end get() = uiText(R.string.session_end)
    val endDescription get() = uiText(R.string.session_end_help)
    val exitDesktop get() = uiText(R.string.session_exit_desktop)
    val exitDesktopDescription get() = uiText(R.string.session_logout)
    val confirmTitle get() = uiText(R.string.session_end_confirm)
    val confirmBody get() = uiText(R.string.session_end_warning)
    val pad get() = uiText(R.string.session_pad)
    val shown get() = uiText(R.string.session_shown)
    val hidden get() = uiText(R.string.session_hidden)
    val touchpad get() = uiText(R.string.session_touchpad)
    val touchpadOn get() = uiText(R.string.session_swipe)
    val touchpadOff get() = uiText(R.string.session_tap)
    val keyboard get() = uiText(R.string.session_open_keyboard)
    val hud get() = HomeUiText.hudMenu
    val controls get() = HomeUiText.controlsMenu
    val padEdit get() = HomeUiText.padEditMenu
    val quickSwitch get() = HomeUiText.quickSwitchMenu
    val review get() = uiText(R.string.session_review)
    val reportProblem get() = uiText(R.string.session_report)
    val reportProblemDescription get() = HomeUiText.exportDiagnosticsDesc
}

/** What the system back gesture / key does in [LinuxSessionActivity]. */
internal enum class SessionBackAction {
    ToggleToolbar,
    /** A running session is still covered by its startup screen. */
    OpenMenu,

    /** Nothing to keep (failed start, rootfs import, no session): close as the panel button does. */
    Close,
}

internal enum class SessionMenuItem(private val text: () -> String) {
    Resume({ SessionMenuText.resume }),
    Home({ SessionMenuText.home }),
    Input({ SessionMenuText.input }),
    PadEdit({ SessionMenuText.padEdit }),
    Hud({ SessionMenuText.hud }),
    QuickSwitch({ SessionMenuText.quickSwitch }),
    Controls({ SessionMenuText.controls }),
    ReportProblem({ SessionMenuText.reportProblem }),
    ExitDesktop({ SessionMenuText.exitDesktop }),
    End({ SessionMenuText.end });

    val label get() = text()
}

internal object SessionMenuPolicy {
    fun backAction(sessionLive: Boolean, startFailed: Boolean, importingRootfs: Boolean, covered: Boolean): SessionBackAction =
        when {
            !sessionLive || startFailed || importingRootfs -> SessionBackAction.Close
            covered -> SessionBackAction.OpenMenu
            else -> SessionBackAction.ToggleToolbar
        }

    val items: List<SessionMenuItem> =
        listOf(SessionMenuItem.Resume, SessionMenuItem.Home, SessionMenuItem.Input, SessionMenuItem.ReportProblem, SessionMenuItem.End)

    fun items(exitDesktop: Boolean): List<SessionMenuItem> =
        if (exitDesktop) items.flatMap { if (it == SessionMenuItem.End) listOf(SessionMenuItem.ExitDesktop, it) else listOf(it) } else items

    /** Keep resume first and the destructive exit last, including on desktop. */
    fun menu(exitDesktop: Boolean, padEdit: Boolean = false, quickSwitch: Boolean = false): List<SessionMenuItem> {
        val settings = listOfNotNull(
            SessionMenuItem.PadEdit.takeIf { padEdit },
            SessionMenuItem.Hud,
            SessionMenuItem.QuickSwitch.takeIf { quickSwitch },
            SessionMenuItem.Controls,
        )
        return items(exitDesktop).flatMap { if (it == SessionMenuItem.Input) listOf(it) + settings else listOf(it) }
    }

    /** Gamepad shortcuts the 「手柄快捷键」 sheet lists: only what this build really does. */
    val shortcuts: List<Pair<String, String>> get() = listOf(
        HomeUiText.controlsChordKeys to HomeUiText.controlsChord,
        HomeUiText.controlsBackKeys to HomeUiText.controlsBack,
        HomeUiText.controlsMoveKeys to HomeUiText.controlsMove,
        HomeUiText.controlsConfirmKeys to HomeUiText.controlsConfirm,
        HomeUiText.controlsCloseKeys to HomeUiText.controlsClose,
    )
}

/** Outcome of one gamepad key for [SessionMenuChord]. */
internal sealed interface ChordDecision {
    /** Not part of the chord: the key goes to the guest as before. */
    object Forward : ChordDecision

    /** Swallowed: the other half of a completed chord, or its release. */
    object Consume : ChordDecision

    /** Chord completed: release [releaseToGuest] (keys the guest saw pressed), then open the menu. */
    data class Open(val releaseToGuest: List<Int>) : ChordDecision
}

/**
 * Select + Start pressed together opens the session menu while every gamepad key otherwise goes
 * to the guest. Physical key codes (before the game's remap), so a remap cannot hide the menu.
 * The first key of the pair reaches the guest when pressed and is released to it when the chord
 * completes; the second key and both releases are swallowed.
 */
internal class SessionMenuChord(
    private val first: Int = KeyEvent.KEYCODE_BUTTON_SELECT,
    private val second: Int = KeyEvent.KEYCODE_BUTTON_START,
) {
    // One key can be pending on each pad. Another pad's Start must never complete its pair.
    private val held = mutableMapOf<Int, Int>()
    private val swallowed = mutableMapOf<Int, MutableSet<Int>>()

    fun onKey(keyCode: Int, down: Boolean, deviceId: Int = 0): ChordDecision {
        if (keyCode != first && keyCode != second) return ChordDecision.Forward
        val pending = swallowed[deviceId]
        if (pending != null && keyCode in pending) {
            if (!down && pending.remove(keyCode) && pending.isEmpty()) swallowed.remove(deviceId)
            return ChordDecision.Consume
        }
        if (!down) {
            held.remove(deviceId, keyCode)
            return ChordDecision.Forward
        }
        val other = if (keyCode == first) second else first
        if (held.remove(deviceId, other)) {
            swallowed[deviceId] = mutableSetOf(first, second)
            return ChordDecision.Open(listOf(other))
        }
        held[deviceId] = keyCode
        return ChordDecision.Forward
    }

    fun releaseDevice(deviceId: Int) {
        held.remove(deviceId)
        swallowed.remove(deviceId)
    }

    /** Window focus changed: releases went elsewhere, so start over. */
    fun reset() {
        held.clear()
        swallowed.clear()
    }
}

internal data class SessionInputState(val padShown: Boolean, val touchpad: Boolean)

internal object SessionMenuSheets {
    fun showMenu(
        activity: Activity,
        onHome: () -> Unit,
        onInput: () -> Unit,
        onEnd: () -> Unit,
        onExitDesktop: (() -> Unit)? = null,
        hudMode: HudMode? = null,
        onHud: (() -> Unit)? = null,
        onControls: (() -> Unit)? = null,
        onPadEdit: (() -> Unit)? = null,
        onQuickSwitch: (() -> Unit)? = null,
        onSuspend: (() -> Unit)? = null,
        focus: SessionMenuItem = SessionMenuItem.Resume,
        onCheckpoint: (() -> Unit)? = null,
        onReview: (() -> Unit)? = null,
        onLan: (() -> Unit)? = null,
    ): Dialog {
        val full = onHud != null && onControls != null && hudMode != null
        val sheet = LunetSheet(activity, SessionMenuText.menuTitle, compact = true, inlineDescriptions = true)
            .text(SessionMenuText.menuBody)
        val entries = if (full) SessionMenuPolicy.menu(exitDesktop = onExitDesktop != null, padEdit = onPadEdit != null,
                quickSwitch = onQuickSwitch != null)
            else SessionMenuPolicy.items(exitDesktop = onExitDesktop != null)
        for (item in entries) {
            when (item) {
                SessionMenuItem.Resume -> sheet.action(item.label, icon = R.drawable.ic_play) {}
                SessionMenuItem.Home -> {
                    sheet.action(item.label, icon = R.drawable.ic_back,
                        description = SessionMenuText.homeDescription, action = onHome)
                    if (onSuspend != null) sheet.action(uiText(R.string.session_pause_home), icon = R.drawable.ic_arcade_pause,
                        description = uiText(R.string.session_pause_warning), action = onSuspend)
                    if (onCheckpoint != null) sheet.action(uiText(R.string.session_end_checkpoint), icon = R.drawable.ic_save_archive,
                        description = uiText(R.string.session_backup), action = onCheckpoint)
                }
                SessionMenuItem.Input -> {
                    sheet.action(item.label, icon = R.drawable.ic_input_pad, action = onInput)
                    if (onLan != null) sheet.action(uiText(R.string.library_lan), icon = R.drawable.ic_players, action = onLan)
                }
                SessionMenuItem.Hud -> if (onHud != null && hudMode != null) {
                    sheet.action(item.label, icon = R.drawable.ic_performance,
                        description = hudMode.label, action = onHud)
                    if (onReview != null) sheet.action(SessionMenuText.review, icon = R.drawable.ic_gamepad,
                        description = uiText(R.string.session_performance), action = onReview)
                    HandheldPowerSheet.addTo(sheet, activity)
                }
                SessionMenuItem.Controls -> sheet.action(item.label, icon = R.drawable.ic_gamepad) { onControls?.invoke() }
                SessionMenuItem.PadEdit -> sheet.action(item.label, icon = R.drawable.ic_touch) { onPadEdit?.invoke() }
                SessionMenuItem.QuickSwitch -> sheet.action(item.label, icon = R.drawable.ic_display) { onQuickSwitch?.invoke() }
                SessionMenuItem.ReportProblem -> {
                    if (!full) HandheldPowerSheet.addTo(sheet, activity)
                    sheet.action(item.label, icon = R.drawable.ic_info,
                        description = SessionMenuText.reportProblemDescription) { reportProblem(activity) }
                }
                SessionMenuItem.ExitDesktop -> sheet.action(item.label, icon = R.drawable.ic_disconnect,
                    description = SessionMenuText.exitDesktopDescription) { onExitDesktop?.invoke() }
                SessionMenuItem.End -> sheet.action(item.label, icon = R.drawable.ic_arcade_exit,
                    destructive = true, action = onEnd)
            }
        }
        return sheet.show().also { focusRow(it, focus.label) }
    }

    /** Opens the existing local diagnostic package (share or save). Nothing is uploaded. */
    fun reportProblem(activity: Activity) {
        DiagnosticScreen(activity).exportNow()
    }

    /** Restore the row used to open a sub-page, or the safe resume action on first entry. */
    private fun focusRow(dialog: Dialog, label: String) {
        val root = dialog.window?.decorView ?: return
        root.post {
            val found = ArrayList<View>()
            root.findViewsWithText(found, label, View.FIND_VIEWS_WITH_CONTENT_DESCRIPTION)
            found.firstOrNull { it.isFocusable && it.contentDescription?.startsWith(label) == true }?.requestFocus()
        }
    }

    fun showControls(activity: Activity, onBack: () -> Unit): Dialog {
        val sheet = LunetSheet(activity, HomeUiText.controlsTitle, compact = true, inlineDescriptions = true)
        for ((keys, meaning) in SessionMenuPolicy.shortcuts) sheet.view(shortcutRow(activity, keys, meaning))
        sheet.action(HomeUiText.takeoverBack, icon = R.drawable.ic_back, action = onBack)
        return sheet.show().also { focusRow(it, HomeUiText.takeoverBack) }
    }

    private fun shortcutRow(activity: Activity, keys: String, meaning: String): View =
        LinearLayout(activity).apply {
            gravity = Gravity.CENTER_VERTICAL
            minimumHeight = activity.dp(36)
            contentDescription = uiText(R.string.label_and_description, keys, meaning)
            addView(LunetStyle.text(activity, keys, 13f).apply {
                gravity = Gravity.CENTER
                background = LunetStyle.shape(activity, LunetStyle.panel, 8, LunetStyle.border)
                setPadding(activity.dp(10), activity.dp(4), activity.dp(10), activity.dp(4))
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            }, LinearLayout.LayoutParams(activity.dp(132), -2))
            addView(LunetStyle.text(activity, meaning, 13f, LunetStyle.secondary).apply {
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            }, LinearLayout.LayoutParams(0, -2, 1f).apply { leftMargin = activity.dp(14) })
        }

    fun confirmEnd(activity: Activity, onEnd: () -> Unit): Dialog =
        LunetSheet(activity, SessionMenuText.confirmTitle, compact = true, inlineDescriptions = true)
            .text(SessionMenuText.confirmBody)
            .action(SessionMenuText.resume, icon = R.drawable.ic_play) {}
            .action(SessionMenuText.end, icon = R.drawable.ic_arcade_exit, destructive = true, action = onEnd)
            .show()

    fun showInput(
        activity: Activity,
        state: SessionInputState,
        onTogglePad: () -> Unit,
        onToggleTouchpad: () -> Unit,
        onKeyboard: (() -> Unit)?,
        gyroDescription: String? = null,
        onGyroSettings: (() -> Unit)? = null,
        hotkeyBarShown: Boolean = false,
        onToggleHotkeyBar: (() -> Unit)? = null,
        onPadProfiles: (() -> Unit)? = null,
    ): Dialog =
        LunetSheet(activity, SessionMenuText.input, compact = true, inlineDescriptions = true)
            .action(SessionMenuText.pad, selected = state.padShown, icon = R.drawable.ic_input_pad,
                description = if (state.padShown) SessionMenuText.shown else SessionMenuText.hidden, action = onTogglePad)
            .apply {
                if (onPadProfiles != null) {
                    action(uiText(R.string.session_pad_settings), icon = R.drawable.ic_settings,
                        description = uiText(R.string.session_pad_hint), action = onPadProfiles)
                }
                action(SessionMenuText.touchpad, selected = state.touchpad, icon = R.drawable.ic_input_mouse,
                    description = if (state.touchpad) SessionMenuText.touchpadOn else SessionMenuText.touchpadOff,
                    action = onToggleTouchpad)
                if (onKeyboard != null) {
                    action(SessionMenuText.keyboard, icon = R.drawable.ic_keyboard, action = onKeyboard)
                }
                if (onToggleHotkeyBar != null) {
                    action(uiText(R.string.session_hotkeys), icon = R.drawable.ic_keyboard, selected = hotkeyBarShown,
                        description = if (hotkeyBarShown) SessionMenuText.shown else SessionMenuText.hidden,
                        action = onToggleHotkeyBar)
                }
                if (onGyroSettings != null) {
                    action(uiText(R.string.session_gyro), icon = R.drawable.ic_library_tune,
                        description = gyroDescription.orEmpty(), action = onGyroSettings)
                }
            }
            .show()
}
