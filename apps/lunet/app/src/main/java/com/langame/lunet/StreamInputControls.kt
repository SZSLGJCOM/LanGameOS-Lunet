package com.langame.lunet

import android.content.Context
import android.hardware.input.InputManager
import android.view.Gravity
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.widget.FrameLayout

/** Input destination for a PC stream or a local guest. */
internal interface StreamInputTarget {
    fun inputPermissions(): Int
    fun inputReady(): Boolean
    fun movePointer(x: Int, y: Int)
    fun scrollPointer(x: Int, y: Int)
    fun pointerButton(right: Boolean, pressed: Boolean)
    fun pointerClick(right: Boolean)
    fun releasePointer()
    fun keyboardKey(key: RemoteKey, pressed: Boolean, modifiers: Int)
    fun gamepadButton(button: Int, pressed: Boolean)
    fun gamepadAxis(axis: Int, value: Int)
}

/** Coordinates cover the complete streamed image. Local guests use their own pixel space. */
internal interface DirectStreamInputTarget : StreamInputTarget {
    fun hasPresentedFrame(): Boolean
    fun movePointerAbsolute(x: Int, y: Int)
}

/** The active player owns every input view, callback, and release for its connection generation. */
internal class StreamInputControls(private val context: Context, private val area: FrameLayout,
    private val viewport: StreamViewport, private val chrome: StreamChrome,
    private val resized: () -> Unit, private val devicesChanged: () -> Unit,
    private val failed: (String) -> Unit) : InputManager.InputDeviceListener {
    private var owner: StreamInputTarget? = null
    private var pointer: TouchpadControls? = null
    private var gamepad: GamepadControls? = null
    private var keyboardRequested = false
    private var phone: StreamPhoneKeyboard? = null
    private var defaultPending = true
    private val gyro = GyroAimController(
        context,
        onStick = { rx, ry -> gamepad?.setGyroStick(rx, ry) },
        onMouseDelta = { dx, dy ->
            val current = owner
            if (current != null && mode == StreamInputMode.GAMEPAD && pointerAllowed) {
                apply(current) { it.movePointer(dx, dy) }
            }
        },
    )
    private val inputManager = context.getSystemService(InputManager::class.java)
    private val mainHandler = android.os.Handler(android.os.Looper.getMainLooper())
    private val coalesce = TrailingCoalesce()
    private var listening = true
    private val coalescedRefresh = Runnable {
        coalesce.fired()
        devicesChanged()
    }
    var mode = StreamInputMode.WATCH
        private set
    val keyboardVisible: Boolean get() = phone != null || pointer?.keyboardVisible == true
    val reservedHeight: Int get() = phone?.height ?: pointer?.reservedHeight ?: 0
    val controlsHeight: Int get() = pointer?.height ?: 0
    val pointerAllowed: Boolean get() = owner?.inputPermissions()?.and(2) == 2
    val keyboardAllowed: Boolean get() = owner?.inputPermissions()?.and(4) == 4
    val clipboardAllowed: Boolean get() = owner?.inputPermissions()?.and(8) == 8
    val scrollAllowed: Boolean get() = owner?.inputPermissions()?.and(32) == 32
    val desktopAllowed: Boolean get() = pointerAllowed || keyboardAllowed
    val gamepadAllowed: Boolean get() = owner?.inputPermissions()?.and(1) == 1

    init { inputManager.registerInputDeviceListener(this, mainHandler) }

    fun bind(player: StreamInputTarget?) {
        if (owner !== player) {
            detach(); owner = player
            viewport.typing.clearTarget()
        }
        val permissions = owner?.inputPermissions() ?: 0
        val waitingForPicture = player is DirectStreamInputTarget &&
            (defaultPending || mode == StreamInputMode.DIRECT) && !player.hasPresentedFrame()
        val ready = player?.inputReady() == true && !waitingForPicture
        if (phone != null && (!ready || permissions and 4 == 0)) closePhone()
        if (defaultPending && ready && permissions and INPUT_PERMISSION_KNOWN != 0) {
            defaultPending = false
            if (player is DirectStreamInputTarget && permissions and 2 != 0) mode = StreamInputMode.DIRECT
        }
        when (streamInputBinding(mode, ready, permissions)) {
            StreamInputBinding.PENDING -> {
                // Surface teardown and a new owner's pending grant suspend input.
                // Neither is evidence that the host revoked the user's selection.
                if (pointer != null || gamepad != null) detach()
            }
            StreamInputBinding.REVOKED -> select(StreamInputMode.WATCH)
            StreamInputBinding.READY -> {
                if (pointer == null && gamepad == null) attachSelected()
                pointer?.setPermissions(permissions and 2 != 0, permissions and 4 != 0)
            }
        }
    }

    /** Called on an explicit disconnect. Surface replacement keeps even an explicit WATCH. */
    fun resetSelection() {
        select(StreamInputMode.WATCH)
        defaultPending = true
    }

    fun select(next: StreamInputMode) {
        detach()
        defaultPending = false
        mode = when {
            next == StreamInputMode.DIRECT && (owner !is DirectStreamInputTarget || !pointerAllowed) -> StreamInputMode.WATCH
            next == StreamInputMode.TOUCHPAD && !desktopAllowed -> StreamInputMode.WATCH
            next == StreamInputMode.GAMEPAD && !gamepadAllowed -> StreamInputMode.WATCH
            else -> next
        }
        keyboardRequested = false
        attachSelected()
    }

    private fun moveAbsolute(target: DirectStreamInputTarget, x: Int, y: Int): Boolean {
        if (owner !== target || !pointerAllowed || !target.hasPresentedFrame()) return false
        apply(target) { target.movePointerAbsolute(x, y) }
        return owner === target && mode == StreamInputMode.DIRECT
    }

    private fun attachSelected() {
        if (mode == StreamInputMode.WATCH) return
        val current = owner ?: return
        if (!current.inputReady()) return
        when (mode) {
            StreamInputMode.WATCH -> Unit
            StreamInputMode.DIRECT, StreamInputMode.TOUCHPAD -> {
                val direct = (current as? DirectStreamInputTarget)?.takeIf { mode == StreamInputMode.DIRECT }
                if (mode == StreamInputMode.DIRECT && direct?.hasPresentedFrame() != true) return
                val absolute = direct?.let { target -> { x: Int, y: Int -> moveAbsolute(target, x, y) } }
                pointer = TouchpadControls(context, viewport, object : PointerActions {
                    override fun move(x: Int, y: Int) { if (pointerAllowed) apply(current) { it.movePointer(x, y) } }
                    override fun scroll(x: Int, y: Int) { if (scrollAllowed) apply(current) { it.scrollPointer(x, y) } }
                    override fun button(right: Boolean, pressed: Boolean) { if (pointerAllowed) apply(current) { it.pointerButton(right, pressed) } }
                    override fun click(right: Boolean) { if (pointerAllowed) apply(current) { it.pointerClick(right) } }
                    override fun releaseAll() = apply(current) { it.releasePointer() }
                    override fun key(key: RemoteKey, pressed: Boolean, modifiers: Int) {
                        if (keyboardAllowed) apply(current) {
                            it.keyboardKey(key, pressed, modifiers)
                            if (pressed) viewport.typing.edited()
                        }
                    }
                }, absolute).also {
                    it.addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> resized() }
                    area.addView(it, FrameLayout.LayoutParams(-1, -2, Gravity.BOTTOM))
                    it.setPermissions(pointerAllowed, keyboardAllowed)
                    it.showKeyboard(keyboardRequested && keyboardAllowed)
                }
            }
            StreamInputMode.GAMEPAD -> {
                gamepad = GamepadControls(context, object : GamepadActions {
                    override fun button(index: Int, pressed: Boolean) { if (gamepadAllowed) apply(current) { it.gamepadButton(index, pressed) } }
                    override fun axis(index: Int, value: Int) { if (gamepadAllowed) apply(current) { it.gamepadAxis(index, value) } }
                    override fun releaseAll() = apply(current) { it.releasePointer() }
                }).also { pad ->
                    pad.onLeftTriggerChanged = { gyro.setLeftTriggerPressed(it) }
                    area.addView(pad, FrameLayout.LayoutParams(-1, -1))
                }
                gyro.start()
            }
        }
        chrome.bringToFront()
        area.requestApplyInsets()
        area.post { resized() }
    }

    fun showPhoneKeyboard() {
        val current = owner as? StreamTextTarget ?: return
        if (!keyboardAllowed || !current.inputReady() || phone != null) return
        if (mode != StreamInputMode.TOUCHPAD && mode != StreamInputMode.DIRECT) select(StreamInputMode.TOUCHPAD)
        keyboardRequested = false
        pointer?.showKeyboard(false)
        if (owner !== current) return
        pointer?.visibility = View.INVISIBLE
        val keyboard = StreamPhoneKeyboard(area, viewport, current,
            { owner === current && current.inputReady() && keyboardAllowed }, resized, ::closePhone)
        phone = keyboard
        keyboard.show()
    }

    private fun closePhone() {
        val keyboard = phone ?: return
        phone = null
        keyboard.close()
        pointer?.visibility = View.VISIBLE
        resized()
    }

    fun showKeyboard(show: Boolean) {
        closePhone()
        if (show && !keyboardAllowed) return
        if (show && mode != StreamInputMode.TOUCHPAD && mode != StreamInputMode.DIRECT) select(StreamInputMode.TOUCHPAD)
        keyboardRequested = show
        pointer?.showKeyboard(show)
    }

    fun insets(left: Int, right: Int, bottom: Int) {
        pointer?.setPadding(left + context.dp(20), context.dp(6), right + context.dp(20), bottom + context.dp(12))
        gamepad?.setPadding(left + context.dp(24), context.dp(12), right + context.dp(24), bottom + context.dp(24))
    }

    fun cancel() { gyro.stop(); pointer?.cancel(); gamepad?.cancel() }
    fun reloadGamepadPreferences() { gamepad?.reloadPreferences(); gyro.reloadPreferences() }
    fun dispatch(event: KeyEvent): Boolean = gamepad?.dispatch(event) == true || pointer?.dispatchKeyboard(event) == true
    fun motion(event: MotionEvent): Boolean = gamepad?.motion(event) == true

    fun detach() {
        // Surface recreation revokes the old connection's controls immediately, but
        // preserves the user's choice until the new generation is authorized.
        closePhone()
        gyro.stop()
        viewport.cancelGesture()
        pointer?.let { keyboardRequested = it.keyboardVisible }
        val oldPointer = pointer; pointer = null
        val oldGamepad = gamepad; gamepad = null
        oldPointer?.let { it.detach(); area.removeView(it) }
        oldGamepad?.let { it.cancel(); area.removeView(it) }
        area.post { resized() }
    }

    /** Drop the main-thread listener while this Activity is stopped (a Linux session in front). */
    fun pause() {
        closePhone()
        gyro.stop()
        if (!listening) return
        listening = false
        mainHandler.removeCallbacks(coalescedRefresh)
        coalesce.fired()
        inputManager.unregisterInputDeviceListener(this)
    }

    fun resume() {
        if (gamepad != null) gyro.start()
        if (listening) return
        listening = true
        inputManager.registerInputDeviceListener(this, mainHandler)
    }

    fun close() {
        pause()
        detach()
        owner = null
    }

    private fun scheduleRefresh() {
        if (coalesce.schedule()) {
            mainHandler.postDelayed(coalescedRefresh, SessionPollPolicy.INPUT_DEVICE_COALESCE_MS)
        }
    }

    private fun apply(current: StreamInputTarget, action: (StreamInputTarget) -> Unit) {
        if (owner !== current) return
        try { action(current) } catch (failure: Exception) {
            val authorized = when (mode) {
                StreamInputMode.DIRECT -> pointerAllowed
                StreamInputMode.TOUCHPAD -> desktopAllowed
                StreamInputMode.GAMEPAD -> gamepadAllowed
                StreamInputMode.WATCH -> false
            }
            if (!authorized && current.inputReady()) {
                // A host revocation may race the last UI poll. Its input epoch
                // already neutralized held controls; media keeps its owner.
                mode = StreamInputMode.WATCH; detach(); devicesChanged()
                return
            }
            owner = null // Fence cleanup callbacks before the Activity releases this generation.
            failed(failure.message ?: failure.javaClass.simpleName)
        }
    }

    private fun releaseDevice(deviceId: Int) {
        gamepad?.releaseDevice(deviceId)
        pointer?.releaseDevice(deviceId)
        scheduleRefresh()
    }

    override fun onInputDeviceAdded(deviceId: Int) { scheduleRefresh() }
    override fun onInputDeviceChanged(deviceId: Int) = releaseDevice(deviceId)
    override fun onInputDeviceRemoved(deviceId: Int) = releaseDevice(deviceId)
}
