package com.langame.lunet

import android.content.Context
import android.graphics.Canvas
import android.view.InputDevice
import android.view.MotionEvent
import android.view.View
import org.json.JSONArray
import kotlin.math.hypot

/** Rust supplies the game profile and remapped outputs. Local placements override its geometry. */
internal class VirtualPadView(context: Context) : View(context) {
    private var base: List<PadControl> = emptyList()
    private var controls: List<PadControl> = emptyList()
    private var bindings: Map<String, String> = emptyMap()
    private var actionIds: Set<String> = emptySet()
    private var placements: Map<String, PadPlacement> = emptyMap()
    private var profileOpacity = ScreenPadLayout.DEFAULT_OPACITY
    private var localOpacity: Double? = null
    private var alphaFraction = .5f
    private val screenLoc = IntArray(2)
    private val painter = PadPainter()
    private var geometry = PadTouchLayout(emptyList(), 0, 0)
    private var lastDrawNs = 0L
    private val pointers = PadTouchPointers()
    private val pad = PadTouch(
        button = { code, down -> onButton?.invoke(code, down) == true },
        stick = { axisX, x, axisY, y -> onStick?.invoke(axisX, x, axisY, y) },
        menu = { onMenu?.let { open -> post { open() } } },
    )
    private var editingControl = false
    private var tracking = false

    val touching: Boolean get() = pad.touching || pointers.active
    val displayedControls: List<PadControl> get() = controls
    val profileControls: List<PadControl> get() = controls.filterNot { it.keyCode == ACTION_CHORD_CODE }
    var actionChoices: Map<Int, String> = emptyMap()
        private set
    var chord = ActionChord()
        set(value) {
            if (field == value) return
            releaseAll()
            field = value
            relayout()
        }
    var skin: PadSkin = PadSkin.MONO
        set(value) { field = value; invalidate() }
    var buttonLabels: Map<Int, String> = emptyMap()
        set(value) { field = value; invalidate() }

    var onMenu: (() -> Unit)? = null
    var onPlacementChanged: ((String, PadPlacement) -> Unit)? = null
    var onButton: ((Int, Boolean) -> Boolean)? = null
    var onStick: ((Int, Float, Int, Float) -> Unit)? = null
    var onPointer: ((MotionEvent) -> Boolean)? = null

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        super.onLayout(changed, left, top, right, bottom)
        getLocationOnScreen(screenLoc)
        if (changed) {
            releaseAll()
            relayout()
        }
    }

    var editing = false
        set(value) {
            if (field == value) return
            releaseAll()
            field = value
            invalidate()
        }
    private var editIndex = -1
    /** The edited control and its group (D-pad) at the start of the gesture. */
    private var editGroup: List<PadControl> = emptyList()
    private var dragX = 0f
    private var dragY = 0f
    private var pinchStart = 0f

    val opacity: Double get() = localOpacity ?: profileOpacity

    /** The player's own opacity, or null when the profile's applies. */
    val ownOpacity: Double? get() = localOpacity

    /** Apply a `controls` array and the profile's opacity / visibility. */
    fun setProfile(array: JSONArray, opacity: Double, show: Boolean) {
        releaseAll()
        val names = mutableMapOf<String, String>()
        base = ScreenPadLayout.withMenuKey((0 until array.length()).map { array.getJSONObject(it) }.mapNotNull {
            val kind = PadKind.of(it.optString("kind")) ?: return@mapNotNull null
            val id = it.optString("id", it.optString("label"))
            names[id] = it.optString("bind", id)
            PadControl(
                id = id,
                label = if (kind == PadKind.Menu) it.optString("label", HomeUiText.padMenuKey) else it.optString("label", it.optString("id")),
                kind = kind,
                x = it.getDouble("x").toFloat(), y = it.getDouble("y").toFloat(), size = it.getDouble("size").toFloat(),
                keyCode = if (kind == PadKind.Button) it.getInt("keyCode") else -1,
                axisX = it.optInt("axisX", -1), axisY = it.optInt("axisY", -1),
                group = it.optString("group").takeIf { g -> g.isNotEmpty() },
            )
        })
        bindings = names
        actionIds = padActionIds(base, bindings)
        actionChoices = base.filter { it.id in actionIds }.associate { it.keyCode to it.shortLabel }
        profileOpacity = opacity
        relayout()
        visibility = if (show) VISIBLE else GONE
    }

    /** The player's own layout for this game (empty / null: the profile's). */
    fun setLocalLayout(placements: Map<String, PadPlacement>, opacity: Double?) {
        if (touching) releaseAll()
        this.placements = placements
        localOpacity = opacity
        relayout()
    }

    /** The player's own placements (only what was moved; saved locally). */
    fun placements(): Map<String, PadPlacement> = placements

    /** What Rust `setInputLayout` gets: every control, or none when nothing was moved. */
    fun writeBackPlacements(): Map<String, PadPlacement> =
        ScreenPadLayout.writeBack(placements - ACTION_CHORD_ID, profileControls)

    private fun relayout() {
        controls = ScreenPadLayout.applyPlacements(base, placements)
        val keys = chord.active(actionChoices.keys)
        if (keys.isNotEmpty()) {
            val p = placements[ACTION_CHORD_ID] ?: placeChord(controls, bindings, width, height)
            val label = chord.label(actionChoices).takeIf { it.length <= 5 } ?: uiText(R.string.controls_chord_count, keys.size)
            controls = controls + PadControl(ACTION_CHORD_ID, label, PadKind.Button, p.x, p.y, p.size, ACTION_CHORD_CODE)
        }
        geometry = PadTouchLayout(controls, width, height, bindings, chord, actionIds)
        alphaFraction = opacity.toFloat().coerceIn(0.1f, 1f)
        invalidate()
    }

    override fun onDraw(canvas: Canvas) {
        lastDrawNs = System.nanoTime()
        painter.draw(canvas, geometry, skin, alphaFraction, buttonLabels, pad, editing, editGroup)
    }

    /** Split the gesture by pointer id. A held key must never become a mouse finger or vice versa. */
    fun touch(event: MotionEvent): Boolean {
        if (visibility != VISIBLE || controls.isEmpty() || event.isFromSource(InputDevice.SOURCE_MOUSE)) return false
        val action = event.actionMasked
        if (action == MotionEvent.ACTION_DOWN) getLocationOnScreen(screenLoc)
        fun px(i: Int) = event.getRawX(i) - screenLoc[0]
        fun py(i: Int) = event.getRawY(i) - screenLoc[1]
        if (editing) return edit(event, ::px, ::py)
        if (action == MotionEvent.ACTION_DOWN) {
            if (touching) releaseAll()
            tracking = true
        }
        if (!tracking) return false

        val index = event.actionIndex
        val id = event.getPointerId(index)
        var visualDirty = false
        when (action) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> {
                if (pad.down(id, geometry, px(index), py(index))) {
                    visualDirty = true
                } else if (onPointer != null) {
                    pointers.add(id, event.eventTime)
                } else if (action == MotionEvent.ACTION_DOWN) {
                    tracking = false
                    return false
                }
            }
            MotionEvent.ACTION_MOVE -> {
                for (i in 0 until event.pointerCount) {
                    if (pad.move(event.getPointerId(i), px(i), py(i))) visualDirty = true
                }
            }
            MotionEvent.ACTION_POINTER_UP, MotionEvent.ACTION_UP -> {
                visualDirty = pad.up(id, cancelled = event.pointerCancelled)
            }
            MotionEvent.ACTION_CANCEL -> {
                visualDirty = pad.touching
                pad.cancel()
            }
            else -> return false
        }
        onPointer?.let { pointers.dispatch(event, it) }
        if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) {
            tracking = false
            if (touching) releaseAll()
        }
        // Do not redraw a full-screen translucent layer at the touch sampling rate. The game
        // still gets every stick update; schedule the trailing redraw even if the finger stops.
        if (visualDirty) {
            val leftNs = 14_000_000L - (System.nanoTime() - lastDrawNs)
            if (action == MotionEvent.ACTION_MOVE && leftNs > 0) postInvalidateDelayed(leftNs / 1_000_000L + 1)
            else invalidate()
        }
        return true
    }

    /** Edit mode: one finger drags the control it started on, a second finger resizes it. */
    private fun edit(event: MotionEvent, px: (Int) -> Float, py: (Int) -> Float): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                editIndex = geometry.targets.indexOf(geometry.hit(px(0), py(0)))
                editingControl = editIndex >= 0
                if (!editingControl) { invalidate(); return false }
                editGroup = ScreenPadLayout.members(controls, controls[editIndex])
                dragX = px(0); dragY = py(0)
            }
            MotionEvent.ACTION_POINTER_DOWN -> {
                if (!editingControl || event.pointerCount < 2) return editingControl
                editGroup = ScreenPadLayout.members(controls, controls[editIndex])
                pinchStart = hypot(px(0) - px(1), py(0) - py(1))
            }
            MotionEvent.ACTION_MOVE -> {
                if (!editingControl) return false
                val next = if (event.pointerCount >= 2 && pinchStart > 0f) {
                    ScreenPadLayout.scaledGroup(editGroup, hypot(px(0) - px(1), py(0) - py(1)) / pinchStart)
                } else if (width > 0 && height > 0) {
                    ScreenPadLayout.movedGroup(editGroup, (px(0) - dragX) / width, (py(0) - dragY) / height)
                } else return true
                placements = placements + next
                relayout()
            }
            MotionEvent.ACTION_POINTER_UP -> {
                if (!editingControl) return false
                // Back to dragging from where the remaining finger is now.
                pinchStart = 0f
                editGroup = ScreenPadLayout.members(controls, controls[editIndex])
                val keep = if (event.actionIndex == 0) 1 else 0
                dragX = px(keep); dragY = py(keep)
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                if (!editingControl) return false
                editingControl = false
                val c = controls.getOrNull(editIndex)
                if (c != null) for (m in ScreenPadLayout.members(controls, c)) onPlacementChanged?.invoke(m.id, PadPlacement(m.x, m.y, m.size))
                editGroup = emptyList()
                pinchStart = 0f
            }
            else -> return editingControl
        }
        invalidate()
        return true
    }

    /** Cancels both streams, including an active mouse press. Keep consuming until the last lift. */
    fun releaseAll() {
        pad.cancel()
        pointers.cancel(onPointer)
        editingControl = false
        editIndex = -1
        editGroup = emptyList()
        pinchStart = 0f
        invalidate()
    }

    // The activity can route touches directly, even when Android has no attached touch target.
    override fun setVisibility(visibility: Int) {
        if (visibility != VISIBLE && visibility != this.visibility) releaseAll()
        super.setVisibility(visibility)
    }

    override fun onVisibilityChanged(changedView: View, visibility: Int) {
        super.onVisibilityChanged(changedView, visibility)
        if (changedView !== this && visibility != VISIBLE) releaseAll()
    }

    override fun onDetachedFromWindow() {
        releaseAll()
        super.onDetachedFromWindow()
    }
}
