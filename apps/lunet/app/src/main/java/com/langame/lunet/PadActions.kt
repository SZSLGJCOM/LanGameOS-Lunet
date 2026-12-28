package com.langame.lunet

import android.view.KeyEvent
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min

// The extra button is local to the overlay. Neither this id nor its sentinel is a guest binding.
internal const val ACTION_CHORD_ID = "lunet+chord"
internal const val ACTION_CHORD_CODE = -2

private val actionNames = setOf("A", "B", "X", "Y", "L1", "L2", "R1", "R2")

/** Exclude both a remapped system/direction key and a face key remapped to one. */
internal fun padActionIds(controls: List<PadControl>, bindings: Map<String, String>): Set<String> =
    controls.filter {
        it.kind == PadKind.Button && (bindings[it.id] ?: it.id) in actionNames &&
            it.keyCode in KeyEvent.KEYCODE_BUTTON_A..KeyEvent.KEYCODE_BUTTON_R2
    }.mapTo(mutableSetOf()) { it.id }

internal val PadControl.shortLabel: String get() = when (label) {
    "THUMBL" -> "L3"
    "THUMBR" -> "R3"
    "L1" -> "LB"
    "L2" -> "LT"
    "R1" -> "RB"
    "R2" -> "RT"
    else -> label
}

/** Prefer free space beside the right thumb. Custom layouts can put a stick at that spot. */
internal fun placeChord(
    controls: List<PadControl>, bindings: Map<String, String>, width: Int, height: Int,
): PadPlacement {
    val size = .16f
    val radius = min(width, height) * size / 2f
    val occupied = controls.map { PadTarget(it, bindings[it.id] ?: it.id, width, height) }
    var best = PadPlacement(.72f, .43f, size)
    var bestClearance = Float.NEGATIVE_INFINITY
    for (y in listOf(.43f, .34f, .53f, .63f, .25f, .75f)) {
        for (x in listOf(.72f, .65f, .80f, .58f, .89f, .50f, .41f)) {
            val clearance = occupied.minOf { other ->
                max(abs(other.x - x * width) - other.halfWidth - radius * 1.36f,
                    abs(other.y - y * height) - other.halfHeight - radius * .82f)
            }
            if (clearance > bestClearance) {
                best = PadPlacement(x, y, size)
                bestClearance = clearance
                if (clearance >= radius * .20f) return best
            }
        }
    }
    return best
}

/** A narrow touch area bridging two neighbouring keys, including gaps wider than their hit slop. */
internal class ActionPair(val first: PadTarget, val second: PadTarget) {
    private val x = (first.x + second.x) / 2f
    private val y = (first.y + second.y) / 2f
    private val dx = second.x - first.x
    private val dy = second.y - first.y
    private val distance = hypot(dx, dy)
    private val radius = min(first.radius, second.radius)

    fun adjacent(targets: List<PadTarget>): Boolean {
        val span = first.radius + second.radius
        // Allow the default wide-screen Xbox diamond. Never span a third key or a stick.
        if (radius <= 0f || distance < span * .65f || distance > span * 2f) return false
        return targets.none { other ->
            other !== first && other !== second && hypot(other.x - x, other.y - y) <= distance * .52f
        }
    }

    fun contains(px: Float, py: Float): Boolean {
        val ox = px - x
        val oy = py - y
        return abs(ox * dx + oy * dy) <= .42f * radius * distance &&
            abs(ox * dy - oy * dx) <= .65f * radius * distance
    }

    fun other(target: PadTarget) = when (target) {
        first -> second
        second -> first
        else -> null
    }
}
