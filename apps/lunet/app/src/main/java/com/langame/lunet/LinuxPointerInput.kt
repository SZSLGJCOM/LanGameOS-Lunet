package com.langame.lunet

import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import kotlin.math.abs
import kotlin.math.roundToInt

internal enum class PointerMode {
    Absolute,
    Relative,
}

/** Count displacement across samples, excluding centroid jumps when fingers join or leave. */
internal class PointerTap(private val slop: Float) {
    private var x = 0f
    private var y = 0f
    private var pending = false

    fun begin() {
        x = 0f
        y = 0f
        pending = true
    }

    fun move(dx: Float, dy: Float) {
        if (!pending) return
        x += dx
        y += dy
        if (abs(x) + abs(y) > slop) pending = false
    }

    fun finish(dx: Float, dy: Float, durationMs: Long): Boolean {
        move(dx, dy)
        val tapped = pending && durationMs < 250L
        pending = false
        return tapped
    }

    fun cancel() { pending = false }
}

/**
 * Pointer and keyboard input for the Linux guest, routed through [NativeBridge] using the session handle.
 *
 * Absolute mode maps the finger onto the guest seat (`movePointerAbsolute`) so a press happens
 * where the overlay cursor already is. Relative mode keeps the previous touchpad: slide to move,
 * a stationary tap clicks at the current seat (not under the finger). A physical mouse still
 * moves by hover deltas. Hardware keyboards go through [remoteKey].
 */
internal class LinuxPointerInput(
    private val density: Float,
    private val sendKey: (Long, RemoteKey, Boolean, Int) -> Unit = { h, key, down, mask ->
        NativeBridge.keyboardKey(h, key.scanCode, key.extended, down, mask)
    },
    private val handle: () -> Long,
) {
    val mapper = PointerCoordinateMapper()
    var mode: PointerMode = PointerMode.Absolute
    var onSeatMoved: ((Float, Float, Boolean) -> Unit)? = null
    var onGuestClick: (() -> Unit)? = null
    var onTouchTap: (() -> Unit)? = null

    private var lastX = 0f
    private var lastY = 0f
    private var remainderX = 0f
    private var remainderY = 0f
    private val tap = PointerTap(TAP_SLOP_DP * density)
    private var maxPointers = 0
    private var hoverValid = false
    private val mouseHolds = InputHolds<Int> { index, down ->
        val h = handle()
        h != 0L && sendInput {
            if (down) onGuestClick?.invoke()
            NativeBridge.mouseButton(h, index, if (down) PRESS else RELEASE)
        }
    }
    private var hardwareModifiers = 0
    // Only the first press and last release change the mask, regardless of input source.
    private val heldModifiers = mutableSetOf<RemoteKey>()
    private val keys = InputHolds<RemoteKey> { key, down ->
        val h = handle()
        if (key.modifier != 0) {
            if (down) heldModifiers.add(key) else heldModifiers.remove(key)
        }
        val mask = heldModifiers.fold(hardwareModifiers) { bits, held -> bits or held.modifier }
        val accepted = h != 0L && sendInput { sendKey(h, key, down, mask) }
        if (!accepted && down) heldModifiers.remove(key)
        accepted
    }
    private var pressed = false
    private var ignorePress = false
    private var packedSeat = Long.MIN_VALUE
    private var cursorHidden = false
    val hasLiveSeat get() = packedSeat != Long.MIN_VALUE
    val seatX get() = if (hasLiveSeat) (packedSeat ushr 32).toFloat() else 0f
    val seatY get() = if (hasLiveSeat) (packedSeat and 0xffffffffL).toFloat() else 0f
    var seatRevision = 0L
        private set

    fun touch(event: MotionEvent): Boolean {
        val h = handle()
        if (h == 0L) return false
        if (event.isFromSource(InputDevice.SOURCE_MOUSE)) return mouseTouch(h, event)
        if (event.actionMasked == MotionEvent.ACTION_DOWN) tap.begin()
        if (event.actionMasked == MotionEvent.ACTION_CANCEL) tap.cancel()
        return if (mode == PointerMode.Absolute) absoluteTouch(h, event) else relativeTouch(h, event)
    }

    /** While the keyboard is open, a completed tap places the caret. Panning never presses a key. */
    fun typingTap(rawX: Float, rawY: Float) {
        val h = handle()
        if (h == 0L || BUTTON_LEFT in mouseHolds) return
        if (mode == PointerMode.Absolute && !emitAbsolute(h, mapper.toGuest(rawX, rawY))) return
        onGuestClick?.invoke()
        sendInput { NativeBridge.mouseButton(h, BUTTON_LEFT, CLICK) }
    }

    private fun absoluteTouch(h: Long, event: MotionEvent): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                lastX = event.rawX
                lastY = event.rawY
                remainderX = 0f
                remainderY = 0f
                maxPointers = 1
                val point = mapper.toGuest(event.rawX, event.rawY)
                ignorePress = !emitAbsolute(h, point)
                if (!ignorePress) {
                    pressed = mouseHolds.set(BUTTON_LEFT, TOUCH, true)
                }
            }
            MotionEvent.ACTION_POINTER_DOWN -> {
                maxPointers = maxOf(maxPointers, event.pointerCount)
                lastX = centroidRawX(event)
                lastY = centroidRawY(event)
                if (pressed) {
                    mouseHolds.set(BUTTON_LEFT, TOUCH, false)
                    pressed = false
                }
                ignorePress = true
            }
            MotionEvent.ACTION_MOVE -> {
                val x = if (event.pointerCount >= 2) centroidRawX(event) else event.rawX
                val y = if (event.pointerCount >= 2) centroidRawY(event) else event.rawY
                tap.move(x - lastX, y - lastY)
                if (event.pointerCount >= 2) {
                    remainderX += (lastX - x) / (WHEEL_STEP_DP * density)
                    remainderY += (lastY - y) / (WHEEL_STEP_DP * density)
                    val dx = remainderX.toInt()
                    val dy = remainderY.toInt()
                    if (dx != 0 || dy != 0) {
                        sendInput { NativeBridge.scrollPointer(h, dx, dy) }
                        remainderX -= dx
                        remainderY -= dy
                    }
                } else if (!ignorePress || pressed) {
                    emitAbsolute(h, mapper.toGuest(event.rawX, event.rawY))
                }
                lastX = x
                lastY = y
            }
            MotionEvent.ACTION_POINTER_UP -> {
                lastX = centroidRawX(event, event.actionIndex)
                lastY = centroidRawY(event, event.actionIndex)
            }
            MotionEvent.ACTION_UP -> {
                val tapped = tap.finish(event.rawX - lastX, event.rawY - lastY, event.eventTime - event.downTime)
                val notify = pressed && maxPointers == 1 && tapped
                releasePress()
                if (notify) onTouchTap?.invoke()
            }
            MotionEvent.ACTION_CANCEL -> releasePress()
        }
        return true
    }

    private fun relativeTouch(h: Long, event: MotionEvent): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                lastX = event.x
                lastY = event.y
                remainderX = 0f
                remainderY = 0f
                maxPointers = 1
            }
            MotionEvent.ACTION_POINTER_DOWN -> {
                maxPointers = maxOf(maxPointers, event.pointerCount)
                lastX = centroidX(event)
                lastY = centroidY(event)
            }
            MotionEvent.ACTION_MOVE -> {
                val x = centroidX(event)
                val y = centroidY(event)
                tap.move(x - lastX, y - lastY)
                if (event.pointerCount >= 2) {
                    remainderX += (lastX - x) / (WHEEL_STEP_DP * density)
                    remainderY += (lastY - y) / (WHEEL_STEP_DP * density)
                    val dx = remainderX.toInt()
                    val dy = remainderY.toInt()
                    if (dx != 0 || dy != 0) {
                        sendInput { NativeBridge.scrollPointer(h, dx, dy) }
                        remainderX -= dx
                        remainderY -= dy
                    }
                } else {
                    remainderX += (x - lastX) / density
                    remainderY += (y - lastY) / density
                    val dx = remainderX.toInt()
                    val dy = remainderY.toInt()
                    if (dx != 0 || dy != 0) {
                        applyPackedSeat(sendSeat { NativeBridge.movePointer(h, dx, dy) })
                        remainderX -= dx
                        remainderY -= dy
                    }
                }
                lastX = x
                lastY = y
            }
            MotionEvent.ACTION_POINTER_UP -> {
                lastX = centroidX(event, event.actionIndex)
                lastY = centroidY(event, event.actionIndex)
            }
            MotionEvent.ACTION_UP -> {
                if (tap.finish(event.x - lastX, event.y - lastY, event.eventTime - event.downTime)) {
                    val index = if (maxPointers >= 2) BUTTON_RIGHT else BUTTON_LEFT
                    if (index !in mouseHolds) {
                        onGuestClick?.invoke()
                        if (sendInput { NativeBridge.mouseButton(h, index, CLICK) } && index == BUTTON_LEFT) {
                            onTouchTap?.invoke()
                        }
                    }
                }
            }
            MotionEvent.ACTION_CANCEL -> releasePress()
        }
        return true
    }

    fun generic(event: MotionEvent): Boolean {
        val h = handle()
        if (h == 0L || !event.isFromSource(InputDevice.SOURCE_MOUSE)) return false
        when (event.actionMasked) {
            MotionEvent.ACTION_HOVER_ENTER -> {
                lastX = event.x
                lastY = event.y
                hoverValid = true
            }
            MotionEvent.ACTION_HOVER_MOVE -> moveTo(h, event)
            MotionEvent.ACTION_HOVER_EXIT -> hoverValid = false
            MotionEvent.ACTION_SCROLL -> {
                val dx = event.getAxisValue(MotionEvent.AXIS_HSCROLL).toInt()
                val dy = -event.getAxisValue(MotionEvent.AXIS_VSCROLL).toInt()
                if (dx != 0 || dy != 0) sendInput { NativeBridge.scrollPointer(h, dx, dy) }
            }
            MotionEvent.ACTION_BUTTON_PRESS, MotionEvent.ACTION_BUTTON_RELEASE ->
                mouseButtons(event.deviceId, event.buttonState)
            else -> return false
        }
        return true
    }

    fun key(event: KeyEvent): Boolean {
        val h = handle()
        if (h == 0L || event.keyCode == KeyEvent.KEYCODE_BACK) return false
        if (event.action != KeyEvent.ACTION_DOWN && event.action != KeyEvent.ACTION_UP) return false
        val key = remoteKey(event.keyCode) ?: return false
        if (event.repeatCount == 0 || event.action == KeyEvent.ACTION_UP) {
            hardwareKey(event.deviceId, key, event.action == KeyEvent.ACTION_DOWN, remoteModifiers(event))
        }
        return true
    }

    fun hardwareKey(deviceId: Int, key: RemoteKey, down: Boolean, modifiers: Int) {
        hardwareModifiers = modifiers
        keys.set(key, deviceId, down)
    }

    fun releaseDevice(deviceId: Int) {
        // Android can disconnect a keyboard without sending the corresponding key ups.
        // Only modifiers still held by a live input source survive the last event's snapshot.
        hardwareModifiers = 0
        keys.releaseOwner(deviceId)
        mouseHolds.releaseOwner(deviceId)
    }

    fun mapping(binding: PadBinding, down: Boolean): Boolean {
        val key = binding.key ?: return mouseHolds.set(requireNotNull(binding.mouse), PAD, down)
        return keys.set(key, PAD, down)
    }

    fun shortcut(key: RemoteKey, down: Boolean): Boolean = keys.set(key, TOUCH, down)

    fun move(dx: Int, dy: Int) {
        val h = handle()
        if (h != 0L) applyPackedSeat(sendSeat { NativeBridge.movePointer(h, dx, dy) })
    }

    fun release() {
        tap.cancel()
        hardwareModifiers = 0
        keys.release()
        mouseHolds.release()
        pressed = false
        hoverValid = false
        ignorePress = false
    }

    fun publishSeat() {
        if (hasLiveSeat) onSeatMoved?.invoke(seatX, seatY, !cursorHidden)
    }

    fun resetSeat() {
        if (hasLiveSeat && !cursorHidden) onSeatMoved?.invoke(seatX, seatY, false)
        packedSeat = Long.MIN_VALUE
        cursorHidden = false
        seatRevision++
    }

    /** Pick up native movement (e.g. resize) without rolling back newer local input. */
    fun syncCursor(cursor: GuestLaunchStatus.Cursor, polledRevision: Long) {
        val seat = if (seatRevision == polledRevision) cursor.seat else packedSeat
        if (seat == Long.MIN_VALUE) return
        if (seat == packedSeat && cursorHidden == cursor.hidden) return
        cursorHidden = cursor.hidden
        applyPackedSeat(seat)
    }

    /** Place the seat at the visible default only after a real packed ack. */
    fun requestVisibleDefaultSeat(): Boolean {
        if (hasLiveSeat) {
            publishSeat()
            return true
        }
        val h = handle()
        if (h == 0L) return false
        val x = ((mapper.guestW - 1f) * 0.68f).roundToInt().coerceAtLeast(0)
        val y = ((mapper.guestH - 1f) * 0.38f).roundToInt().coerceAtLeast(0)
        applyPackedSeat(sendSeat { NativeBridge.movePointerAbsolute(h, x, y) })
        return hasLiveSeat
    }

    private fun mouseTouch(h: Long, event: MotionEvent): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_MOVE -> moveTo(h, event)
        }
        if (event.actionMasked == MotionEvent.ACTION_CANCEL) mouseHolds.releaseOwner(event.deviceId)
        else mouseButtons(event.deviceId, event.buttonState)
        return true
    }

    private fun moveTo(h: Long, event: MotionEvent) {
        if (hoverValid) {
            remainderX += (event.x - lastX) / density
            remainderY += (event.y - lastY) / density
            val dx = remainderX.toInt()
            val dy = remainderY.toInt()
            if (dx != 0 || dy != 0) {
                applyPackedSeat(sendSeat { NativeBridge.movePointer(h, dx, dy) })
                remainderX -= dx
                remainderY -= dy
            }
        }
        lastX = event.x
        lastY = event.y
        hoverValid = true
    }

    private fun mouseButtons(deviceId: Int, state: Int) {
        for ((mask, button) in MOUSE_BUTTONS) {
            mouseHolds.set(button, deviceId, state and mask != 0)
        }
    }

    private fun emitAbsolute(h: Long, point: GuestPoint): Boolean {
        val x = point.x.roundToInt()
        val y = point.y.roundToInt()
        val ack = sendSeat { NativeBridge.movePointerAbsolute(h, x, y) }
        return applyAbsoluteSeat(x, y, ack) && point.inside
    }

    /** A point in the black bars gets an edge position for the arrow only. */
    fun applyAbsoluteSeat(x: Int, y: Int, ack: Long): Boolean {
        if (ack == Long.MIN_VALUE) return false
        applyPackedSeat(ack)
        return seatX == x.toFloat() && seatY == y.toFloat()
    }

    /**
     * Ignores [IllegalStateException] when the native guest session has already closed (for
     * example during game exit, focus loss, or surface teardown) so `:runtime` never crashes
     * on a stale handle.
     */
    private inline fun sendInput(block: () -> Unit): Boolean = try {
        block()
        true
    } catch (_: IllegalStateException) {
        false
    }

    private inline fun sendSeat(block: () -> Long): Long = try {
        block()
    } catch (_: IllegalStateException) {
        Long.MIN_VALUE
    }

    private fun applyPackedSeat(packed: Long) {
        if (packed == Long.MIN_VALUE) return
        packedSeat = packed
        seatRevision++
        publishSeat()
    }

    private fun releasePress() {
        if (pressed) {
            mouseHolds.set(BUTTON_LEFT, TOUCH, false)
            pressed = false
        }
        ignorePress = false
    }

    private fun centroidX(event: MotionEvent, skip: Int = -1): Float = centroid(event, skip) { event.getX(it) }
    private fun centroidY(event: MotionEvent, skip: Int = -1): Float = centroid(event, skip) { event.getY(it) }
    private fun centroidRawX(event: MotionEvent, skip: Int = -1): Float = centroid(event, skip) { event.getRawX(it) }
    private fun centroidRawY(event: MotionEvent, skip: Int = -1): Float = centroid(event, skip) { event.getRawY(it) }

    private inline fun centroid(event: MotionEvent, skip: Int, coord: (Int) -> Float): Float {
        var sum = 0f
        var n = 0
        for (i in 0 until event.pointerCount) if (i != skip) {
            sum += coord(i)
            n++
        }
        return if (n == 0) 0f else sum / n
    }

    private companion object {
        // Hardware uses its Android device ID, including -1 for the virtual keyboard.
        const val TOUCH = Int.MIN_VALUE
        const val PAD = Int.MIN_VALUE + 1
        const val BUTTON_LEFT = 0
        const val BUTTON_RIGHT = 1
        const val PRESS = 0
        const val RELEASE = 1
        const val CLICK = 2
        const val TAP_SLOP_DP = 8f
        const val WHEEL_STEP_DP = 24f
        val MOUSE_BUTTONS = listOf(
            MotionEvent.BUTTON_PRIMARY to BUTTON_LEFT,
            MotionEvent.BUTTON_SECONDARY to BUTTON_RIGHT,
        )
    }
}
