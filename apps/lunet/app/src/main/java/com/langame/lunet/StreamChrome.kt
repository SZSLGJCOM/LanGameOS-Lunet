package com.langame.lunet

import android.content.Context
import android.content.res.ColorStateList
import android.view.Gravity
import android.widget.LinearLayout
import android.widget.ProgressBar

internal class StreamChrome(context: Context, back: () -> Unit, keyboard: () -> Unit,
    input: () -> Unit, private val picture: () -> Unit, private val details: () -> Unit,
    disconnect: () -> Unit, private val performance: () -> Unit, toggleHud: () -> Unit) : GameChrome(
    context, uiText(R.string.stream_back_to_devices), back, uiText(R.string.stream_menu),
    GameMenuAction(R.drawable.ic_disconnect, uiText(R.string.stream_disconnect), uiText(R.string.stream_disconnect_hint), disconnect), keyboard,
) {
    private var hud: StreamSessionHudView? = null
    private var controlsHeight = 0
    private var typing = false
    private var restoreToolbar = true

    fun setTyping(shown: Boolean) {
        if (shown == typing) return
        typing = shown
        if (shown) restoreToolbar = toolbarVisible
        setToolbarVisible(!shown && restoreToolbar)
        keyboardHandle(shown)
        hud?.let { if (it.visibility != GONE) it.visibility = if (shown) INVISIBLE else VISIBLE }
    }

    fun updateControls(height: Int, keyboardVisible: Boolean) {
        keyboardButton.isSelected = keyboardVisible
        if (height == controlsHeight) return
        controlsHeight = height
        requestLayout()
    }

    fun attachHud(view: StreamSessionHudView) {
        hud = view
        addView(view, LayoutParams(-2, -2))
    }

    private val keyboardButton = tool(R.drawable.ic_keyboard, uiText(R.string.controls_keyboard), keyboard)
    private val inputButton = tool(R.drawable.ic_display, uiText(R.string.stream_input), input)
    private var inputModeShown = StreamInputMode.WATCH
    private val connectionState = LinearLayout(context).apply {
        gravity = Gravity.CENTER_VERTICAL
        setPadding(dp(18), dp(14), dp(18), dp(14))
        background = LunetStyle.shape(context, LunetStyle.glass, 18, LunetStyle.glassBorder)
    }
    private val connectionMessage = LunetStyle.text(context, uiText(R.string.stream_preparing_picture), 15f).apply {
        maxWidth = dp(240)
        accessibilityLiveRegion = ACCESSIBILITY_LIVE_REGION_POLITE
    }

    init {
        performanceTool(toggleHud, performance)
        autoHideEnabled = false
        connectionState.addView(ProgressBar(context).apply {
            contentDescription = uiText(R.string.stream_connection_progress)
            indeterminateTintList = ColorStateList.valueOf(LunetStyle.accent)
        }, LinearLayout.LayoutParams(dp(20), dp(20)).apply { marginEnd = dp(10) })
        connectionState.addView(connectionMessage)
        addView(connectionState, 0, LayoutParams(-2, -2, Gravity.CENTER))
    }

    fun beginConnection() {
        // Before the first frame Back cancels connection, so keep the actions reachable.
        autoHideEnabled = false
        setToolbarVisible(true)
    }

    fun render(hostName: String, target: VideoTarget?, playing: Boolean, message: String, keyboardReady: Boolean,
        inputMode: StreamInputMode, waitingForHost: Boolean = true) {
        if (playing) autoHideEnabled = true
        val connecting = waitingForHost && !playing
        val status = when {
            connecting -> ""
            playing && target != null -> uiText(R.string.stream_target_fps, target.width, target.height, target.fps.toInt())
            else -> message.substringBefore('\n')
        }
        identify(hostName, status, playing)
        keyboardButton.isEnabled = keyboardReady
        keyboardButton.alpha = if (keyboardReady) 1f else LunetStyle.disabledAlpha
        if (inputMode != inputModeShown) {
            inputModeShown = inputMode
            inputButton.setImageResource(when (inputMode) {
                StreamInputMode.WATCH -> R.drawable.ic_display
                StreamInputMode.DIRECT -> R.drawable.ic_touch
                StreamInputMode.TOUCHPAD -> R.drawable.ic_input_mouse
                StreamInputMode.GAMEPAD -> R.drawable.ic_input_pad
            })
            inputButton.isSelected = inputMode != StreamInputMode.WATCH
        }
        connectionState.visibility = if (connecting) VISIBLE else GONE
        if (connecting) {
            val progress = message.substringBefore('\n').ifBlank { uiText(R.string.stream_preparing_picture) }
            if (connectionMessage.text != progress) connectionMessage.text = progress
        }
    }

    override fun menuItems() = listOf(
        GameMenuAction(R.drawable.ic_display, HomeUiText.pictureSettings, uiText(R.string.stream_picture_hint), picture),
        GameMenuAction(R.drawable.ic_performance, HomeUiText.hudMenu, uiText(R.string.stream_hud_hint), performance),
        GameMenuAction(R.drawable.ic_info, uiText(R.string.stream_playback_details), uiText(R.string.stream_playback_details_hint), details),
    )

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        hud?.let {
            val params = it.layoutParams as LayoutParams
            val bottom = params.gravity and Gravity.VERTICAL_GRAVITY_MASK == Gravity.BOTTOM
            params.topMargin = if (bottom || !toolbarVisible) 0 else headerSpace(widthMeasureSpec)
            params.bottomMargin = if (bottom) controlsHeight else 0
        }
        super.onMeasure(widthMeasureSpec, heightMeasureSpec)
    }
}
