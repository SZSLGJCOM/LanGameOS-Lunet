package com.langame.lunet

import android.app.Activity
import android.app.Instrumentation
import android.content.pm.ActivityInfo
import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Rect
import android.os.SystemClock
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.ScrollView
import android.widget.TextView

/** Production native views with explicit fixture data; this is UI evidence, not a host acknowledgement. */
internal fun verifyLunetDesign(instrumentation: Instrumentation) {
    val activity = launchProbeActivity(instrumentation)
    val displayPreferences = activity.getSharedPreferences("display", 0)
    val hadFillPicture = displayPreferences.contains("fillPicture")
    val savedFillPicture = displayPreferences.getBoolean("fillPicture", false)
    fun views() = lunetViews(activity)
    fun fullyVisible(view: View): Boolean {
        val bounds = Rect()
        return view.width > 0 && view.height > 0 && view.getGlobalVisibleRect(bounds) &&
            bounds.width() == view.width && bounds.height() == view.height
    }
    fun awaitActions(state: String, vararg tags: String) = instrumentation.awaitUi("Visible home actions: $state") {
        tags.all { tag -> views().singleOrNull { it.tag == tag }?.let(::fullyVisible) == true }
    }
    fun click(label: String) = clickLunetView(instrumentation, activity, label)
    fun dialogAction(label: String) = clickLunetDialog(instrumentation, label)
    fun checkSettingsRows(vararg names: String) {
        val window = checkNotNull(instrumentation.uiAutomation.rootInActiveWindow)
        names.forEach { name ->
            check(window.findAccessibilityNodeInfosByText(name).any { it.isVisibleToUser && it.isClickable }) {
                "Settings action is missing or off-screen: $name"
            }
        }
    }
    fun capture(name: String, prepare: () -> Unit = {}) {
        instrumentation.waitForIdleSync()
        Thread.sleep(350) // Capture after Android's configuration animation, never as a playback assertion.
        instrumentation.onMainChecked("Prepare visible fixture") { prepare() }
        instrumentation.waitForIdleSync()
        Thread.sleep(100) // Let the rendered frame include the prepared fixture text and images.
        val file = requireNotNull(instrumentation.targetContext.getExternalFilesDir(null)).resolve(name)
        instrumentation.saveUiScreenshot(file, retryAfterFrame = true)
    }
    fun rotate(orientation: Int, expected: Int) {
        instrumentation.onMainChecked("Rotate UI") { activity.requestedOrientation = orientation }
        instrumentation.awaitUi("Rotated UI") {
            activity.resources.configuration.orientation == expected &&
                (activity.window.decorView.width > activity.window.decorView.height) == (expected == Configuration.ORIENTATION_LANDSCAPE)
        }
    }
    instrumentation.awaitUi("Read saved host") { !(activity as MainActivity).playbackStatus().contains("正在读取") }
    instrumentation.uiAutomation.rootInActiveWindow?.findAccessibilityNodeInfosByText("Got it")?.firstOrNull()
        ?.performAction(android.view.accessibility.AccessibilityNodeInfo.ACTION_CLICK)
    val fixture = NearbyGrant.parse(org.json.JSONObject().apply {
        put("serverEndpoint", "Lunet-PC:4443"); put("hostCertificateFingerprint", "fixture")
        put("subscriberId", "fixture"); put("clientCertificateDer", "AA=="); put("clientPrivateKeyPkcs8Der", "AA==")
        put("videoSessionId", "1"); put("width", 1920); put("height", 1080)
        put("fpsNumerator", 60); put("fpsDenominator", 1); put("mime", "video/avc"); put("downloadLimitBps", 0)
    }.toString().toByteArray())
    try {
        val home = views().filterIsInstance<LunetHomeView>().single()
        fun startGamepadNavigation() = instrumentation.onMainChecked("Dispatch first gamepad navigation key") {
            val now = SystemClock.uptimeMillis()
            home.onGamepadKey(KeyEvent(now, now, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_DOWN, 0))
        }
        instrumentation.onMainChecked("Empty product home") {
            home.renderSavedHosts(emptyList(), null, busy = false)
            home.render(null, false, "", false)
        }
        // API 37 ignores app orientation requests at sw >= 600dp. The device
        // fixture supplies landscape there; phones still use our manifest policy.
        if (android.os.Build.VERSION.SDK_INT < 37 || activity.resources.configuration.smallestScreenWidthDp < 600) {
            check(activity.requestedOrientation == ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE)
        }
        check(activity.resources.configuration.orientation == Configuration.ORIENTATION_LANDSCAPE)
        instrumentation.onMainChecked("Home title before and after returning from a game") {
            val actions = View(activity)
            val hero = HomeShowcase(activity, actions)
            val game = HomeWall.steamCard(SteamGame("1", "示例游戏"))
            fun exact(dp: Int) = View.MeasureSpec.makeMeasureSpec(activity.dp(dp), View.MeasureSpec.EXACTLY)
            fun show(card: WallCard = game, returning: Boolean = false): Float {
                hero.hasReturnBand = returning
                hero.bind(card, null, changed = false)
                // The scroll page measures the minimum height before distributing its remaining space.
                hero.measure(exact(800), exact(HomeWall.HERO_MIN_DP))
                hero.measure(exact(800), exact(208 - if (returning) LunetStyle.TOOL_DP else 0))
                hero.layout(0, 0, hero.measuredWidth, hero.measuredHeight)
                check(hero.title.bottom <= actions.top && actions.bottom <= hero.height)
                return hero.title.textSize
            }
            val before = show()
            val resumed = show(game.copy(lastPlayedMs = System.currentTimeMillis()), returning = true)
            check(resumed == before) { "The resume action resized the title from $before to $resumed px" }
            check(show() == before)
            check(show(game.copy(title = game.title.repeat(12))) < before)
            check(show() == before)
        }
        instrumentation.onMainChecked("Settings shows and clears an available update without moving the controls") {
            val header = views().filterIsInstance<HomeHeader>().single()
            val button = views().single { it.tag == "open-settings" }
            val previous = header.updateNotice
            val notice = uiText(R.string.update_version_available, "2.0")
            val pixels = Bitmap.createBitmap(button.width, button.height, Bitmap.Config.ARGB_8888)
            try {
                header.showUpdateNotice(notice)
                button.draw(Canvas(pixels))
                check(pixels.getPixel(button.width - button.dp(11), button.dp(11)) == LunetStyle.success)
                check(button.tooltipText.toString().contains(notice))
                if (android.os.Build.VERSION.SDK_INT >= 30) check(button.stateDescription == notice)
                else check(button.contentDescription.toString().contains(notice))
                header.showUpdateNotice(null)
                check(button.foreground == null && button.contentDescription == HomeUiText.settings)
                check(button.tooltipText == HomeUiText.settings && button.isClickable && button.isFocusable)
            } finally {
                header.showUpdateNotice(previous)
                pixels.recycle()
            }
        }
        instrumentation.onMainChecked("OS brand remains visible") {
            val brand = views().filterIsInstance<LanGameBrand>().single()
            check(brand.contentDescription == "LanGameOS Lunet")
            val logo = descendants(brand).filterIsInstance<ImageView>().single()
            val bounds = Rect()
            check(logo.drawable != null && logo.getGlobalVisibleRect(bounds) &&
                bounds.width() == logo.width && bounds.height() == logo.height)
        }
        instrumentation.onMainChecked("Desktop actions without a guest installation") {
            val states = listOf(
                DesktopInstallState.NotInstalled() to EntryAction.InstallDesktop,
                DesktopInstallState.Installing(DesktopInstallStep.Download, 42) to EntryAction.CancelInstall,
                DesktopInstallState.Failed(DesktopInstallFailure.Network, true) to EntryAction.RetryInstall,
                DesktopInstallState.Ready() to EntryAction.EnterDesktop,
            )
            val desktopArt = activity.getDrawable(R.drawable.lunet_desktop)
            for ((state, expected) in states) {
                var dispatched: EntryAction? = null
                val panel = entryPanel(activity, SystemTabEntries.linux(state), HomeActions(activity) {}, desktopArt) {
                    dispatched = it
                }
                panel.view.measure(View.MeasureSpec.makeMeasureSpec(home.width, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(home.height, View.MeasureSpec.AT_MOST))
                panel.view.layout(0, 0, panel.view.measuredWidth, panel.view.measuredHeight)
                checkHomeActions(listOf(panel.button), allowLabel = expected != EntryAction.CancelInstall)
                val progress = panel.view.findViewWithTag<android.widget.ProgressBar>("entry-progress")
                if (state is DesktopInstallState.Installing) {
                    check(progress?.progress == 42 && progress.width > 0 && !progress.isIndeterminate)
                } else check(progress == null)
                check(panel.button.performClick() && dispatched == expected)
            }
        }
        capture("home-empty-landscape.png") {
            home.render(null, false, "", false)
        }
        startGamepadNavigation()
        instrumentation.onMainChecked("Empty steam state") {
            home.showSteamGames(emptyList())
            home.selectTab(SystemTab.Steam)
        }
        awaitActions("steam empty action", "steam-entry", "steam-rescan", "tab-steam")
        instrumentation.awaitUi("Empty Steam library offers a usable action for this device") {
            val all = views()
            val entry = all.singleOrNull { it.tag == "steam-entry" } as? Button ?: return@awaitUi false
            val blocked = all.filterIsInstance<TextView>().any {
                it.text.toString() in listOf(HomeUiText.unsupportedBodyNone, HomeUiText.unsupportedBodyPaired, HomeUiText.unsupportedBodyCheckFailed)
            }
            val rescan = all.singleOrNull { it.tag == "steam-rescan" } ?: return@awaitUi false
            val guide = all.singleOrNull { it.tag == "steam-help" }
            entry.text.toString() == (if (blocked) HomeUiText.streamTitle else HomeUiText.openSteamInstall) &&
                entry.isEnabled && entry.isFocused && fullyVisible(entry) && fullyVisible(rescan) &&
                if (blocked) guide == null else rescan.isEnabled && guide != null && guide.isEnabled && fullyVisible(guide)
        }
        instrumentation.onMainChecked("Empty Steam content is centered in the library viewport") {
            checkStoreIntroAlignment(views().single { it.tag == "steam-entry" })
        }
        fun captureUiPage(name: String, prepare: () -> Unit = {}) {
            instrumentation.waitForIdleSync()
            Thread.sleep(200)
            instrumentation.onMainChecked("Prepare $name page") { prepare() }
            instrumentation.waitForIdleSync()
            Thread.sleep(100)
            val dir = java.io.File(requireNotNull(instrumentation.targetContext.getExternalFilesDir(null)), "lunetui_screens")
            check(dir.exists() || dir.mkdirs()) { "Could not create $dir" }
            val file = java.io.File(dir, "$name.png")
            instrumentation.saveUiScreenshot(file, retryAfterFrame = true)
            android.util.Log.i("LunetDesign", "lunetui_screens ${file.absolutePath}")
        }
        captureUiPage("steam") {
            home.selectTab(SystemTab.Steam)
        }
        instrumentation.onMainChecked("Switch from gamepad to touch with one tap") {
            val tab = views().single { it.tag == "tab-epic" }
            val bounds = Rect()
            tab.getDrawingRect(bounds)
            home.offsetDescendantRectToMyCoords(tab, bounds)
            val now = SystemClock.uptimeMillis()
            for (action in listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP)) {
                val event = MotionEvent.obtain(now, now, action, bounds.exactCenterX(), bounds.exactCenterY(), 0)
                try { check(home.dispatchTouchEvent(event)) } finally { event.recycle() }
            }
        }
        instrumentation.awaitUi("First tap opens Epic and hides gamepad hints") {
            views().single { it.tag == "tab-epic" }.isSelected && !views().single { it.tag == "gamepad-hint" }.isShown
        }
        instrumentation.sendKeyDownUpSync(KeyEvent.KEYCODE_BUTTON_L1)
        instrumentation.awaitUi("Shoulder button returns to Steam with gamepad hints") {
            views().single { it.tag == "tab-steam" }.isSelected && views().single { it.tag == "gamepad-hint" }.isShown
        }
        instrumentation.onMainChecked("Focus Home while Steam remains selected") {
            check(views().single { it.tag == "tab-home" }.requestFocus())
        }
        for (name in listOf("steam", "epic", "arcade", "linux", "stream")) {
            instrumentation.sendKeyDownUpSync(KeyEvent.KEYCODE_DPAD_RIGHT)
            instrumentation.waitForIdleSync()
            instrumentation.awaitUi("Right keeps focus on the visible $name tab") {
                val tab = views().single { it.tag == "tab-$name" }
                val rect = Rect()
                tab.isSelected && tab.isFocused && tab.getGlobalVisibleRect(rect) && rect.width() == tab.width
            }
        }
        instrumentation.sendKeyDownUpSync(KeyEvent.KEYCODE_DPAD_DOWN)
        instrumentation.awaitUi("Down enters the selected page") {
            home.defaultFocusView()?.isFocused == true && !views().single { it.tag == "tab-stream" }.isFocused
        }
        captureUiPage("epic") {
            home.selectSource(HomeSource.Epic)
        }
        awaitActions("epic library", "epic-import", "epic-rescan", "epic-import-help", "tab-epic")
        captureUiPage("local") {
            home.selectSource(HomeSource.Local)
        }
        awaitActions("local library", "local-import", "local-rescan", "local-import-help", "page-back")
        captureUiPage("stream") {
            home.selectSource(HomeSource.Stream)
        }
        awaitActions("stream without a computer", "stream-add-host", "stream-guide", "tab-stream")
        instrumentation.onMainChecked("No connect action until a computer is selected") {
            check(views().none { it.tag == "stream-connect" && it.isShown })
        }
        val cancel = instrumentation.onMainChecked("Publish local import progress on another tab") {
            val token = checkNotNull(HomeImportJobs.start(TitleSource.Local, "12%"))
            HomeImportJobs.progress(TitleSource.Local, "48%")
            token
        }
        try {
            awaitActions("import visible on Stream", "import-notice-open")
            instrumentation.onMainChecked("Open the active import from Stream") {
                val open = views().single { it.tag == "import-notice-open" }
                check("48%" in open.contentDescription.toString())
                check(open.performClick())
            }
            awaitActions("current import", "import-progress", "import-cancel")
            instrumentation.onMainChecked("Cancel from the library and ignore late progress") {
                check((views().single { it.tag == "import-progress" } as TextView).text.toString() == "48%")
                val button = views().single { it.tag == "import-cancel" }
                check(button.isEnabled && button.performClick() && cancel.requested)
                HomeImportJobs.progress(TitleSource.Local, "76%")
                home.selectSource(HomeSource.Stream)
                val open = views().single { it.tag == "import-notice-open" }
                check(HomeUiText.importCancelling in open.contentDescription.toString())
            }
        } finally {
            instrumentation.onMainChecked("Complete the cancelled import") {
                HomeImportJobs.finish(ImportReport(TitleSource.Local, emptyList(), cancelled = true))
            }
        }
        dialogAction(HomeUiText.close)
        instrumentation.awaitUi("Finished import releases its notice") {
            activity.hasWindowFocus() && views().none { it.tag == "import-notice" && it.isShown }
        }
        click(HomeUiText.settings)
        captureUiPage("settings")
        checkSettingsRows(HomeUiText.pictureSettings, HomeUiText.virtualController,
            HomeUiText.localGameControls, HomeUiText.settingsStorage, "更新中心", HomeUiText.developerOptions)
        dialogAction(HomeUiText.developerOptions)
        captureUiPage("developer")
        checkSettingsRows(HomeUiText.components, HomeUiText.linuxSessionDebug)
        dialogAction(HomeUiText.close)
        instrumentation.awaitUi("Home regained focus after six-page capture") { activity.hasWindowFocus() }
        // Do not click start-steam or steam-entry; do not start a session.
        val fixtureGames = listOf(SteamGame("1", "示例游戏一"), SteamGame("2", "示例游戏二"))
        instrumentation.onMainChecked("Fixture steam carousel") {
            home.showSteamGames(fixtureGames)
        }
        awaitActions("home navigation", "tab-home", "tab-steam", "tab-epic", "tab-arcade", "tab-linux", "tab-stream",
            "open-library", "open-settings", "start-steam", "carousel-item-0")
        instrumentation.onMainChecked("Product home uses player-facing titles") {
            val labels = views().filterIsInstance<TextView>().map { it.text.toString() }
            check(SystemTab.entries.all { it.label in labels })
            val hints = descendants(views().single { it.tag == "gamepad-hint" })
                .filterIsInstance<TextView>().map { it.text.toString() }
            val launch = views().filterIsInstance<Button>().single { it.tag == "start-steam" }
            check(hints == listOf("A", launch.text.toString(), "X", "详情", "Y", "游戏库", "L1/R1", "切换"))
            check("示例游戏一" in labels)
            check(views().none { it.tag == "start-linux" })
            check(labels.none { text ->
                listOf("SOFA", "LINK", "Orbit", "模拟器", "账号", "微信").any { banned -> text.contains(banned) }
            })
        }
        startGamepadNavigation()
        instrumentation.awaitUi("Default gamepad focus is first carousel item or Steam start") {
            val first = views().singleOrNull { it.tag == "carousel-item-0" }
            val start = views().singleOrNull { it.tag == "start-steam" }
            (first != null && first.isFocused) || (start != null && start.isEnabled && start.isFocused)
        }
        click(HomeUiText.tabStream)
        awaitActions("stream help", "stream-add-host", "stream-guide", "tab-stream", "open-settings")
        // Closing a dialog refreshes the activity's real host list. Capture the selected
        // computer first so that focus restoration cannot replace the fixture mid-check.
        instrumentation.onMainChecked("Select the paired computer") {
            home.renderSavedHosts(listOf(SavedHost(fixture.hostId, "书房电脑", fixture.endpoint)), fixture.hostId, busy = false)
        }
        // The activity can refresh the host list between frames. Check one rendered state.
        instrumentation.awaitUi("Paired computer is visible and can connect") {
            val actions = views()
            listOf("stream-add-host", "stream-connect", "stream-host-details").all { tag ->
                val action = actions.singleOrNull { it.tag == tag } ?: return@all false
                fullyVisible(action) && (tag != "stream-connect" || action.isEnabled)
            }
        }
        capture("stream-paired-landscape.png")
        instrumentation.onMainChecked("Return to the empty computer list") {
            home.renderSavedHosts(emptyList(), null, busy = false)
        }
        awaitActions("pairing guide after clearing hosts", "stream-guide", "stream-add-host")
        click(HomeUiText.learnPairing)
        capture("stream-pairing-guide-landscape.png")
        val guide = checkNotNull(instrumentation.uiAutomation.rootInActiveWindow)
        for (step in listOf(HomeUiText.streamGuideBody1, HomeUiText.streamGuideBody2, HomeUiText.streamGuideBody3)) {
            check(guide.findAccessibilityNodeInfosByText(step).any { it.isVisibleToUser }) { "Hidden pairing step: $step" }
        }
        dialogAction(HomeUiText.close)
        instrumentation.awaitUi("Home regained focus after stream guide") { activity.hasWindowFocus() }
        capture("home-landscape.png") {
            home.render(fixture, false, "", false)
            home.showSteamGames(fixtureGames)
        }
        awaitActions("product home after guide", "start-steam", "carousel-item-0", "open-settings")
        capture("home-busy-landscape.png") {
            home.render(fixture, true, "正在检查组件…", false)
            home.showSteamGames(fixtureGames)
            check(home.status.isShown)
        }
        awaitActions("home during setup", "wall-title", "start-steam", "hero-more", "carousel-item-0")
        capture("home-error-landscape.png") {
            home.render(fixture, false, "连接超时，请稍后重试。", false, HomeNotice.Failure)
            home.showSteamGames(fixtureGames)
            check(home.status.isShown && home.status.text.toString().contains("连接超时"))
        }
        awaitActions("home with error", "wall-title", "start-steam", "hero-more", "carousel-item-0")
        instrumentation.onMainChecked("Restore idle product home") {
            home.render(fixture, false, "", false)
            home.showSteamGames(fixtureGames)
        }
        click(HomeUiText.settings)
        capture("settings-landscape.png")
        dialogAction(HomeUiText.developerOptions)
        capture("developer-options-landscape.png")
        checkSettingsRows(HomeUiText.components, HomeUiText.linuxSessionDebug)
        dialogAction(HomeUiText.close)
        instrumentation.awaitUi("Home regained focus after developer options") { activity.hasWindowFocus() }
        click(HomeUiText.settings)
        dialogAction(HomeUiText.pictureSettings)
        capture("picture-settings-landscape.png")
        checkSettingsRows(HomeUiText.pictureFit, HomeUiText.pictureFill)
        dialogAction(HomeUiText.pictureFill)
        check(activity.getSharedPreferences("display", 0).getBoolean("fillPicture", false))
        click(HomeUiText.settings)
        checkSettingsRows("${HomeUiText.pictureSettings}，串流 · ${HomeUiText.pictureFill}")
        dialogAction(HomeUiText.pictureSettings)
        dialogAction(HomeUiText.pictureFit)
        check(!activity.getSharedPreferences("display", 0).getBoolean("fillPicture", true))

        instrumentation.onMainChecked("Open controller settings preview") { showControllerSettings(activity) {} }
        capture("controller-settings-landscape.png")
        dialogAction("全屏试用")
        capture("controller-trial-landscape.png")
        dialogAction("返回手柄设置")
        dialogAction("关闭手柄设置")

        val preferenceStore = "instrumentation.playback." + java.util.UUID.randomUUID()
        val preferenceContext = object : android.content.ContextWrapper(activity) {
            override fun getSharedPreferences(name: String, mode: Int): android.content.SharedPreferences =
                super.getSharedPreferences(if (name == "playback") preferenceStore else name, mode)
        }
        try {
            val playback = PlaybackPreferences(preferenceContext)
            val request = playback.request()
            check(request.getBoolean("preferQuality"))
            check(request.getInt("maxWidth") == 2560 && request.getInt("maxHeight") == 1440 &&
                request.getInt("maxFps") == 60 && request.getLong("maxBitrateBps") == 40_000_000L)
            instrumentation.onMainChecked("Open production playback preferences") { playback.show(activity) {} }
            capture("playback-preferences-landscape.png")
            dialogAction("编码格式")
            capture("playback-codecs-landscape.png")
            dialogAction("自动编码")
            instrumentation.onMainChecked("Open color preferences") { playback.show(activity) {} }
            dialogAction("色彩格式")
            capture("playback-colors-landscape.png")
            dialogAction("SDR")
            val sdr = playback.request().getJSONObject("videoCapabilities").getJSONArray("modes")
            check((0 until sdr.length()).all { sdr.getJSONObject(it).getJSONObject("mediaProfile").getString("kind") == SDR_PROFILE })
            var presetChanges = 0
            for ((index, preset) in listOf(Triple("流畅", 1280 to 720, 12),
                Triple("均衡", 1920 to 1080, 24), Triple("清晰", 2560 to 1440, 40),
                Triple("高刷", 1920 to 1080, 40), Triple("超清", 3840 to 2160, 80)).withIndex()) {
                instrumentation.onMainChecked("Open playback preset ${preset.first}") { playback.show(activity) { presetChanges++ } }
                dialogAction("快捷方案")
                if (index == 0) capture("playback-presets-landscape.png")
                dialogAction(preset.first)
                val saved = preferenceContext.getSharedPreferences("playback", 0)
                check(presetChanges == index + 1) { "A preset must notify its owner exactly once" }
                val rate = if (preset.first == "高刷") 120 else 60
                check(playback.quality.size == preset.second && playback.quality.fps == rate &&
                    playback.quality.mbps == preset.third)
                check(saved.getInt("fps", 0) == rate && saved.getInt("bitrate", 0) == preset.third)
                check(saved.getString("codec", null) == "auto" && saved.getString("color", null) == "auto")
                val reconnect = PlaybackPreferences(preferenceContext).request()
                check(reconnect.getBoolean("preferQuality") == (preset.first in listOf("清晰", "超清")))
                check(reconnect.getLong("maxBitrateBps") == preset.third * 1_000_000L)
            }
        } finally {
            check(activity.deleteSharedPreferences(preferenceStore)) { "Playback UI fixture storage was not removed" }
        }

        val events = mutableListOf<String>()
        lateinit var gamepad: GamepadControls
        lateinit var chrome: StreamChrome
        instrumentation.onMainChecked("Streaming control fixture") {
            val stage = FrameLayout(activity).apply { setBackgroundColor(0xff25292c.toInt()) }
            gamepad = GamepadControls(activity, object : GamepadActions {
                override fun button(index: Int, pressed: Boolean) { events.add("button:$index:$pressed") }
                override fun axis(index: Int, value: Int) { events.add("axis:$index:$value") }
                override fun releaseAll() { events.add("release") }
            }).apply { setPadding(dp(36), dp(16), dp(36), dp(28)) }
            chrome = StreamChrome(activity, {}, {}, {}, {}, {}, {}, {}, {}).apply {
                setPadding(dp(28), dp(16), dp(28), 0)
                render("客厅电脑", fixture.target, true, "已连接", true, StreamInputMode.GAMEPAD)
            }
            stage.addView(gamepad, FrameLayout.LayoutParams(-1, -1))
            stage.addView(chrome, FrameLayout.LayoutParams(-1, -1))
            // Replace only this instrumentation Activity's view tree; no fixture code is in the application APK.
            activity.setContentView(stage)
        }
        instrumentation.awaitUi("Gamepad measured") { gamepad.width > 0 && gamepad.height > 0 }
        instrumentation.onMainChecked("Touch control cancellation") {
            val button = views().filterIsInstance<Button>().single { it.text == "A" }
            val now = SystemClock.uptimeMillis()
            for (action in listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_CANCEL)) {
                val event = MotionEvent.obtain(now, now, action, 12f, 12f, 0)
                try { check(button.dispatchTouchEvent(event)) } finally { event.recycle() }
            }
            check(events == listOf("button:0:true", "button:0:false"))
            val stick = views().single { it.contentDescription == "手柄 L 摇杆" }
            for ((action, x) in listOf(MotionEvent.ACTION_DOWN to stick.width / 2f,
                MotionEvent.ACTION_MOVE to stick.width.toFloat(), MotionEvent.ACTION_CANCEL to stick.width.toFloat())) {
                val event = MotionEvent.obtain(now, now, action, x, stick.height / 2f, 0)
                try { check(stick.dispatchTouchEvent(event)) } finally { event.recycle() }
            }
            check(events.contains("axis:0:32767") && events.last() == "axis:0:0")
            gamepad.cancel(); check(events.last() == "release")
        }
        instrumentation.onMainChecked("Render saved host name in stream toolbar") {
            chrome.render("客厅电脑", fixture.target, true, "画面已连接", true, StreamInputMode.GAMEPAD)
            check(descendants(chrome).filterIsInstance<android.widget.TextView>().any { it.text == "客厅电脑" })
        }
        capture("stream-controls-landscape.png")
        click("串流菜单"); capture("stream-menu-landscape.png")
        dialogAction("隐藏工具栏")
        check(!chrome.toolbarVisible)
        instrumentation.onMainChecked("Restore stream toolbar with the in-game Back action") {
            chrome.toggleToolbar()
            check(chrome.toolbarVisible)
        }
        instrumentation.onMainChecked("Bright stream contrast fixture") {
            (gamepad.parent as FrameLayout).setBackgroundColor(0xffeeeeee.toInt())
        }
        capture("stream-bright-landscape.png")
        instrumentation.onMainChecked("Restore stream fixture background") {
            (gamepad.parent as FrameLayout).setBackgroundColor(0xff25292c.toInt())
        }
        rotate(ActivityInfo.SCREEN_ORIENTATION_REVERSE_LANDSCAPE, Configuration.ORIENTATION_LANDSCAPE)
        capture("stream-controls-reverse-landscape.png")
        instrumentation.onMainChecked("Gamepad landscape reachability") {
            for (button in views().filterIsInstance<Button>()) {
                val bounds = Rect()
                check(button.getGlobalVisibleRect(bounds) && bounds.height() == button.height && bounds.width() == button.width) {
                    "Gamepad button is clipped: ${button.text}"
                }
            }
            val controls = views().filter { it is Button || it.contentDescription?.endsWith("摇杆") == true }
            for ((index, first) in controls.withIndex()) for (second in controls.drop(index + 1)) {
                val firstBounds = Rect(); val secondBounds = Rect()
                first.getGlobalVisibleRect(firstBounds); second.getGlobalVisibleRect(secondBounds)
                check(!Rect.intersects(firstBounds, secondBounds)) {
                    "Gamepad controls overlap: ${first.contentDescription}, ${second.contentDescription}"
                }
            }
        }
    } finally {
        try {
            check(displayPreferences.edit().apply {
                if (hadFillPicture) putBoolean("fillPicture", savedFillPicture) else remove("fillPicture")
            }.commit()) { "Could not restore picture preferences after UI validation" }
        } finally {
            fixture.close()
            instrumentation.onMainChecked("Finish UI fixture") { activity.finish() }
        }
    }
}

internal fun checkStoreIntroAlignment(action: View) {
    val scroll = generateSequence(action.parent) { it.parent }.filterIsInstance<ScrollView>().first()
    val page = scroll.getChildAt(0) as ViewGroup
    val intro = page.getChildAt(0)
    val above = intro.top - page.paddingTop
    val below = page.height - page.paddingBottom - intro.bottom
    check(page.height >= scroll.height && kotlin.math.abs(above - below) <= 1) {
        "Uneven space around the store introduction: $above above, $below below"
    }
}
