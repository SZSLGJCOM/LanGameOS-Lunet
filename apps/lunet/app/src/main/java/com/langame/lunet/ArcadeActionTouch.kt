package com.langame.lunet

import android.view.MotionEvent
import android.view.View

/** Android splits the gesture per child. Translate each stream back to cabinet coordinates so a
 * finger that started on A can reach B, while the direction and system controls stay separate. */
internal class ArcadeActionTouch(
    private val change: (Int, Boolean) -> Unit,
    private val haptic: (View) -> Unit,
) : View.OnTouchListener {
    private var held = 0
    private val touch = PadTouch(
        button = { bit, down ->
            held = if (down) held or bit else held and bit.inv()
            true
        },
        stick = { _, _, _, _ -> },
        menu = {},
    )
    private var buttons = emptyList<View>()
    private var layout: PadTouchLayout? = null
    private var endingTouch = false

    fun arrange(width: Int, height: Int, actions: List<View>, extra: View?, chord: ActionChord) {
        cancel()
        if (actions.isEmpty() || minOf(width, height) <= 0) return
        buttons = if (extra == null) actions else actions + extra
        val controls = buttons.mapIndexed { index, button ->
            val id = if (button === extra) ACTION_CHORD_ID else button.tag as String
            PadControl(id, id, PadKind.Button, (button.left + button.right) * .5f / width,
                (button.top + button.bottom) * .5f / height, button.height.toFloat() / minOf(width, height),
                keyCode = if (button === extra) ACTION_CHORD_CODE else ArcadeInput.action(index + 1))
        }
        layout = PadTouchLayout(controls, width, height, chord = chord,
            actionIds = actions.mapTo(mutableSetOf()) { it.tag as String })
    }

    // Send all new bits from one finger as a single update. A frame sampled between two JNI
    // calls must not see only half of a dedicated combination.
    private fun publish(before: Int, source: View?) {
        val released = before and held.inv()
        val added = held and before.inv()
        if (released != 0) change(released, false)
        if (added != 0) {
            change(added, true)
            source?.let(haptic)
        }
        layout?.targets?.forEachIndexed { index, target -> buttons[index].isPressed = touch.pressed(target) }
    }

    fun cancel() {
        if (!touch.touching) return
        val before = held
        touch.cancel()
        publish(before, null)
    }

    // A screen reader's click goes through the same ownership rules as a physical finger.
    fun accessiblePress(index: Int, pressed: Boolean) {
        if (endingTouch) return
        val pad = layout ?: return
        val target = pad.targets.getOrNull(index) ?: return
        val before = held
        val id = -1 - index
        if (pressed) touch.down(id, pad, target.x, target.y, target) else touch.up(id)
        publish(before, buttons[index])
    }

    override fun onTouch(view: View, event: MotionEvent): Boolean {
        val pad = layout ?: return true
        val index = event.actionIndex
        val before = held
        var click = false
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> {
                val target = pad.targets.getOrNull(buttons.indexOf(view)) ?: return true
                touch.down(event.getPointerId(index), pad, event.getX(index) + view.left,
                    event.getY(index) + view.top, target)
                view.parent?.requestDisallowInterceptTouchEvent(true)
            }
            MotionEvent.ACTION_MOVE -> {
                var moved = false
                for (i in 0 until event.pointerCount) {
                    if (touch.move(event.getPointerId(i), event.getX(i) + view.left, event.getY(i) + view.top)) moved = true
                }
                if (!moved) return true
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> {
                click = touch.up(event.getPointerId(index)) && event.actionMasked == MotionEvent.ACTION_UP
            }
            MotionEvent.ACTION_CANCEL -> touch.cancel()
            else -> return true
        }
        publish(before, view)
        if (!touch.touching) view.parent?.requestDisallowInterceptTouchEvent(false)
        if (click) {
            endingTouch = true
            try { view.performClick() } finally { endingTouch = false }
        }
        return true
    }
}
