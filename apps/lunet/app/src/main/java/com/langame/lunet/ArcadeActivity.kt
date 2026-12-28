package com.langame.lunet

import android.app.Dialog
import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.hardware.input.InputManager
import android.os.Binder
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.util.Log
import android.view.Gravity
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.widget.FrameLayout
import android.widget.TextView
import android.widget.Toast
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import java.io.File
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit

/** The worker survives a Surface rebuild, never the owning activity. */
class ArcadeActivity : LunetActivity(), SurfaceHolder.Callback, InputManager.InputDeviceListener {
    // Both activities run in the same process. Keep the invitation out of persisted Intent
    // fields and prevent a recreated activity from silently hosting/joining a second session.
    private class Invitation(val game: ArcadeGame, var room: ArcadeLan?) : Binder()

    companion object {
        private const val GAME_ID = "arcade.gameId"
        private const val LAN = "arcade.lan"
        private const val PLAYING = 1
        private const val PEER_PAUSED = 2
        private const val WAITING_FOR_SYNC = 10

        internal fun intent(context: Context, game: ArcadeGame, lan: ArcadeLan? = null) =
            Intent(context, ArcadeActivity::class.java).putExtra(GAME_ID, game.id).apply {
                if (lan != null) putExtras(Bundle().apply { putBinder(LAN, Invitation(game, lan)) })
            }

        // Serialize expensive operations, including a second launch while the first one exits.
        private val commands = ThreadPoolExecutor(0, 1, 10, TimeUnit.SECONDS, LinkedBlockingQueue<Runnable>()) {
            task -> Thread(task, "lunet-arcade-session")
        }
    }

    private lateinit var root: FrameLayout
    private lateinit var message: TextView
    private lateinit var game: ArcadeGame
    private lateinit var pad: ArcadePad
    private lateinit var chrome: ArcadeChrome
    private var confirmingExit = false
    private lateinit var input: ArcadeInput
    private lateinit var stateFile: File
    private val audio by lazy { ArcadeAudio(this, ::pause) }
    private val devices by lazy { getSystemService(InputManager::class.java) }
    private val autoHide = PadAutoHide()
    private var back: OnBackInvokedCallback? = null
    private var menu: Dialog? = null
    private var surface: SurfaceHolder? = null
    private var handle = 0L
    private var lan: ArcadeLan? = null
    private var lobby: ArcadeRoom? = null
    private var playingRoom: AutoCloseable? = null
    private var lanNotice: ArcadeLanNotice? = null
    private var wifiRoute: ArcadeWifiRoute? = null
    private var nextLinkPoll = 0L
    private var wifi: PlaybackWifiRequest? = null
    private var lanState = -1
    private val inGame get() = lanState == PLAYING || lanState == WAITING_FOR_SYNC
    private val acceptingInput get() = running && (lan == null || inGame)
    private var foreground = false
    private var running = false
    private var recordedStart = false
    private var paused = false
    private var failed = false
    private var closed = false
    private var savedAt: Long? = null
    private var stateBusy = false

    // Accessed only on commands. Even a launch that finishes after onDestroy must be stopped.
    private var ownedHandle = 0L

    private val watch = object : Runnable {
        override fun run() {
            if (!running) return
            sessionCall {
                val problem = ArcadeNative.status(handle)
                if (problem.isNotEmpty()) return fail(problem)
                if (lan != null) {
                    updateLan(ArcadeNative.lanStatus(handle))
                    if (inGame || (lanState == 0 && lan?.hosting == true)) updateLinkStatus()
                }
                root.postDelayed(this, if (lan == null) 500L else 150L)
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val screen = SurfaceView(this).apply { holder.addCallback(this@ArcadeActivity) }
        root = object : FrameLayout(this) {
            override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
                // While paused the presenter cannot redraw a resized surface. Defer controller
                // auto-hide and editor margin changes until the session is rendering again.
                if (paused) {
                    super.onMeasure(widthMeasureSpec, heightMeasureSpec)
                    return
                }
                val params = screen.layoutParams as LayoutParams
                if (::pad.isInitialized && pad.visibility != GONE) {
                    pad.measure(widthMeasureSpec, heightMeasureSpec)
                    params.leftMargin = pad.leftRail
                    params.rightMargin = pad.rightRail
                } else {
                    params.leftMargin = 0
                    params.rightMargin = 0
                }
                super.onMeasure(widthMeasureSpec, heightMeasureSpec)
            }
        }.apply { setBackgroundColor(Color.BLACK) }
        root.addView(screen, FrameLayout.LayoutParams(-1, -1))
        message = LunetStyle.text(this, getString(R.string.arcade_player_loading), 14f).apply {
            setPadding(dp(12), dp(8), dp(14), dp(8))
            background = LunetStyle.shape(context, LunetStyle.glass, LunetStyle.PILL_RADIUS, LunetStyle.glassBorder)
            compoundDrawablePadding = dp(8)
            val glyph = context.getDrawable(R.drawable.ic_input_pad)!!.mutate().apply {
                setBounds(0, 0, dp(18), dp(18))
                setTint(LunetStyle.accent)
            }
            setCompoundDrawablesRelative(glyph, null, null, null)
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
        root.addView(message, FrameLayout.LayoutParams(-2, -2, Gravity.CENTER))
        setContentView(root)
        if (Build.VERSION.SDK_INT >= 33) {
            val callback = OnBackInvokedCallback { onSessionBack() }
            back = callback
            onBackInvokedDispatcher.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, callback)
        }
        devices?.registerInputDeviceListener(this, null)
        if (intent.hasExtra(LAN)) {
            val invitation = intent.extras?.getBinder(LAN) as? Invitation
            val room = invitation?.room ?: return fail(getString(R.string.arcade_lan_expired))
            invitation.room = null
            lan = room
            message.visibility = View.GONE
            lobby = ArcadeRoom(this, invitation.game, room, ::finish) { action ->
                if (running) sessionCall { ArcadeNative.lanRoomAction(handle, action) }
            }.also { root.addView(it.view, FrameLayout.LayoutParams(-1, -1)) }
        }
        open(intent.getStringExtra(GAME_ID).orEmpty())
    }

    private fun open(id: String) {
        commands.execute {
            val selected: ArcadeGame
            val file: File
            val saved: Long?
            val opened: Long
            val localPlayers: Int
            try {
                val record = ArcadeLibrary.find(filesDir, id) ?: error(getString(R.string.arcade_player_missing))
                selected = ArcadePosterCatalog.from(this).describe(record)
                file = File(filesDir, "arcade/saves/${selected.id}.state")
                val room = lan
                saved = if (room == null && file.isFile) file.lastModified() else null
                opened = if (room == null) ArcadeNative.start(selected.path) else {
                    check(selected.supportsLan) { getString(R.string.arcade_lan_players) }
                    check(LocalNetworkPermission.granted(this)) { getString(R.string.arcade_lan_permission) }
                    ArcadeNative.startLan(selected.path, room.hosting, room.address, room.code)
                }
                ownedHandle = opened
                // Older library entries may undercount seats. Each LAN peer still sends one pad.
                localPlayers = if (room == null) ArcadeNative.localPlayers(opened) else 1
                check(localPlayers in 1..MAX_ARCADE_PLAYERS) { getString(R.string.arcade_library_core_error) }
            } catch (error: Exception) {
                runOnUiThread { fail(error.message) }
                return@execute
            } catch (_: LinkageError) {
                runOnUiThread { fail(getString(R.string.arcade_library_core_error)) }
                return@execute
            }
            runOnUiThread {
                if (closed || isDestroyed || isFinishing) return@runOnUiThread
                handle = opened
                game = selected
                stateFile = file
                savedAt = saved
                input = ArcadeInput(localPlayers)
                pad = ArcadePad(this, game.buttons, ::touch, chordScope = "arcade:${game.id}").apply {
                    visibility = View.GONE
                    setOnApplyWindowInsetsListener { view, insets ->
                        val safe = insets.gamepadInsets()
                        val margin = dp(8)
                        view.setPadding(margin + safe.left, margin + safe.top, margin + safe.right, margin + safe.bottom)
                        insets
                    }
                }
                root.addView(pad, FrameLayout.LayoutParams(-1, -1))
                chrome = ArcadeChrome(this, pad, game, lan != null, ::pauseFromPlayer) {
                    confirmingExit = true
                    pauseFromPlayer()
                }.apply { visibility = View.GONE }
                root.addView(chrome, FrameLayout.LayoutParams(-1, -1))
                lan?.let {
                    val notice = ArcadeLanNotice(root, it.hosting, game)
                    lanNotice = notice
                    chrome.onToolbarLayout = { notice.belowHeader(chrome.toolbarBottom) }
                }
                pad.requestApplyInsets()
                message.bringToFront()
                message.visibility = View.GONE
                sessionCall { surface?.let { ArcadeNative.setSurface(handle, it.surface) } }
                reconcile()
            }
        }
    }

    private inline fun sessionCall(block: () -> Unit) {
        try {
            block()
        } catch (error: IllegalStateException) {
            fail(error.message)
        }
    }

    private fun fail(problem: String?) {
        if (isDestroyed || isFinishing || failed) return
        failed = true
        closeSession()
        menu?.dismiss()
        message.visibility = View.GONE
        val title = if (lan == null) R.string.arcade_player_failed else R.string.arcade_lan_ended
        val guidance = playerMessage(problem)
        val sheet = LunetSheet(this, getString(title), compact = true)
            .text(guidance ?: getString(if (lan == null) R.string.arcade_player_check_game else R.string.arcade_player_check_lan))
            .action(getString(if (lan == null) R.string.arcade_player_back else R.string.arcade_lan_back),
                icon = R.drawable.ic_back, dismissBeforeAction = false) { finish() }
        if (guidance == null && !problem.isNullOrBlank()) {
            sheet.errorDetails(problem.replace(filesDir.absolutePath, ""))
        }
        menu = sheet.onClosing { if (!isFinishing && !isDestroyed) finish() }
            .show()
    }

    override fun surfaceCreated(holder: SurfaceHolder) {
        surface = holder
        if (handle != 0L) sessionCall { ArcadeNative.setSurface(handle, holder.surface) }
        reconcile()
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) = Unit

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        surface = null
        reconcile()
        // The presenter must be done writing before this callback returns.
        if (handle != 0L) sessionCall { ArcadeNative.setSurface(handle, null) }
    }

    override fun onResume() {
        super.onResume()
        foreground = true
        window.hideLunetSystemBars(layoutBehindBarsOnAndroid10 = false)
        reconcile()
    }

    override fun onPause() {
        foreground = false
        when {
            isFinishing -> closeSession()
            lobby != null -> reconcile()
            else -> pause()
        }
        super.onPause()
    }

    private fun pause() {
        paused = true
        reconcile()
    }

    private fun pauseFromPlayer() {
        val preview = if (acceptingInput && foreground) surface else null
        pause()
        if (!failed && preview != null) ArcadePreviews.capture(this, game, preview)
    }

    private fun reconcile() {
        if (handle == 0L || failed) return
        val play = foreground && !isFinishing && surface != null && !paused && !stateBusy
        if (running != play) {
            running = play
            if (play) {
                sessionCall { ArcadeNative.setPaused(handle, false) }
                if (failed) return
                root.keepScreenOn = true
                if (lan == null) startPlayback()
                watch.run()
            } else {
                stopPlayback()
                input.release()
                sessionCall {
                    ArcadeNative.setPaused(handle, true)
                    sendPads()
                }
            }
        }
        if (foreground && paused && !failed && !stateBusy && menu == null && !isFinishing) showMenu()
    }

    private fun startPlayback() {
        if (!recordedStart) {
            TitleRecentStore(this).record(game)
            recordedStart = true
        }
        pad.visibility = if (autoHide.hidden) View.GONE else View.VISIBLE
        chrome.visibility = View.VISIBLE
        root.requestLayout()
        audio.start(handle)
    }

    private fun updateLan(state: Int) {
        if (state == lanState) return
        val wasInGame = inGame
        lanState = state
        // The countdown is already interactive. Request low latency as soon
        // as both seats are occupied, and release it when a guest leaves.
        if ((state in 3..7 || inGame) && wifi == null) {
            wifi = PlaybackWifiRequest(this).also { it.acquire() }
        }
        if (!inGame && state != PEER_PAUSED) {
            if (state == 0) stopLanPlayback()
            lobby?.render(state)
            return
        }
        lobby?.let { playingRoom = it.beginPlay() }
        lobby = null
        if (inGame) {
            message.visibility = View.GONE
            // A slow exchange is still the same game. Keep the pad, audio and Wi-Fi
            // request alive even when the very first poll reports a network wait.
            if (!wasInGame) {
                startPlayback()
                wifiRoute = ArcadeWifiRoute.observe(this, checkNotNull(lan)) { lanNotice?.wifiChanged() }
            }
            nextLinkPoll = 0L
            return
        }
        stopLanPlayback()
        audio.stop()
        pad.releaseTouch()
        input.release()
        sendPads()
        if (pad.visibility == View.VISIBLE) pad.visibility = View.INVISIBLE
        hideChrome()
        message.setText(R.string.arcade_lan_paused)
        message.isFocusable = true
        message.setOnClickListener { onSessionBack() }
        message.visibility = View.VISIBLE
    }

    private fun updateLinkStatus() {
        val now = SystemClock.elapsedRealtime()
        if (now < nextLinkPoll) return
        nextLinkPoll = now + 500L
        val snapshot = ArcadeNative.lanMetrics(handle)
        if (lanState == 0) {
            lobby?.showOpenSeatHint(arcadeOpenSeatHint(snapshot))
            return
        }
        val waiting = lanState == WAITING_FOR_SYNC
        val metrics = ArcadeLinkMetrics(snapshot)
        chrome.setWaiting(waiting, metrics.subtitle(this, checkNotNull(lan).hosting, waiting))
        lanNotice?.show(waiting, metrics.recoveries)
    }

    private fun stopLanPlayback() {
        wifiRoute?.close()
        wifiRoute = null
        lanNotice?.hide()
        val request = wifi ?: return
        wifi = null
        try {
            request.close()
        } catch (error: RuntimeException) {
            Log.w("Arcade", "Could not release Wi-Fi latency request", error)
        }
    }

    private fun hideChrome() {
        if (!::chrome.isInitialized) return
        chrome.dismissMenu()
        chrome.visibility = View.GONE
    }

    private fun stopPlayback() {
        hideChrome()
        root.keepScreenOn = false
        root.removeCallbacks(watch)
        if (lan != null) {
            stopLanPlayback()
            lobby?.stopAdvertising()
            lanState = -1
            message.visibility = View.GONE
        }
        audio.stop()
        if (::pad.isInitialized) {
            pad.releaseTouch()
            // Keep the last frame at its playing size while the pause sheet is open.
            if (pad.visibility == View.VISIBLE) pad.visibility = View.INVISIBLE
        }
    }

    private fun closeSession() {
        if (closed) return
        closed = true
        running = false
        stopPlayback()
        lobby?.close()
        lobby = null
        playingRoom?.close()
        playingRoom = null
        // Do not outlive the Surface, even if stop is queued behind a save in progress.
        if (handle != 0L && surface != null) {
            try {
                ArcadeNative.setSurface(handle, null)
            } catch (error: IllegalStateException) {
                Log.w("Arcade", "Cannot detach closing session", error)
            }
        }
        handle = 0L
        commands.execute {
            if (ownedHandle != 0L) {
                try {
                    ArcadeNative.stop(ownedHandle)
                } catch (error: IllegalStateException) {
                    Log.e("Arcade", "Session did not shut down cleanly", error)
                }
            }
        }
    }

    override fun onDestroy() {
        foreground = false
        menu?.dismiss()
        devices?.unregisterInputDeviceListener(this)
        if (Build.VERSION.SDK_INT >= 33) back?.let { onBackInvokedDispatcher.unregisterOnBackInvokedCallback(it) }
        closeSession()
        super.onDestroy()
    }

    private fun showMenu() {
        val sheet = if (confirmingExit) {
            confirmingExit = false
            LunetSheet(this, getString(R.string.arcade_player_exit), compact = true)
                .text(getString(if (lan == null) R.string.arcade_player_exit_note else R.string.arcade_lan_exit_note))
                .action(HomeUiText.resumeSession, icon = R.drawable.ic_play) {}
                .action(getString(R.string.arcade_player_exit), destructive = true, dismissBeforeAction = false) { finish() }
        } else {
            arcadePauseSheet(this, game.displayTitle, savedAt, if (lan == null) ::stateJob else null, ::finish, pad, autoHide)
        }
        menu = sheet.onClosing {
            menu = null
            if (foreground && !stateBusy && !failed && !isFinishing) {
                paused = false
                reconcile()
            }
        }.show()
    }

    private fun stateJob(save: Boolean) {
        if (lan != null || stateBusy || !paused) return
        stateBusy = true
        menu?.dismiss()
        message.setText(if (save) R.string.arcade_player_saving else R.string.arcade_player_loading_state)
        message.visibility = View.VISIBLE
        val h = handle
        commands.execute {
            var timestamp: Long? = null
            val result = try {
                if (save) {
                    val directory = requireNotNull(stateFile.parentFile)
                    check(directory.mkdirs() || directory.isDirectory) { getString(R.string.arcade_player_storage) }
                    ArcadeNative.saveState(h, stateFile.absolutePath)
                    timestamp = stateFile.lastModified()
                } else {
                    ArcadeNative.loadState(h, stateFile.absolutePath)
                }
                null
            } catch (error: Exception) {
                playerMessage(error.message)
                    ?: getString(if (save) R.string.arcade_player_save_error else R.string.arcade_player_load_error)
            }
            runOnUiThread {
                if (isFinishing || isDestroyed || failed) return@runOnUiThread
                stateBusy = false
                message.visibility = View.GONE
                if (result == null) {
                    if (save) savedAt = timestamp
                    if (!save && foreground) paused = false
                    Toast.makeText(this, if (save) R.string.arcade_player_saved else R.string.arcade_player_loaded,
                        Toast.LENGTH_SHORT).show()
                } else {
                    Toast.makeText(this, result, Toast.LENGTH_LONG).show()
                }
                reconcile()
            }
        }
    }

    @Deprecated("Android 10–12")
    override fun onBackPressed() = onSessionBack()

    private fun onSessionBack() {
        when {
            handle == 0L || failed || lobby != null -> finish()
            stateBusy -> return
            acceptingInput -> chrome.toggleToolbar()
            else -> pauseFromPlayer()
        }
    }

    private fun touch(bit: Int, pressed: Boolean) {
        if (!acceptingInput) return
        input.touch(bit, pressed)
        push()
    }

    private fun push() = sessionCall { sendPads() }

    private fun sendPads() {
        if (lan == null) {
            ArcadeNative.setPads(handle, input.player1, input.player2, input.player3, input.player4)
        } else {
            // The native session assigns the guest to 2P.
            ArcadeNative.setPad(handle, input.player1, 0)
        }
    }

    private fun controllerActive() {
        if (!input.touching && autoHide.onGamepadInput(SystemClock.uptimeMillis())) pad.visibility = View.GONE
    }

    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        // Touching a tool must not restore the pad and move that same button under the finger.
        if (acceptingInput && event.actionMasked == MotionEvent.ACTION_DOWN &&
            !chrome.hitsToolbar(event.rawX, event.rawY) && autoHide.onTouch(SystemClock.uptimeMillis())) {
            pad.visibility = View.VISIBLE
        }
        return super.dispatchTouchEvent(event)
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (lobby != null && GamepadUi.isBack(event)) {
            finish()
            return true
        }
        if (event.keyCode == KeyEvent.KEYCODE_BUTTON_MODE || event.keyCode == KeyEvent.KEYCODE_BUTTON_THUMBR ||
            event.keyCode == KeyEvent.KEYCODE_ESCAPE || event.keyCode == KeyEvent.KEYCODE_MENU) {
            if (event.action == KeyEvent.ACTION_UP) {
                if (acceptingInput && event.isFromSource(InputDevice.SOURCE_GAMEPAD)) controllerActive()
                if (acceptingInput) pauseFromPlayer() else onSessionBack()
            }
            return true
        }
        if (acceptingInput && (event.action == KeyEvent.ACTION_DOWN || event.action == KeyEvent.ACTION_UP) &&
            input.key(event.deviceId, event.keyCode, event.action == KeyEvent.ACTION_DOWN)) {
            if (event.repeatCount == 0) {
                if (event.action == KeyEvent.ACTION_DOWN) controllerActive()
                push()
            }
            return true
        }
        return super.dispatchKeyEvent(event)
    }

    override fun dispatchGenericMotionEvent(event: MotionEvent): Boolean {
        if (acceptingInput && event.isFromSource(InputDevice.SOURCE_JOYSTICK) && event.actionMasked == MotionEvent.ACTION_MOVE) {
            if (input.motion(event.deviceId, event.getAxisValue(MotionEvent.AXIS_X), event.getAxisValue(MotionEvent.AXIS_Y),
                    event.getAxisValue(MotionEvent.AXIS_HAT_X), event.getAxisValue(MotionEvent.AXIS_HAT_Y))) {
                controllerActive()
                push()
            }
            return true
        }
        return super.dispatchGenericMotionEvent(event)
    }

    override fun onInputDeviceAdded(deviceId: Int) = Unit
    override fun onInputDeviceChanged(deviceId: Int) = Unit
    override fun onInputDeviceRemoved(deviceId: Int) {
        if (handle != 0L) {
            input.disconnect(deviceId)
            if (acceptingInput) push()
        }
    }
}

/** Keep the middle clear and never take a touch or gamepad focus away from the cabinet. */
internal class ArcadeLanNotice(parent: FrameLayout, hosting: Boolean, game: ArcadeGame) {
    private val context = parent.context
    private val hints = ArcadeLinkNotices(if (game.sf2StartHint) 19_000L else 5_000L)
    private val seat = context.getString(
        if (game.sf2StartHint) R.string.arcade_lan_sf2_hint else R.string.arcade_lan_play_hint,
        if (hosting) "1P" else "2P",
    )
    private val label = LunetStyle.text(context, "", 14f).apply {
        tag = "arcade-lan-notice"
        gravity = Gravity.CENTER
        setPadding(dp(14), dp(7), dp(14), dp(7))
        background = LunetStyle.shape(context, LunetStyle.glass, 14)
        accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        visibility = View.GONE
    }
    private var lastHint = ArcadeLinkNotices.Hint.NONE

    init {
        parent.addView(label, FrameLayout.LayoutParams(-2, -2, Gravity.TOP or Gravity.CENTER_HORIZONTAL).apply {
            val inset = context.dp(68)
            setMargins(inset, context.dp(10), inset, 0)
        })
    }

    fun belowHeader(bottom: Int) {
        label.translationY = bottom.toFloat()
    }

    fun wifiChanged() = hints.wifiChanged(SystemClock.elapsedRealtime())

    fun show(waiting: Boolean, recoveries: Long? = null) {
        val hint = hints.update(SystemClock.elapsedRealtime(), waiting, recoveries)
        val text = when (hint) {
            ArcadeLinkNotices.Hint.NONE -> {
                lastHint = hint
                label.visibility = View.GONE
                return
            }
            ArcadeLinkNotices.Hint.SEAT -> seat
            ArcadeLinkNotices.Hint.WAITING -> when {
                hints.wifiWhileWaiting -> context.getString(R.string.arcade_link_wifi_wait, hints.waitSeconds)
                hints.waitSeconds > 0 -> context.getString(R.string.arcade_link_wait_seconds, hints.waitSeconds)
                else -> context.getString(R.string.arcade_lan_sync_wait)
            }
            ArcadeLinkNotices.Hint.RECOVERED -> context.getString(R.string.arcade_link_recovered)
            ArcadeLinkNotices.Hint.WIFI -> context.getString(R.string.arcade_link_wifi)
        }
        if (label.visibility == View.VISIBLE && label.text == text) return
        // Do not interrupt a screen reader with each second of the same wait.
        label.accessibilityLiveRegion = if (hint == lastHint) View.ACCESSIBILITY_LIVE_REGION_NONE
            else View.ACCESSIBILITY_LIVE_REGION_POLITE
        lastHint = hint
        label.setTextColor(if (waiting || hint == ArcadeLinkNotices.Hint.WIFI) LunetStyle.warning else LunetStyle.accent)
        label.text = text
        label.visibility = View.VISIBLE
    }

    fun hide() {
        hints.hide(SystemClock.elapsedRealtime())
        lastHint = ArcadeLinkNotices.Hint.NONE
        label.visibility = View.GONE
    }
}
