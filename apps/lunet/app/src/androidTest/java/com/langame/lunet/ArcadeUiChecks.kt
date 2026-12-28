package com.langame.lunet

import android.app.Instrumentation
import android.content.ContextWrapper
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Rect
import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import android.widget.LinearLayout

/** -e arcadeReview true. No emulator core, game file or write to the user's library is required. */
internal fun verifyArcadeControls(instrumentation: Instrumentation): String {
    val activity = launchProbeActivity(instrumentation)
    instrumentation.onMainChecked("Arcade controls and layout") {
        val bounds = activity.window.decorView
        val width = bounds.width
        val height = bounds.height
        check(width > height)
        val frame = Bitmap.createBitmap(320, 180, Bitmap.Config.ARGB_8888)
        frame.eraseColor(0xff101014.toInt())
        check(cropArcadePreview(frame) == null)
        val paint = android.graphics.Paint().apply { color = android.graphics.Color.BLACK }
        Canvas(frame).drawRect(40f, 0f, 280f, 180f, paint)
        check(cropArcadePreview(frame)?.width == 240)
        frame.eraseColor(0xff101014.toInt())
        Canvas(frame).drawRect(93f, 0f, 228f, 180f, paint)
        check(cropArcadePreview(frame)?.width == 135)
        val square = Bitmap.createBitmap(120, 120, Bitmap.Config.ARGB_8888)
        square.eraseColor(0xff101014.toInt())
        Canvas(square).drawRect(0f, 15f, 120f, 105f, paint)
        val cropped = checkNotNull(cropArcadePreview(square))
        check(cropped.height == 90)
        check(!cropped.hasArcadePicture())
        paint.color = android.graphics.Color.WHITE
        Canvas(cropped).drawRect(1f, 1f, 40f, 4f, paint)
        check(!cropped.hasArcadePicture())
        paint.color = android.graphics.Color.BLUE
        Canvas(cropped).drawRect(20f, 30f, 60f, 70f, paint)
        check(cropped.hasArcadePicture())
        fun View.tagged(tag: String) = requireNotNull(findViewWithTag<View>(tag)) { "Missing $tag" }
        fun place(view: View) {
            view.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY))
            view.layout(0, 0, width, height)
        }
        for (count in 0..6) for (size in listOf(100, 130)) for (camera in listOf(-1, 0, 1)) {
            val input = ArcadeInput(2)
            var pauses = 0
            val config = ControllerConfiguration(sizePercent = size, haptics = false,
                layout = if (size == 100) ControllerLayout.STICK else ControllerLayout.DIRECTION)
            val pad = ArcadePad(activity, count, input::touch, config,
                ArcadePadLayout(size, config.opacityPercent, (camera + 1) * 50))
            val inset = activity.dp(8)
            val cutout = activity.dp(44)
            pad.setPadding(inset + (if (camera < 0) cutout else 0), inset,
                inset + (if (camera > 0) cutout else 0), inset + activity.dp(24))
            place(pad)
            check(width - pad.leftRail - pad.rightRail > 0)
            val targets = mutableListOf<Rect>()
            for (i in 0 until pad.childCount) {
                val button = pad.getChildAt(i)
                val hit = Rect().also(button::getHitRect)
                check(hit.width() >= activity.dp(48) && hit.height() >= activity.dp(48)) { "Small ${button.tag}" }
                check(hit.left >= pad.paddingLeft && hit.right <= width - pad.paddingRight &&
                    hit.top >= pad.paddingTop && hit.bottom <= height - pad.paddingBottom) { "Clipped ${button.tag} $hit" }
                check(hit.right <= pad.leftRail || hit.left >= width - pad.rightRail) { "Over game ${button.tag} $hit" }
                check(targets.none { Rect.intersects(it, hit) }) { "Overlap at count=$count, size=$size, ${button.tag} $hit $targets" }
                targets += hit
            }
            fun send(view: View, type: Int, x: Float = 0.5f, y: Float = 0.5f) {
                val now = SystemClock.uptimeMillis()
                val event = MotionEvent.obtain(now, now, type, x * view.width, y * view.height, 0)
                try { check(view.dispatchTouchEvent(event)) } finally { event.recycle() }
            }
            val stick = pad.tagged("arcade-direction")
            if (count == 0) check(pad.findViewWithTag<View>("arcade-action-1") == null)
            if (count == 4 && camera == 0 && config.layout == ControllerLayout.STICK) {
                // Motion within a sector should move the cap while keeping the same direction.
                fun View.snapshot() = Bitmap.createBitmap(this.width, this.height, Bitmap.Config.ARGB_8888)
                    .also { draw(Canvas(it)) }
                val rest = stick.snapshot()
                send(stick, MotionEvent.ACTION_DOWN, 0.65f)
                check(input.player1 == ArcadeInput.RIGHT)
                val midway = stick.snapshot()
                send(stick, MotionEvent.ACTION_MOVE, 0.95f)
                check(input.player1 == ArcadeInput.RIGHT && !midway.sameAs(stick.snapshot()))
                send(stick, MotionEvent.ACTION_MOVE, 0.55f)
                check(!input.touching)
                send(stick, MotionEvent.ACTION_UP)
                check(!input.touching && rest.sameAs(stick.snapshot()))

                val key = pad.tagged("arcade-action-1")
                val idle = key.snapshot()
                send(key, MotionEvent.ACTION_DOWN)
                check(input.player1 == ArcadeInput.action(1) && !idle.sameAs(key.snapshot()))
                send(key, MotionEvent.ACTION_CANCEL)
                check(!input.touching && idle.sameAs(key.snapshot()))
            }
            send(stick, MotionEvent.ACTION_DOWN, 0.85f, 0.15f)
            val diagonal = ArcadeInput.UP or ArcadeInput.RIGHT
            check(input.player1 == diagonal)
            for (i in 1..count) {
                val button = pad.tagged("arcade-action-$i")
                send(button, MotionEvent.ACTION_DOWN)
                check(input.player1 == diagonal or ArcadeInput.action(i))
                send(button, MotionEvent.ACTION_UP)
                check(input.player1 == diagonal)
            }
            send(stick, MotionEvent.ACTION_MOVE, 0.1f, 0.9f)
            check(input.player1 == ArcadeInput.LEFT or ArcadeInput.DOWN)
            send(stick, MotionEvent.ACTION_CANCEL)
            check(!input.touching)
            if (count >= 2) {
                val a = pad.tagged("arcade-action-1")
                val b = pad.tagged("arcade-action-2")
                val pair = ArcadeInput.action(1) or ArcadeInput.action(2)
                fun finger(type: Int, first: View, last: View = first) {
                    send(pad, type, (first.left + first.right + last.left + last.right) / (4f * width),
                        (first.top + first.bottom + last.top + last.bottom) / (4f * height))
                }
                finger(MotionEvent.ACTION_DOWN, a, b)
                check(input.player1 == pair && a.isPressed && b.isPressed)
                finger(MotionEvent.ACTION_UP, a, b)
                check(input.player1 == 0 && !a.isPressed && !b.isPressed)
                finger(MotionEvent.ACTION_DOWN, a)
                check(input.player1 == ArcadeInput.action(1))
                finger(MotionEvent.ACTION_MOVE, b)
                finger(MotionEvent.ACTION_MOVE, a)
                check(input.player1 == pair && a.isPressed && b.isPressed)
                finger(MotionEvent.ACTION_CANCEL, a)
                check(!input.touching && !a.isPressed && !b.isPressed)
                pad.applyChord(ActionChord(rolling = false))
                place(pad)
                finger(MotionEvent.ACTION_DOWN, a)
                finger(MotionEvent.ACTION_MOVE, b)
                check(input.player1 == ArcadeInput.action(1) && a.isPressed && !b.isPressed)
                finger(MotionEvent.ACTION_UP, b)
                check(!input.touching)
                pad.applyChord(ActionChord())
                place(pad)
            }
            if (count == 6) {
                // Exercise Android's pointer splitting through the actual parent, including a chord.
                val points = listOf(stick, pad.tagged("arcade-action-1"), pad.tagged("arcade-action-2"))
                val props = Array(points.size) { i -> MotionEvent.PointerProperties().apply {
                    id = i
                    toolType = MotionEvent.TOOL_TYPE_FINGER
                } }
                val coords = Array(points.size) { i -> MotionEvent.PointerCoords().apply {
                    x = points[i].left + points[i].width * (if (i == 0) 0.8f else 0.5f)
                    y = points[i].top + points[i].height * (if (i == 0) 0.2f else 0.5f)
                } }
                val down = SystemClock.uptimeMillis()
                fun multi(type: Int, fingers: Int, index: Int) {
                    val event = MotionEvent.obtain(down, SystemClock.uptimeMillis(),
                        type or (index shl MotionEvent.ACTION_POINTER_INDEX_SHIFT), fingers, props, coords,
                        0, 0, 1f, 1f, 0, 0, android.view.InputDevice.SOURCE_TOUCHSCREEN, 0)
                    try { check(pad.dispatchTouchEvent(event)) } finally { event.recycle() }
                }
                multi(MotionEvent.ACTION_DOWN, 1, 0)
                multi(MotionEvent.ACTION_POINTER_DOWN, 2, 1)
                multi(MotionEvent.ACTION_POINTER_DOWN, 3, 2)
                check(input.player1 == diagonal or ArcadeInput.action(1) or ArcadeInput.action(2))
                multi(MotionEvent.ACTION_POINTER_UP, 3, 2)
                check(input.player1 == diagonal or ArcadeInput.action(1))
                multi(MotionEvent.ACTION_CANCEL, 2, 0)
                check(!input.touching)

                // A separate finger on A must outlive release of A+B.
                val a = ArcadeInput.action(1)
                val b = ArcadeInput.action(2)
                pad.applyChord(ActionChord(rolling = false, keys = setOf(a, b)))
                place(pad)
                val combo = pad.tagged("arcade-combo")
                coords[2].x = combo.left + combo.width / 2f
                coords[2].y = combo.top + combo.height / 2f
                multi(MotionEvent.ACTION_DOWN, 1, 0)
                multi(MotionEvent.ACTION_POINTER_DOWN, 2, 1)
                multi(MotionEvent.ACTION_POINTER_DOWN, 3, 2)
                check(input.player1 == diagonal or a or b && combo.isPressed && points[1].isPressed && points[2].isPressed)
                multi(MotionEvent.ACTION_POINTER_UP, 3, 2)
                check(input.player1 == diagonal or a && !combo.isPressed && points[1].isPressed && !points[2].isPressed)
                multi(MotionEvent.ACTION_CANCEL, 2, 0)
                check(!input.touching)
                pad.applyChord(ActionChord())
                place(pad)
            }
            send(pad.tagged("arcade-start"), MotionEvent.ACTION_DOWN)
            send(pad.tagged("arcade-coin"), MotionEvent.ACTION_DOWN)
            check(input.player1 == ArcadeInput.START or ArcadeInput.COIN)
            pad.releaseTouch()
            check(!input.touching && input.player2 == 0)
            var exits = 0
            val chrome = ArcadeChrome(activity, pad, ArcadeGame("one", "one.zip", "Homebrew", "Cabinet", count, 2),
                false, { pauses++ }, { exits++ })
            chrome.safeInsets(pad.paddingLeft - inset, 0, pad.paddingRight - inset, pad.paddingBottom - inset)
            place(chrome)
            check(chrome.toolbarVisible && targets.all { it.top >= chrome.toolbarBottom })
            val picture = chrome.tagged("arcade-picture")
            check((picture.visibility == View.VISIBLE) == pad.adjustable)
            if (picture.visibility == View.VISIBLE) {
                val left = pad.leftRail
                val right = pad.rightRail
                check(picture.performClick())
                place(pad)
                check(pad.leftRail == 0 && pad.rightRail == 0 && !input.touching)
                check(picture.performClick())
                place(pad)
                check(pad.leftRail == left && pad.rightRail == right)
            }
            val pause = chrome.tagged("arcade-pause")
            check(pause.width == activity.dp(48) && pause.height == activity.dp(48))
            check(pause.performClick() && pauses == 1)
            chrome.toggleToolbar()
            check(!chrome.toolbarVisible && pauses == 1 && exits == 0)
            pad.visibility = View.GONE
            chrome.toggleToolbar()
            place(chrome)
            check(chrome.toolbarVisible && picture.visibility == View.GONE) { "Hidden pad kept its picture control" }
            check(pause.performClick() && pauses == 2 && exits == 0)
            pad.visibility = View.VISIBLE
            check((picture.visibility == View.VISIBLE) == pad.adjustable)
            if (count >= 2) {
                pad.applyChord(ActionChord(false, pad.chordChoices.keys))
                place(pad)
                val combo = pad.tagged("arcade-combo")
                val hit = Rect().also(combo::getHitRect)
                check(hit.width() >= activity.dp(48) && hit.height() >= activity.dp(48))
                check(hit.top >= chrome.toolbarBottom && hit.right <= width - pad.paddingRight)
                for (i in 0 until pad.childCount) {
                    val other = pad.getChildAt(i)
                    if (other !== combo) check(!Rect.intersects(hit, Rect().also(other::getHitRect)))
                }
                send(combo, MotionEvent.ACTION_DOWN)
                check(input.player1 == pad.chordChoices.keys.reduce(Int::or))
                check((1..count).all { pad.tagged("arcade-action-$it").isPressed })
                pad.visibility = View.GONE
                check(!input.touching && !combo.isPressed)
            }
        }

        // Exercise the actual picker, including invalid drafts and independent gesture settings.
        var applied: ActionChord? = null
        fun picker(initial: ActionChord, inspect: (View) -> Unit) {
            val dialog = showActionChordSheet(activity, linkedMapOf(96 to "A", 97 to "B", 99 to "X"),
                initial) { applied = it }
            try { inspect(checkNotNull(dialog.window).decorView) } finally { dialog.dismiss() }
        }
        picker(ActionChord()) { root ->
            check(root.tagged("action-chord-key-96").performClick())
            check(!root.tagged("action-chord-save").isEnabled)
            check(root.tagged("action-chord-key-97").performClick())
            val rolling = root.tagged("action-chord-rolling") as android.widget.Switch
            check(rolling.isChecked)
            rolling.performClick()
            check(!rolling.isChecked)
            check(root.tagged("action-chord-save").performClick())
        }
        val custom = ActionChord(false, setOf(96, 97))
        check(applied == custom)
        picker(custom) { root ->
            check(root.tagged("action-chord-key-96").isSelected)
            check(root.tagged("action-chord-clear").performClick())
            check(root.tagged("action-chord-cancel").performClick())
        }
        check(applied == custom)
        picker(custom) { root ->
            check(root.tagged("action-chord-clear").performClick())
            check(root.tagged("action-chord-save").performClick())
        }
        check(applied == ActionChord(rolling = false))

        // The editor can be discarded without persisting a draft or sending input to the cabinet.
        val store = "instrumentation.arcade-chord." + java.util.UUID.randomUUID()
        val context = object : ContextWrapper(activity) {
            override fun getSharedPreferences(name: String, mode: Int) = super.getSharedPreferences(store, mode)
        }
        try {
            val changes = mutableListOf<Pair<Int, Boolean>>()
            fun cabinet(id: String) = ArcadePad(context, 4, { mask, down -> changes.add(mask to down) },
                ControllerConfiguration(haptics = false), chordScope = "arcade:$id")
            val live = cabinet("one")
            val saved = ActionChord(false, setOf(ArcadeInput.action(1), ArcadeInput.action(3)))
            fun edit(commit: Boolean, update: (ArcadePad) -> Unit) {
                val editor = showArcadePadLayout(activity, live)
                try {
                    val root = checkNotNull(editor.window).decorView
                    check(root.tagged("arcade-layout-chord").isEnabled)
                    update(root.tagged("arcade-layout-preview") as ArcadePad)
                    check(root.tagged(if (commit) "arcade-layout-apply" else "arcade-layout-cancel").performClick())
                } finally {
                    editor.dismiss()
                }
            }
            edit(false) { draft ->
                draft.applyChord(saved)
                place(draft)
                check(draft.tagged("arcade-combo").performClick())
            }
            check(changes.isEmpty() && live.chord == ActionChord() && cabinet("one").chord == ActionChord())
            edit(true) { it.applyChord(saved) }
            check(live.chord == saved && cabinet("one").chord == saved && cabinet("two").chord == ActionChord())
            place(live)
            check(live.tagged("arcade-combo").performClick())
            val expected = ArcadeInput.action(1) or ArcadeInput.action(3)
            check(changes == listOf(expected to true, expected to false))
            edit(true) {
                check(it.chord == saved)
                check(it.rootView.tagged("arcade-layout-reset").performClick())
            }
            check(live.findViewWithTag<View>("arcade-combo") == null && cabinet("one").chord == ActionChord())
        } finally {
            activity.deleteSharedPreferences(store)
        }
        val game = ArcadeGame("one", "one.zip", "Homebrew", "Cabinet", 4, 2)
        var launched: ArcadeGame? = null
        val tab = ArcadeTab(activity, HomeActions(activity) {},
            { HomeGrid(activity, width, LibraryLayout.Covers, height - activity.dp(78)) },
            { selected, lan -> check(lan == null); launched = selected }, {})
        fun renderLibrary(page: LinearLayout, rows: List<ArcadeGame>) = tab.renderLibrary(page, rows, page::addView)
        val solo = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
        renderLibrary(solo, listOf(game.copy(players = 1)))
        check(solo.findViewWithTag<View>("arcade-lan") == null)
        val single = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
        val start = renderLibrary(single, listOf(game))
        place(single)
        val lan = single.tagged("arcade-lan")
        checkHomeActions(listOf(single.tagged("arcade-import"), lan, single.tagged("arcade-help")))
        check(lan.isFocusable && lan.isEnabled && lan.height >= activity.dp(48) && lan.width > 0)
        check(start === single.tagged("arcade-game-one") && launched == null)
        check(start is HomeTile && start.width in 1 until width / 2 && start.height == start.width * 3 / 2)
        check(start.isFocusable && start.performClick() && launched == game)
        launched = null
        val page = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
        val second = game.copy(id = "two", path = "two.zip")
        val first = renderLibrary(page, listOf(game, second))
        place(page)
        val other = page.tagged("arcade-game-two")
        check(first === page.tagged("arcade-game-one") && launched == null)
        check(other is HomeTile && other.width == start.width && other.height == start.height)
        check(other.isFocusable && other.contentDescription.contains("two.zip") && other.height >= activity.dp(48))
        check(other.performClick() && launched == second)
        val next = renderLibrary(LinearLayout(activity), listOf(game, second))
        check(next?.tag == "arcade-game-two")
        tab.rememberSelection(game.id)
        check(renderLibrary(LinearLayout(activity), listOf(game, second))?.tag == "arcade-game-one")

        // The first measure pass must display every cabinet, before any swipe or discovery event.
        for (size in listOf(1, 2, 3, 5, 12)) {
            val library = (1..size).map { game.copy(id = "game$it") }
            val aisle = ArcadeAisle(library, library.first())
            var taken: ArcadeStation? = null
            val floor = ArcadeFloor(activity, aisle, {}, { taken = it })
            floor.refresh()
            place(floor)
            val front = floor.tagged("cabinet-game1")
            check(front.width > 0 && front.height > 0 && front.isSelected)
            val visible = (0 until floor.childCount).map { floor.getChildAt(it) }.filter { it.alpha > 0f }
            check(visible.size == minOf(size, 5) && visible.all { it.width > 0 && it.height > 0 })
            check(front.performClick() && taken == aisle.current && taken?.room == null)
            val room = ArcadeLanRoom("host", "game1", game.title, "192.168.1.12")
            aisle.discover(listOf(room))
            floor.refresh()
            place(floor)
            val open = floor.tagged("cabinet-room:host")
            check(open.performClick() && taken?.room == room)
            aisle.discover(emptyList())
            floor.refresh()
            taken = null
            open.performClick()
            check(taken == null && aisle.current.game == library.first())
        }
        // Only a prepared visitor can unlock the host's start action. No live network required.
        for (host in listOf(false, true)) {
            val screen = android.widget.FrameLayout(activity)
            val notice = ArcadeLanNotice(screen, host, game)
            val label = screen.tagged("arcade-lan-notice") as android.widget.TextView
            // The first observed gameplay state can already be a slow exchange.
            notice.show(waiting = true)
            place(screen)
            check(label.visibility == View.VISIBLE && label.text == activity.getString(R.string.arcade_lan_sync_wait))
            check(!label.isClickable && !label.isFocusable && label.bottom < height / 2)
            notice.show(waiting = false)
            place(screen)
            check(label.text == activity.getString(R.string.arcade_lan_play_hint, if (host) "1P" else "2P"))
            check(label.width > 0 && label.height > 0 && label.bottom < height / 2)
            notice.show(waiting = true)
            notice.hide()
            check(label.visibility == View.GONE)

            val sf2 = game.copy(board = "Capcom CPS-1", title = "Street Fighter II")
            val sfScreen = android.widget.FrameLayout(activity)
            val sfNotice = ArcadeLanNotice(sfScreen, host, sf2)
            sfNotice.show(waiting = false)
            place(sfScreen)
            val sfLabel = sfScreen.tagged("arcade-lan-notice") as android.widget.TextView
            check(sfLabel.text.startsWith(if (host) "你是 1P" else "你是 2P"))
            check("CREDIT 2" in sfLabel.text && "2P 按开始" in sfLabel.text)
            check(sfLabel.height > 0 && sfLabel.bottom < height / 2)
            sfNotice.hide()

            val sent = mutableListOf<Int>()
            val room = ArcadeRoom(activity, game, ArcadeLan(host, "192.168.1.12", "000012"), {}, { sent.add(it) })
            try {
                val action = room.view.tagged("room-action") as android.widget.Button
                fun expect(phase: Int, label: Int? = null) {
                    room.render(phase)
                    place(room.view)
                    if (label == null) check(action.visibility == View.GONE)
                    else {
                        check(action.visibility == View.VISIBLE && action.text == activity.getString(label))
                        check(action.height >= activity.dp(48) && action.isEnabled && action.isFocusable)
                        check(action.performClick())
                    }
                }
                expect(3, if (host) null else R.string.arcade_lan_prepare)
                expect(4, if (host) R.string.arcade_lan_start else R.string.arcade_lan_unready)
                check(sent == if (host) listOf(3) else listOf(1, 2))
                for (phase in 5..7) expect(phase)
                if (host) expect(3)
            } finally {
                room.close()
            }
        }
    }
    return "Arcade controls: all 0–6 button layouts, diagonals, chords, release, pause, library selection and LAN room actions passed (UI fixtures).\n"
}
