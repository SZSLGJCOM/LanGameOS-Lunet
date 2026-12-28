package com.langame.lunet

import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.min

/** Bit order follows the four D-pad buttons: up, down, left, right. */
internal fun padDirections(x: Float, y: Float): Int {
    if (hypot(x, y) < .22f) return 0
    val edge = .41421356f // tan(22.5°), equal sectors for the eight compass points
    var mask = 0
    if (abs(y) >= abs(x) * edge) mask = if (y < 0f) 1 else 2
    if (abs(x) >= abs(y) * edge) mask = mask or (if (x < 0f) 4 else 8)
    return mask
}

/** Pixel geometry shared by hit testing, painting and editing. */
internal class PadTarget(val control: PadControl, val bind: String, width: Int, height: Int) {
    val x = control.x * width
    val y = control.y * height
    val radius = control.size * min(width, height) / 2f
    val shoulder = bind == "L1" || bind == "R1" || bind == "L2" || bind == "R2"
    val halfWidth = when {
        shoulder || bind == ACTION_CHORD_ID -> radius * 1.36f
        bind == "START" || bind == "SELECT" || control.kind == PadKind.Menu -> radius * 1.25f
        else -> radius
    }
    val halfHeight = if (halfWidth > radius) .82f * radius else radius

    fun contains(dx: Float, dy: Float): Boolean {
        val margin = radius * (if (shoulder || control.kind == PadKind.Stick) .30f else .25f)
        return if (halfWidth > radius) abs(dx) <= halfWidth + margin && abs(dy) <= halfHeight + margin
        else dx * dx + dy * dy <= (radius + margin) * (radius + margin)
    }
}

/** A continuous eight-way thumb surface, only for a complete cross, never for separate custom keys. */
internal class PadCross private constructor(val arms: List<PadTarget>) {
    val x = (arms[2].x + arms[3].x) / 2f
    val y = (arms[0].y + arms[1].y) / 2f
    val rx = arms[3].x - x + arms[3].radius
    val ry = arms[1].y - y + arms[1].radius

    fun contains(px: Float, py: Float) = hypot((px - x) / rx, (py - y) / ry) <= 1.08f
    fun directions(px: Float, py: Float) = padDirections((px - x) / rx, (py - y) / ry)

    companion object {
        private val names = listOf("DPAD_UP", "DPAD_DOWN", "DPAD_LEFT", "DPAD_RIGHT")

        fun from(targets: List<PadTarget>): PadCross? {
            val arms = names.map { name -> targets.singleOrNull { it.bind == name } ?: return null }
            val (up, down, left, right) = arms
            if (up.y >= down.y || left.x >= right.x) return null
            val cross = PadCross(arms)
            // Legacy layouts can position directions independently. Don't capture the blank screen
            // between distant controls or misclassify a D-pad arranged as a row of buttons.
            if (abs(up.x - cross.x) > up.radius || abs(down.x - cross.x) > down.radius ||
                abs(left.y - cross.y) > left.radius || abs(right.y - cross.y) > right.radius ||
                cross.rx > 6f * maxOf(left.radius, right.radius) || cross.ry > 6f * maxOf(up.radius, down.radius)
            ) return null
            return cross
        }
    }
}

internal class PadTouchLayout(
    controls: List<PadControl>, width: Int, height: Int, bindings: Map<String, String> = emptyMap(),
    chord: ActionChord = ActionChord(), actionIds: Set<String> = padActionIds(controls, bindings),
) {
    val targets = controls.map { PadTarget(it, bindings[it.id] ?: it.id, width, height) }
    val cross = PadCross.from(targets)
    private val actions = targets.filter { it.control.id in actionIds }
    private val byCode = actions.associateBy { it.control.keyCode }
    val combo = chord.active(byCode.keys).map { byCode.getValue(it) }
    private val pairs = buildList {
        if (chord.rolling) for ((i, target) in actions.withIndex()) {
            for (j in i + 1 until actions.size) {
                val pair = ActionPair(target, actions[j])
                if (pair.adjacent(targets)) add(pair)
            }
        }
    }

    fun canRoll(target: PadTarget) = pairs.isNotEmpty() && target in actions

    fun bridge(x: Float, y: Float, hit: PadTarget?): ActionPair? =
        pairs.firstOrNull { (hit == null || it.other(hit) != null) && it.contains(x, y) }

    fun adjacent(held: List<PadTarget>, target: PadTarget) =
        pairs.any { it.other(target) in held }

    fun hit(x: Float, y: Float): PadTarget? {
        var best: PadTarget? = null
        var bestDistance = Float.MAX_VALUE
        for (target in targets) {
            val dx = x - target.x
            val dy = y - target.y
            val d = dx * dx + dy * dy
            if (d < bestDistance && target.contains(dx, dy)) {
                bestDistance = d
                best = target
            }
        }
        if (best != null) return best
        // The central dead zone belongs to the D-pad too. A thumb can start there and roll outward.
        return cross?.takeIf { it.contains(x, y) }?.arms?.minByOrNull { hypot(x - it.x, y - it.y) }
    }
}

/**
 * A pointer owns a single stick, menu, cross or set of actions until lift. Aggregate by the
 * remapped key code so a chord and a second finger can hold the same output independently.
 */
internal class PadTouch(
    private val button: (Int, Boolean) -> Boolean,
    private val stick: (Int, Float, Int, Float) -> Unit,
    private val menu: () -> Unit,
) {
    private class Contact(val target: PadTarget, layout: PadTouchLayout) {
        val cross = layout.cross?.takeIf { target in it.arms }
        val rolling = layout.takeIf { it.canRoll(target) }
        val held = mutableListOf<PadTarget>()
        var directions = 0
        var dx = 0f
        var dy = 0f

        fun holds(code: Int) = held.any { it.control.keyCode == code }
    }

    private val fingers = linkedMapOf<Int, Contact>()
    private val accepted = mutableSetOf<Int>()
    val touching: Boolean get() = fingers.isNotEmpty()

    fun pressed(target: PadTarget): Boolean = when {
        target.control.kind != PadKind.Button -> owner(target) != null
        target.control.keyCode == ACTION_CHORD_CODE -> owner(target)?.held?.all { it.control.keyCode in accepted } == true
        else -> target.control.keyCode in accepted && fingers.values.any { target in it.held }
    }

    private fun owner(target: PadTarget) = fingers.values.firstOrNull { it.target === target }
    fun knobX(target: PadTarget) = owner(target)?.dx ?: 0f
    fun knobY(target: PadTarget) = owner(target)?.dy ?: 0f

    /** False means the pointer started outside the pad and belongs to the mouse. */
    fun down(id: Int, layout: PadTouchLayout, x: Float, y: Float, overrideTarget: PadTarget? = null): Boolean {
        val hit = layout.hit(x, y)
        val pair = layout.bridge(x, y, hit)
        val target = hit ?: pair?.first ?: overrideTarget ?: return false
        if (target.control.keyCode == ACTION_CHORD_CODE && layout.combo.isEmpty()) return false
        val contact = Contact(target, layout)
        fingers[id] = contact
        when (target.control.kind) {
            PadKind.Button -> when {
                contact.cross != null -> move(id, x, y)
                target.control.keyCode == ACTION_CHORD_CODE -> layout.combo.forEach { add(contact, it) }
                pair != null -> {
                    add(contact, pair.first)
                    add(contact, pair.second)
                }
                else -> add(contact, target)
            }
            PadKind.Stick -> moveStick(contact, x, y, initial = true)
            PadKind.Menu -> Unit
        }
        return true
    }

    /** Returns true for a visual change. A button remains held if the finger slips off it. */
    fun move(id: Int, x: Float, y: Float): Boolean {
        val contact = fingers[id] ?: return false
        val cross = contact.cross
        if (cross != null) {
            val mask = cross.directions(x, y)
            if (mask == contact.directions) return false
            contact.directions = mask
            val vertical = when (mask and 3) { 1 -> cross.arms[0]; 2 -> cross.arms[1]; else -> null }
            val horizontal = when (mask and 12) { 4 -> cross.arms[2]; 8 -> cross.arms[3]; else -> null }
            val before = contact.held.toList()
            contact.held.clear()
            if (vertical != null) contact.held.add(vertical)
            if (horizontal != null) contact.held.add(horizontal)
            // Release before pressing the opposite direction. A remap may even join the two.
            before.forEach { releaseIfIdle(it.control.keyCode) }
            vertical?.let { press(it.control.keyCode) }
            if (horizontal != null && horizontal.control.keyCode != vertical?.control?.keyCode) press(horizontal.control.keyCode)
            return true
        }
        val layout = contact.rolling
        if (layout != null) {
            val hit = layout.hit(x, y)
            val bridge = layout.bridge(x, y, hit)
            if (bridge != null && (bridge.first in contact.held || bridge.second in contact.held)) {
                return add(contact, bridge.first) || add(contact, bridge.second)
            }
            return hit != null && hit !in contact.held && layout.adjacent(contact.held, hit) && add(contact, hit)
        }
        return contact.target.control.kind == PadKind.Stick && moveStick(contact, x, y)
    }

    private fun add(contact: Contact, target: PadTarget): Boolean {
        if (target in contact.held) return false
        contact.held.add(target)
        press(target.control.keyCode)
        return true
    }

    private fun press(code: Int) {
        if (code !in accepted && button(code, true)) accepted.add(code)
    }

    private fun releaseIfIdle(code: Int) {
        if (fingers.values.none { it.holds(code) } && accepted.remove(code)) button(code, false)
    }

    private fun moveStick(contact: Contact, x: Float, y: Float, initial: Boolean = false): Boolean {
        val target = contact.target
        // Use the same neutral centre as the stream pad and reach full tilt at 85% of the ring.
        val r = (target.radius * .85f).coerceAtLeast(1f)
        val dx = (x - target.x) / r
        val dy = (y - target.y) / r
        val len = hypot(dx, dy)
        val scale = if (len <= .08f) 0f else ((min(1f, len) - .08f) / .92f) / len
        val nextX = dx * scale
        val nextY = dy * scale
        if (!initial && nextX == contact.dx && nextY == contact.dy) return false
        contact.dx = nextX
        contact.dy = nextY
        if (owner(target) !== contact) return false
        val c = target.control
        stick(c.axisX, nextX, c.axisY, nextY)
        return true
    }

    fun up(id: Int, cancelled: Boolean = false): Boolean {
        val contact = fingers[id] ?: return false
        val target = contact.target
        val c = target.control
        val controlling = owner(target) === contact
        fingers.remove(id)
        when (c.kind) {
            PadKind.Button -> contact.held.forEach { releaseIfIdle(it.control.keyCode) }
            PadKind.Menu -> if (!cancelled && owner(target) == null) menu()
            PadKind.Stick -> if (controlling) stick(c.axisX, knobX(target), c.axisY, knobY(target))
        }
        return true
    }

    /** Focus loss, ACTION_CANCEL, visibility changes or editing must never open a menu or transfer a stick. */
    fun cancel() {
        if (!touching) return
        val sticks = fingers.values.map { it.target }.filter { it.control.kind == PadKind.Stick }.distinct()
        fingers.clear()
        for (code in accepted) button(code, false)
        accepted.clear()
        for (target in sticks) stick(target.control.axisX, 0f, target.control.axisY, 0f)
    }
}
