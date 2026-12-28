package com.langame.lunet

import android.app.Activity
import android.app.Instrumentation
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.os.SystemClock
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.ImageView
import android.widget.TextView
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/** Compare the actual touch targets and readable labels, including any text action at the start. */
internal fun checkHomeActions(tools: List<View>, allowLabel: Boolean = false): List<android.graphics.Rect> {
    val bounds = tools.mapIndexed { index, tool ->
        check(tool.isFocusable && tool.isClickable && tool.height == tool.dp(48)) { "Invalid target ${tool.tag}" }
        if (index == 0 && allowLabel && tool is android.widget.Button) {
            val text = checkNotNull(tool.layout)
            check(text.lineCount == 1 && text.getEllipsisCount(0) == 0)
            val contentWidth = text.getLineWidth(0) + tool.compoundPaddingLeft + tool.compoundPaddingRight
            check(tool.width <= contentWidth + tool.dp(2)) { "Stretched action ${tool.tag}" }
        } else {
            check(tool is android.widget.ImageButton && tool.drawable != null && tool.width == tool.height) {
                "Expected square icon for ${tool.tag}, got ${tool.width} x ${tool.height}"
            }
            check(!tool.contentDescription.isNullOrBlank() && tool.tooltipText == tool.contentDescription)
        }
        val rect = android.graphics.Rect()
        check(tool.getGlobalVisibleRect(rect) && rect.width() == tool.width && rect.height() == tool.height) {
            "Clipped action ${tool.tag} at $rect"
        }
        rect
    }
    check(bounds.zipWithNext().all { (a, b) -> a.top == b.top && a.right <= b.left }) { "Misaligned: $bounds" }
    return bounds
}

/** A successful screen capture can still be all black. Ignore the system bars when checking it. */
internal fun Instrumentation.saveUiScreenshot(file: File, retryAfterFrame: Boolean = false) {
    val capture = uiAutomation.takeScreenshot() ?: run {
        // A system capture can time out under GPU load. Only settled pages can use a later frame.
        check(retryAfterFrame) { "No screenshot for ${file.name}" }
        val committed = CountDownLatch(1)
        onMainChecked("Request a new frame for ${file.name}") {
            val root = checkNotNull(focusedWindowViews().firstOrNull()) { "No focused window for ${file.name}" }
            root.viewTreeObserver.registerFrameCommitCallback { committed.countDown() }
            root.invalidate()
        }
        check(committed.await(8, TimeUnit.SECONDS)) { "No frame submitted for ${file.name}" }
        checkNotNull(uiAutomation.takeScreenshot()) { "No screenshot after frame submission for ${file.name}" }
    }
    val image = if (capture.config == Bitmap.Config.HARDWARE) {
        try { checkNotNull(capture.copy(Bitmap.Config.ARGB_8888, false)) } finally { capture.recycle() }
    } else capture
    try {
        val visible = (1..7).any { y ->
            (1..7).any { x -> image.getPixel(image.width * x / 8, image.height * y / 8) and 0xFFFFFF != 0 }
        }
        check(visible) { "Black screenshot for ${file.name}" }
        file.outputStream().use { check(image.compress(Bitmap.CompressFormat.PNG, 100, it)) }
    } finally {
        image.recycle()
    }
}

/**
 * Screenshots of the home motion and layout with fixture Steam rows (no session is started, nothing
 * is clicked that launches): wall by touch, then by gamepad (hint bar, gliding focus ring mid-way and
 * settled, focused primary button), a tab change mid-slide and settled, the stream tab and the
 * settings side sheet mid-entry and settled. Run with `-e uiReview true`; files land in the app's
 * external files dir under `lunet_ui_review`. Also checks selection, returns, and visible controls.
 * This does not start a game, pair a host, or import any files.
 */
internal fun captureUiReview(instrumentation: Instrumentation): String {
    val activity: Activity = launchProbeActivity(instrumentation)
    fun views() = lunetViews(activity)
    val dir = File(requireNotNull(instrumentation.targetContext.getExternalFilesDir(null)), "lunet_ui_review")
    check(dir.exists() || dir.mkdirs()) { "Could not create $dir" }
    val shots = mutableListOf<String>()
    fun shot(name: String) {
        instrumentation.saveUiScreenshot(File(dir, "$name.png"))
        shots += name
    }
    fun settle(ms: Long) { instrumentation.waitForIdleSync(); Thread.sleep(ms) }
    fun key(code: Int) = instrumentation.sendKeyDownUpSync(code)

    var home: LunetHomeView? = null
    val deadline = SystemClock.elapsedRealtime() + 10_000
    while (home == null && SystemClock.elapsedRealtime() < deadline) {
        instrumentation.runOnMainSync { home = views().filterIsInstance<LunetHomeView>().singleOrNull() }
        if (home == null) Thread.sleep(100)
    }
    val view = requireNotNull(home) { "Home did not appear" }
    fun checkBrand(root: View) = instrumentation.onMainChecked("LanGameOS wordmark and Lunet suffix") {
        val brand = descendants(root).filterIsInstance<LanGameBrand>().single()
        val symbol = descendants(brand).filterIsInstance<ImageView>().single()
        val words = descendants(brand).filterIsInstance<TextView>()
        val name = words.single { it.text == "LanGameOS" }
        val branch = words.single { it.text == "Lunet" }
        check(brand.contentDescription == "LanGameOS Lunet" && symbol.drawable != null && symbol.isShown)
        if (branch.isShown) {
            check(name.isShown && name.right < branch.left && name.textSize > branch.textSize)
            check(name.top + name.baseline == branch.top + branch.baseline)
        }
        if (root is SessionTakeoverView || (root.width >= activity.dp(760) &&
                activity.resources.configuration.fontScale <= 1.2f)) check(branch.isShown)
    }
    fun visible(vararg tags: String) {
        var issue: String? = null
        instrumentation.runOnMainSync {
            for (tag in tags) {
                val item = views().singleOrNull { it.tag == tag }
                val area = android.graphics.Rect()
                if (item == null || !item.isShown || !item.getGlobalVisibleRect(area) ||
                    area.width() + 1 < item.width || area.height() + 1 < item.height) {
                    issue = "$tag is clipped or missing ($area, ${item?.width} x ${item?.height})"
                    break
                }
            }
        }
        check(issue == null) { issue.orEmpty() }
    }
    fun focused(tag: String) {
        var current: Any? = null
        instrumentation.runOnMainSync { current = view.findFocus()?.tag }
        check(current == tag) { "Expected focus on $tag, got $current" }
    }
    fun tagged(id: String) = views().single { it.tag == id }
    fun checkSteamDetails() {
        visible("detail-title", "detail-play", "detail-stream")
        val blocked = instrumentation.onMainChecked("Check Steam detail actions") {
            checkHomeActions(listOf(tagged("page-back")))
            val labels = views().filterIsInstance<TextView>().filter { it.isShown }
            check(labels.count { it.text.startsWith(HomeUiText.lastLaunchPrefix) } == 1)
            val status = (tagged("detail-status") as TextView).text
            check("上次游玩" !in status && HomeUiText.lastLaunchPrefix !in status)
            val blocked = (tagged("detail-play") as TextView).text == HomeUiText.whyUnavailable
            if (blocked) check(views().none { it.tag == "detail-client" || it.tag == "detail-steam-input" })
            checkHomeActions(listOf(tagged("detail-play"), tagged("detail-favorite")), allowLabel = true)
            val tools = if (blocked) listOf("stream") else listOf("stream", "client", "steam-input")
            checkHomeActions((tools + listOf("lan", "saves", "settings")).map { tagged("detail-$it") })
            blocked
        }
        if (!blocked) visible("detail-client", "detail-steam-input")
    }
    fun click(id: String) {
        instrumentation.runOnMainSync { check(tagged(id).performClick()) }
        settle(500)
    }
    fun closeSheet() {
        key(KeyEvent.KEYCODE_BUTTON_B)
        instrumentation.awaitUi("Home window regained focus") { activity.hasWindowFocus() }
    }
    fun awaitSheetText(text: String) {
        instrumentation.awaitUi("Focused sheet with $text") {
            !activity.hasWindowFocus() && focusedWindowViews().any {
                it is TextView && it.isShown && it.text.toString() == text
            }
        }
    }
    fun checkImportGuide() {
        awaitSheetText("选择文件夹")
        val guide = checkNotNull(instrumentation.uiAutomation.rootInActiveWindow)
        check(guide.findAccessibilityNodeInfosByText("选择文件夹").any { it.isClickable && it.isEnabled })
        check(guide.findAccessibilityNodeInfosByText("手动复制").any { it.isClickable })
        check(guide.findAccessibilityNodeInfosByText(activity.packageName).isEmpty())
    }
    fun sheetAction(text: String) {
        val root = requireNotNull(instrumentation.uiAutomation.rootInActiveWindow)
        val action = root.findAccessibilityNodeInfosByText(text).firstOrNull {
            it.isClickable && it.contentDescription?.toString() == text
        }
        check(action?.performAction(android.view.accessibility.AccessibilityNodeInfo.ACTION_CLICK) == true) {
            "Missing action in sheet: $text"
        }
        settle(600)
    }
    val day = 86_400_000L
    val now = System.currentTimeMillis()
    val games = listOf(
        SteamGame("413150", "Stardew Valley", lastLaunchedMillis = now - day, installed = true),
        SteamGame("1145360", "Hades", lastLaunchedMillis = now - 3 * day, installed = true),
        SteamGame("367520", "Hollow Knight", installed = true),
        SteamGame("504230", "Celeste", installed = true),
        SteamGame("646570", "Slay the Spire", installed = true),
        SteamGame("1794680", "Vampire Survivors", installed = true),
    )
    // Let the attach-time status refresh and library scan finish first, so they do not replace the fixture.
    settle(4_000)
    checkBrand(view)
    visible(*SystemTab.entries.map { "tab-${it.name.lowercase()}" }.toTypedArray(), "open-library", "open-settings")
    shot("00-first-run")
    instrumentation.runOnMainSync { view.showSteamGames(games) }
    settle(3_000) // covers come from the cache or the public CDN
    shot("01-wall-touch")

    instrumentation.runOnMainSync {
        val t = SystemClock.uptimeMillis()
        view.onGamepadKey(KeyEvent(t, t, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_DOWN, 0))
    }
    settle(800)
    shot("02-wall-gamepad")
    key(KeyEvent.KEYCODE_DPAD_RIGHT)
    Thread.sleep(90)
    shot("03-ring-mid-glide")
    settle(700)
    shot("04-ring-settled")
    focused("carousel-item-1")
    visible("start-steam", "hero-more")
    key(KeyEvent.KEYCODE_DPAD_UP)
    settle(500)
    shot("05-hero-primary-focus")
    focused("start-steam")
    instrumentation.onMainChecked("Compact home actions") {
        check(!tagged("wall-add-game").isShown)
        val row = listOf("start-steam", "hero-stream", "hero-more").map(::tagged).filter { it.isShown }
        checkHomeActions(row, allowLabel = true)
    }
    key(KeyEvent.KEYCODE_DPAD_RIGHT)
    settle(250)
    instrumentation.onMainChecked("Focused home action is named in the footer") {
        val action = if (tagged("hero-stream").isShown) tagged("hero-stream") else tagged("hero-more")
        check(action.isFocused && (tagged("gamepad-hint") as HintBar).hint.startsWith("A ${action.contentDescription} ·"))
    }
    key(KeyEvent.KEYCODE_DPAD_DOWN)
    settle(300)
    focused("carousel-item-1")

    // Rapid focus movement updates the logical selection immediately, then reveals only the last card.
    instrumentation.runOnMainSync {
        for (i in 2..4) check(tagged("carousel-item-$i").requestFocus())
        check(views().filterIsInstance<WallRail>().single().browsing)
        check(tagged("carousel-item-4").isSelected)
    }
    settle(650)
    focused("carousel-item-4")
    instrumentation.runOnMainSync {
        check(!views().filterIsInstance<WallRail>().single().browsing)
        check((tagged("wall-title") as android.widget.TextView).text == "Slay the Spire")
        check(tagged("carousel-item-1").requestFocus())
    }
    settle(600)
    key(KeyEvent.KEYCODE_BUTTON_X)
    settle(650)
    shot("05b-wall-details")
    checkSteamDetails()
    visible("detail-favorite", "detail-saves", "detail-settings")
    focused("detail-play")
    key(KeyEvent.KEYCODE_DPAD_UP)
    settle(250)
    focused("page-back")
    instrumentation.onMainChecked("Back button names its destination") {
        val back = tagged("page-back")
        check(back.contentDescription == "返回首页")
        check((tagged("gamepad-hint") as HintBar).hint.startsWith("A ${back.contentDescription} · X "))
    }
    key(KeyEvent.KEYCODE_DPAD_DOWN)
    settle(250)
    focused("detail-play")
    key(KeyEvent.KEYCODE_DPAD_RIGHT)
    settle(250)
    focused("detail-favorite")
    instrumentation.onMainChecked("Favorite hint follows focus and avoids duplicate shortcuts") {
        val action = tagged("detail-favorite").contentDescription
        check((tagged("gamepad-hint") as HintBar).hint == "A $action · B 返回")
    }
    key(KeyEvent.KEYCODE_BUTTON_B)
    settle(550)
    focused("carousel-item-1")
    instrumentation.onMainChecked("End of home rail") {
        check(tagged("wall-all-games").requestFocus())
        check((tagged("gamepad-hint") as HintBar).hint.startsWith("A ${HomeUiText.wallAllGames} ·"))
    }
    key(KeyEvent.KEYCODE_BUTTON_X)
    settle(250)
    focused("wall-all-games")
    instrumentation.onMainChecked("Return to the selected game") { check(tagged("carousel-item-1").requestFocus()) }
    key(KeyEvent.KEYCODE_BUTTON_R1)
    Thread.sleep(70)
    shot("06-tab-mid-slide")
    settle(700)
    shot("07-steam-entry")
    visible("tab-steam", "steam-entry", "steam-rescan", "library-search", "library-favorites", "library-options", "library-item-0")
    focused("library-item-1")
    val blocked = instrumentation.onMainChecked("Steam library toolbar") {
        val left = listOfNotNull(tagged("steam-entry"), views().singleOrNull { it.tag == "steam-downloads" }, tagged("steam-rescan"))
        val right = listOf(tagged("library-search"), tagged("library-favorites"), tagged("library-options"))
        val bounds = checkHomeActions(left + right)
        check(bounds[left.lastIndex].right < bounds[left.size].left)
        check(left.last().contentDescription == HomeUiText.titleRescan)
        check(left.first().contentDescription in listOf(HomeUiText.streamTitle, HomeUiText.steamEntryEnter))
        check(left.last().requestFocus())
        left.first().contentDescription == HomeUiText.streamTitle
    }
    key(KeyEvent.KEYCODE_DPAD_RIGHT)
    settle(200)
    focused("library-search")
    key(KeyEvent.KEYCODE_DPAD_LEFT)
    settle(200)
    focused("steam-rescan")
    instrumentation.onMainChecked("Steam toolbar gamepad hint") {
        val hint = tagged("gamepad-hint") as HintBar
        check(hint.hint.startsWith("A ${HomeUiText.titleRescan} ·"))
        check(tagged("steam-entry").requestFocus())
        check(hint.hint.startsWith("A ${tagged("steam-entry").contentDescription} ·"))
    }
    settle(250)
    shot("07c-steam-tools")
    instrumentation.runOnMainSync { check(tagged("library-item-1").requestFocus()) }
    key(KeyEvent.KEYCODE_BUTTON_A)
    settle(500)
    checkSteamDetails()
    instrumentation.runOnMainSync { check((tagged("detail-title") as TextView).text == "Hades") }
    key(KeyEvent.KEYCODE_BUTTON_B)
    settle(550)
    visible("tab-steam", "steam-entry")
    focused("library-item-1")
    val transfers = SteamDownloads(activity, { _, _ -> error("Review must not start Steam") }, {})
    if (blocked) {
        // Exercise the normal form separately on devices that can only stream.
        instrumentation.onMainChecked("Streaming-only Steam tab") {
            check(views().none { it.tag == "steam-downloads" && it.contentDescription.contains("安装") })
            check(requireNotNull(transfers.button(readOnly = false)).performClick())
        }
        settle(500)
    } else {
        visible("steam-downloads")
        click("steam-downloads")
    }
    val tools = requireNotNull(instrumentation.uiAutomation.rootInActiveWindow)
    check(tools.findAccessibilityNodeInfosByText("安装 Steam 游戏").isNotEmpty())
    check(tools.findAccessibilityNodeInfosByText("下载与更新").isNotEmpty())
    check(tools.findAccessibilityNodeInfosByText("登录").none { it.isClickable })
    if (!blocked) shot("07a-steam-downloads")
    sheetAction("安装 Steam 游戏，输入游戏编号或粘贴商店链接")
    instrumentation.awaitUi("Steam install starts in the game ID or link field") {
        focusedWindowViews().any { it.tag == "steam-install-id" && it.isFocused }
    }
    check(instrumentation.uiAutomation.rootInActiveWindow.findAccessibilityNodeInfosByText("前往 Steam 确认").isNotEmpty())
    shot("07b-steam-install")
    closeSheet()
    val steamDir = java.nio.file.Files.createTempDirectory(activity.cacheDir.toPath(), "steam-review").toFile()
    try {
        val manifest = File(steamDir, "steamapps/appmanifest_1145360.acf")
        check(requireNotNull(manifest.parentFile).mkdir())
        manifest.writeText("""AppState { appid 1145360 name Hades StateFlags 1026 BytesDownloaded 200 BytesToDownload 400 }""")
        val snapshot = ComponentManager.steamLibrary(activity, steamDir)
        instrumentation.onMainChecked("Read-only Steam progress") {
            check(transfers.button(readOnly = true) == null)
            transfers.clients = mapOf(steamDir to snapshot)
            val button = requireNotNull(transfers.button(readOnly = true))
            check(button is android.widget.ImageButton && button.isSelected && button.contentDescription.contains("1"))
            check(button.performClick())
        }
        settle(500)
        val progress = requireNotNull(instrumentation.uiAutomation.rootInActiveWindow)
        check(progress.findAccessibilityNodeInfosByText("下载 50%").isNotEmpty())
        check(progress.findAccessibilityNodeInfosByText("安装 Steam 游戏").isEmpty())
        check(progress.findAccessibilityNodeInfosByText("打开 Steam 下载").isEmpty())
        if (blocked) shot("07a-steam-downloads")
        manifest.writeText("""AppState { appid 1145360 name Hades StateFlags 1030 BytesStaged 240 BytesToStage 800 }""")
        instrumentation.awaitUi("Steam progress changes from download to staging") {
            val labels = focusedWindowViews().filterIsInstance<TextView>().filter { it.isShown }
            labels.any { it.text.startsWith("写入磁盘 30%") } && labels.none { it.text.startsWith("下载 50%") }
        }
        closeSheet()
    } finally {
        steamDir.deleteRecursively()
    }
    visible("steam-entry", "library-item-0")
    key(KeyEvent.KEYCODE_BUTTON_R1)
    settle(650)
    visible("tab-epic", "epic-store", "epic-import", "epic-rescan", "epic-import-help")
    click("epic-import-help")
    checkImportGuide()
    check(instrumentation.uiAutomation.rootInActiveWindow.findAccessibilityNodeInfosByText("Manifests").isNotEmpty())
    shot("07d-epic-import")
    sheetAction("手动复制")
    awaitSheetText("游戏目录")
    val destination = checkNotNull(instrumentation.uiAutomation.rootInActiveWindow)
    check(destination.findAccessibilityNodeInfosByText("重新扫描").isNotEmpty())
    check(destination.findAccessibilityNodeInfosByText("/epic").isNotEmpty())
    key(KeyEvent.KEYCODE_BUTTON_B)
    checkImportGuide()
    closeSheet()
    visible("tab-epic", "epic-import")
    key(KeyEvent.KEYCODE_BUTTON_L1)
    settle(500)
    visible("tab-steam", "library-item-0")
    instrumentation.runOnMainSync { view.selectSource(HomeSource.Stream) }
    settle(700)
    instrumentation.onMainChecked("Stream pairing actions") {
        checkHomeActions(listOf(tagged("stream-add-host"), tagged("stream-guide")), allowLabel = true)
    }
    shot("08-stream")
    instrumentation.runOnMainSync {
        view.renderSavedHosts(listOf(SavedHost("pc-1", "书房电脑", "192.168.1.20:47990"),
            SavedHost("pc-2", "客厅主机", "192.168.1.31:47990")), "pc-1", busy = false)
    }
    settle(500)
    shot("08b-stream-paired")
    visible("stream-connect", "stream-host-details", "stream-add-host")
    instrumentation.onMainChecked("Paired computer actions") {
        checkHomeActions(listOf(tagged("stream-connect"), tagged("stream-host-details")), allowLabel = true)
        val add = tagged("stream-add-host")
        checkHomeActions(listOf(add))
        check(add.requestFocus())
        check((tagged("gamepad-hint") as HintBar).hint.startsWith("A ${HomeUiText.addDevice} ·"))
        check(views().filterIsInstance<TextView>().count { it.text == "192.168.1.20:47990" } == 1)
    }
    instrumentation.runOnMainSync {
        view.renderSavedHosts(emptyList(), null, busy = false)
        view.showSteamGames(emptyList())
        view.selectSource(HomeSource.Steam)
    }
    settle(700)
    shot("08c-wall-empty")
    visible("view-store", "wall-add-game", "carousel-item-0")
    instrumentation.onMainChecked("Discovery separates the selected store link from adding your own games") {
        val store = tagged("view-store") as Button
        val add = tagged("wall-add-game") as Button
        check(store.text.toString() == HomeUiText.viewStore && add.text.toString() == HomeUiText.addGame)
        check(add.compoundDrawablesRelative[0] != null && "导入" in add.contentDescription.toString())
        val (left, right) = listOf(store, add).map { checkHomeActions(listOf(it), allowLabel = true).single() }
        check(left.top == right.top && left.right + activity.dp(8) <= right.left)
        val card = tagged("carousel-item-0")
        val bounds = android.graphics.Rect()
        check(card.getGlobalVisibleRect(bounds) && bounds.height() == card.height && left.bottom <= bounds.top) {
            "Discovery actions must leave the selected cover fully visible"
        }
    }
    focused("carousel-item-0")
    key(KeyEvent.KEYCODE_DPAD_UP)
    instrumentation.awaitUi("Up reaches the selected game's store") { tagged("view-store").isFocused }
    key(KeyEvent.KEYCODE_DPAD_RIGHT)
    instrumentation.awaitUi("The add button has its own gamepad action") {
        tagged("wall-add-game").isFocused &&
            (tagged("gamepad-hint") as HintBar).hint.startsWith("A ${HomeUiText.addGame} ·")
    }
    key(KeyEvent.KEYCODE_DPAD_DOWN)
    instrumentation.awaitUi("Down returns to the selected game") { tagged("carousel-item-0").isFocused }
    key(KeyEvent.KEYCODE_DPAD_RIGHT)
    settle(650)
    focused("carousel-item-1")
    // Intercept external navigation. The selected item's URL must be used, with no browser launched.
    var target: String? = null
    val monitor = object : Instrumentation.ActivityMonitor() {
        override fun onStartActivity(intent: Intent): Instrumentation.ActivityResult {
            if (intent.action == Intent.ACTION_VIEW) target = intent.dataString
            return Instrumentation.ActivityResult(Activity.RESULT_CANCELED, null)
        }
    }
    instrumentation.addMonitor(monitor)
    try {
        key(KeyEvent.KEYCODE_BUTTON_A)
        settle(300)
        check(target == HomeWall.home(emptyList(), loading = false).cards[1].store?.url && target != null) {
            "Unexpected discovery target: $target"
        }
    } finally {
        instrumentation.removeMonitor(monitor)
    }
    key(KeyEvent.KEYCODE_BUTTON_X)
    settle(650)
    shot("08d-add-game")
    visible("steam-entry", "wall-import-local", "wall-import-epic", "wall-import-gog")
    key(KeyEvent.KEYCODE_BUTTON_B)
    settle(650)
    focused("carousel-item-1")
    shot("08e-discovery-return")
    instrumentation.runOnMainSync { view.showSteamGames(games); view.selectSource(HomeSource.Stream) }
    settle(500)

    instrumentation.runOnMainSync { views().single { it.tag == "open-settings" }.performClick() }
    Thread.sleep(90)
    shot("09-sheet-mid-entry")
    settle(800)
    shot("10-sheet")
    key(KeyEvent.KEYCODE_BACK)
    settle(500)
    instrumentation.runOnMainSync { view.showSteamGames(games) }
    settle(650)
    key(KeyEvent.KEYCODE_BUTTON_Y)
    settle(600)
    shot("11-library")
    focused("library-item-1")
    visible(*LibraryFilter.entries.map { "library-filter-${it.name.lowercase()}" }.toTypedArray())
    visible("library-search", "library-options", "library-favorites", "page-back")
    key(KeyEvent.KEYCODE_BUTTON_R1)
    settle(500)
    instrumentation.runOnMainSync { check(tagged("library-filter-steam").isSelected) }
    focused("library-item-1")
    key(KeyEvent.KEYCODE_BUTTON_L1)
    settle(500)
    instrumentation.runOnMainSync { check(tagged("library-filter-all").isSelected) }
    key(KeyEvent.KEYCODE_BUTTON_A)
    settle(600)
    focused("detail-play")
    instrumentation.runOnMainSync { check((tagged("detail-title") as android.widget.TextView).text == "Hades") }
    var wasFavorite = false
    instrumentation.runOnMainSync { wasFavorite = tagged("detail-favorite").isSelected }
    key(KeyEvent.KEYCODE_BUTTON_X)
    settle(250)
    instrumentation.runOnMainSync { check(tagged("detail-favorite").isSelected != wasFavorite) }
    shot("11c-game-details")
    key(KeyEvent.KEYCODE_BUTTON_B)
    settle(650)
    focused("library-item-1")
    if (!wasFavorite) {
        click("library-favorites")
        shot("11d-favorites")
        visible("library-clear", "library-item-0")
        instrumentation.runOnMainSync {
            check(views().filterIsInstance<HomeTile>().any { it.card.title == "Hades" })
        }
        key(KeyEvent.KEYCODE_BUTTON_B)
        settle(500)
    }
    key(KeyEvent.KEYCODE_BUTTON_X)
    settle(550)
    focused("library-item-1")
    key(KeyEvent.KEYCODE_BUTTON_Y)
    settle(550)
    shot("11e-search")
    instrumentation.sendStringSync("hAdEs")
    sheetAction("搜索")
    shot("11g-results")
    visible("library-clear", "library-item-0")
    instrumentation.runOnMainSync { check(views().filterIsInstance<HomeTile>().single().card.title == "Hades") }
    click("library-clear")
    focused("library-item-1")
    click("library-options")
    shot("11f-options")
    sheetAction("列表")
    try {
        focused("library-item-1")
        shot("11h-list")
        instrumentation.runOnMainSync { check(tagged("library-item-1").width > tagged("library-item-1").height) }
    } finally {
        click("library-options")
        sheetAction("标准封面")
    }
    key(KeyEvent.KEYCODE_BUTTON_B)
    settle(700)
    shot("11b-return")
    focused("carousel-item-1")
    for (filter in listOf(LibraryFilter.Local, LibraryFilter.Gog, LibraryFilter.Epic)) {
        instrumentation.runOnMainSync { view.selectTab(SystemTab.Home, filter) }
        settle(550)
        val id = filter.name.lowercase()
        shot("12-$id")
        visible("$id-import", "$id-rescan", "$id-import-help")
        if (filter != LibraryFilter.Epic) {
            click("$id-import-help")
            checkImportGuide()
            closeSheet()
            visible("$id-import")
        }
    }
    key(KeyEvent.KEYCODE_BACK)
    settle(650)
    focused("carousel-item-1")
    instrumentation.runOnMainSync { view.selectTab(SystemTab.Arcade) }
    settle(650)
    visible("arcade-import", "arcade-help")
    instrumentation.onMainChecked("Arcade actions") {
        val actions = listOfNotNull(tagged("arcade-import"), views().singleOrNull { it.tag == "arcade-lan" }, tagged("arcade-help"))
        checkHomeActions(actions, allowLabel = true)
    }
    shot("12a-arcade")
    instrumentation.runOnMainSync { view.selectTab(SystemTab.Linux) }
    settle(650)
    instrumentation.onMainChecked("Linux action") {
        checkHomeActions(listOf(checkNotNull(view.defaultFocusView())), allowLabel = true)
    }
    shot("13-linux")
    visible("entry-title", "entry-status")
    instrumentation.runOnMainSync { view.selectTab(SystemTab.Epic) }
    settle(650)
    shot("14-epic")
    visible("tab-epic", "epic-store", "epic-import", "epic-rescan", "epic-import-help")
    focused("epic-store")
    checkSteamSetup(instrumentation, activity, ::shot)
    checkEditor(instrumentation, activity, ::shot)
    val covers = SteamCoverStore(activity)
    val image = try { covers.cachedBitmap("1145360", SteamCoverStore.Kind.Hero) } finally { covers.shutdown() }
    lateinit var overlay: SessionTakeoverView
    val coverChanges = mutableListOf<Boolean>()
    instrumentation.runOnMainSync {
        overlay = SessionTakeoverView(activity, view) { coverChanges += it }
        activity.findViewById<ViewGroup>(android.R.id.content).addView(overlay, ViewGroup.LayoutParams(-1, -1))
        check(view.importantForAccessibility == View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS)
        check(!tagged("epic-store").requestFocus())
        overlay.setGame("Hades")
        overlay.setArt(image)
        overlay.cancel.tag = "review-stop"
        overlay.report.tag = "review-report"
        overlay.secondary.tag = "review-retry"
        overlay.showSteam.tag = "review-show-steam"
        overlay.label.tag = "review-status"
        overlay.showStep(TakeoverState(TakeoverStep.Components, HomeUiText.takeoverUnpacking, 42, false))
    }
    settle(600)
    checkBrand(overlay)
    shot("15-starting")
    visible("review-stop", "review-report")
    instrumentation.onMainChecked("Compact loading actions") {
        checkHomeActions(listOf(overlay.cancel, overlay.report))
        check(overlay.cancel.contentDescription == HomeUiText.takeoverCancel)
        check(overlay.report.contentDescription == SessionMenuText.reportProblem)
        check(overlay.bar.progress == 42 && !overlay.bar.isIndeterminate)
        overlay.showStep(TakeoverState(TakeoverStep.Launching,
            SessionTakeoverPolicy.launchingLabel(HomeUiText.takeoverDirect, 60_000L), null, false))
    }
    settle(550)
    shot("16-waiting")
    visible("review-status", "review-stop", "review-report")
    instrumentation.onMainChecked("Show a usable Steam window while waiting") {
        check(overlay.bar.isIndeterminate)
        overlay.showStep(TakeoverState(TakeoverStep.Launching, HomeUiText.takeoverSteamLogin, null, false, canShowSteam = true))
    }
    settle(350)
    visible("review-show-steam", "review-stop", "review-report")
    shot("16a-steam")
    var recovery: SessionRecovery? = null
    instrumentation.onMainChecked("Configure the failure screen") {
        checkHomeActions(listOf(overlay.showSteam, overlay.cancel, overlay.report), allowLabel = true)
        val status = "first_present=1 launch_error=steam_client_crashed exit_signal=11"
        val error = TakeoverError.launch(GuestLaunchStatus.failure(status), RepairContext())
        overlay.showError(error, status, false) { recovery = it }
        check(!overlay.label.text.contains("exit_signal"))
    }
    settle(550)
    shot("17-retry")
    visible("review-stop", "review-report", "review-retry", "takeover-details")
    instrumentation.onMainChecked("Focus the recovery action before the secondary tools") {
        check(overlay.showSteam.visibility == View.GONE)
        check(overlay.cancel.contentDescription == HomeUiText.takeoverBack)
        checkHomeActions(listOf(overlay.secondary, overlay.cancel, tagged("takeover-details"), overlay.report), allowLabel = true)
        check(overlay.secondary.hasFocus())
        check(overlay.secondary.focusSearch(View.FOCUS_RIGHT) === overlay.cancel)
    }
    var handedOver = 0
    click("takeover-details")
    check(instrumentation.uiAutomation.rootInActiveWindow.findAccessibilityNodeInfosByText("exit_signal=11").isNotEmpty())
    key(KeyEvent.KEYCODE_BACK)
    settle(420)
    instrumentation.onMainChecked("Retry after a failed launch") {
        check(overlay.bar.visibility == View.GONE)
        check(overlay.secondary.text == HomeUiText.takeoverRetry)
        check(overlay.secondary.performClick() && recovery == SessionRecovery.Retry)
        overlay.showStep(SessionTakeoverPolicy.RECONNECTING)
        check(!overlay.failed && overlay.secondary.visibility == View.GONE)
        check(tagged("takeover-details").visibility == View.GONE)
        check(!overlay.secondary.hasOnClickListeners())
        check(overlay.cancel.contentDescription == HomeUiText.takeoverCancel)
        overlay.handOver { handedOver++ }
    }
    settle(650)
    instrumentation.onMainChecked("Restore the underlying game and handle a missing SD card") {
        check(handedOver == 1 && overlay.visibility == View.GONE)
        check(view.importantForAccessibility == View.IMPORTANT_FOR_ACCESSIBILITY_AUTO)
        check(tagged("epic-store").requestFocus())
        check(coverChanges == listOf(false))
        val refused = GuestLaunchStatus.parseStartFailure("launch_error=game_volume_unavailable /storage/1234-ABCD")
        val storage = TakeoverError.launch(refused, RepairContext())
        recovery = null
        overlay.showError(storage, refused?.detail, false) { recovery = it }
        check(!overlay.label.text.contains("/storage/"))
        check(overlay.secondary.text == HomeUiText.takeoverRetry)
        check(overlay.secondary.performClick() && recovery == SessionRecovery.Retry)
        overlay.reveal()
        check(!view.hasFocus() && !tagged("epic-store").requestFocus())
        val status = "first_present=0 launch_error=steamworks_bridge_missing launch_suggest=steam_client"
        val bridge = TakeoverError.launch(GuestLaunchStatus.failure(status), RepairContext())
        overlay.showError(bridge, null, true) { error("Unexpected recovery action") }
        val details = tagged("takeover-details")
        check(details.visibility == View.GONE && !details.hasOnClickListeners())
        check(overlay.secondary.visibility == View.GONE && !overlay.secondary.hasOnClickListeners())
        check(!overlay.label.text.contains(HomeUiText.openInSteam))
    }
    settle(350)
    visible("takeover-open-in-steam", "review-stop", "review-report")
    shot("17a-steam-launch")
    var picked = false
    instrumentation.onMainChecked("Offer Steam once, then switch to the image picker") {
        checkHomeActions(listOf(overlay.alternate, overlay.cancel, overlay.report), allowLabel = true)
        check(overlay.alternate.hasFocus() && (overlay.alternate as TextView).text == HomeUiText.openInSteam)
        overlay.showImagePicker(HomeUiText.chooseSteamImage) { picked = true }
    }
    settle(350)
    shot("17b-image-picker")
    instrumentation.onMainChecked("Clear the file action when copying starts") {
        checkHomeActions(listOf(overlay.secondary, overlay.cancel, overlay.report), allowLabel = true)
        check(overlay.alternate.visibility == View.GONE && overlay.bar.visibility == View.GONE)
        check(overlay.cancel.contentDescription == HomeUiText.close)
        check(overlay.secondary.hasFocus() && overlay.secondary.performClick() && picked)
        overlay.showMessage(HomeUiText.takeoverRootfs)
        check(overlay.bar.visibility == View.VISIBLE && overlay.cancel.contentDescription == HomeUiText.takeoverCancel)
        check(overlay.secondary.visibility == View.GONE && !overlay.secondary.hasOnClickListeners())
        overlay.hideNow()
        overlay.hideNow()
        check(coverChanges == listOf(false, true, false))
        check(tagged("epic-store").requestFocus())
        (overlay.parent as ViewGroup).removeView(overlay)
        checkCoverHandoff(activity)
    }
    val actions = mutableListOf<String>()
    val crash = instrumentation.onMainChecked("Show a recorded exit") {
        val report = CrashReportData(
            12345L, "com.langame.lunet:runtime", "main", CrashReportStore.KIND_RUNTIME_EXCEPTION,
            "Runtime exception", "IllegalStateException", "at Example.run(Example.kt:42)", "signal=11 (SIGSEGV)",
        )
        val page = activity.crashReportView(report, { actions += "home" }, { actions += "copy" }, { actions += "close" })
        activity.findViewById<ViewGroup>(android.R.id.content).addView(page, ViewGroup.LayoutParams(-1, -1))
        check(tagged("crash-details").visibility == View.GONE)
        check(descendants(page).filterIsInstance<TextView>().none { it.text.contains("SIGSEGV") })
        page
    }
    settle(550)
    visible("crash-home", "crash-toggle", "crash-copy", "crash-close")
    shot("18-crash")
    instrumentation.onMainChecked("Show and hide the diagnostic report") {
        val tools = listOf("crash-home", "crash-toggle", "crash-copy", "crash-close").map(::tagged)
        checkHomeActions(tools, allowLabel = true)
        val toggle = tagged("crash-toggle")
        check(toggle.performClick())
        check(toggle.isSelected && toggle.contentDescription == "收起详情" && toggle.tooltipText == toggle.contentDescription)
        val details = tagged("crash-details") as TextView
        check(details.visibility == View.VISIBLE && details.text.contains("Example.kt:42") && details.text.contains("SIGSEGV"))
        check(toggle.performClick() && details.visibility == View.GONE)
        check(!toggle.isSelected && toggle.contentDescription == "查看详情" && toggle.tooltipText == toggle.contentDescription)
        for (id in listOf("crash-copy", "crash-home", "crash-close")) check(tagged(id).performClick())
        check(actions == listOf("copy", "home", "close"))
        (crash.parent as ViewGroup).removeView(crash)
    }
    return "UI review captures (fixture rows, no session): ${shots.joinToString()} in $dir\n"
}

/** Exercise both image arrival orders without depending on CDN availability or timing. */
private fun checkCoverHandoff(activity: Activity) {
    val cards = HomeWall.home(emptyList(), loading = false).cards
    val stage = HomeStage(activity)
    val frame = Bitmap.createBitmap(200, 90, Bitmap.Config.ARGB_8888)
    val cover = Bitmap.createBitmap(20, 30, Bitmap.Config.ARGB_8888).apply { eraseColor(Color.RED) }
    val banner = Bitmap.createBitmap(60, 30, Bitmap.Config.ARGB_8888).apply { eraseColor(Color.GREEN) }
    fun render(card: WallCard, art: Bitmap, usePortrait: Boolean = true): Int {
        stage.game(card, art, usePortrait)
        stage.measure(View.MeasureSpec.makeMeasureSpec(200, View.MeasureSpec.EXACTLY),
            View.MeasureSpec.makeMeasureSpec(90, View.MeasureSpec.EXACTLY))
        stage.layout(0, 0, 200, 90)
        stage.draw(Canvas(frame))
        return frame.getPixel(170, 45)
    }
    check(Color.red(render(cards[0], cover)) > 150) { "Cover missing while the banner loads" }
    check(Color.green(render(cards[0], banner)) > 150)
    check(Color.green(render(cards[0], cover)) > 150) { "Late cover replaced a banner" }
    check(Color.red(render(cards[1], cover)) > 150) { "Previous game's artwork leaked" }
    check(Color.red(render(cards[1], cover, usePortrait = false)) < 100) { "Duplicate artwork on details" }

    val tile = WallTile(activity, cards.first(), mixed = false, onClick = {}, onFocused = {})
    fun hasTitle() = descendants(tile).any { it is TextView && it.isShown && it.text == tile.card.title }
    val content = activity.findViewById<ViewGroup>(android.R.id.content)
    tile.showSelected(true)
    content.addView(tile)
    try {
        check(hasTitle()) { "Missing title before artwork arrives" }
        tile.showLandscape(banner, reveal = true)
        check(!hasTitle()) { "Title overlaps the banner" }
        tile.showSelected(false, animate = false)
        check(hasTitle()) { "Missing title after leaving a banner without a portrait" }
        tile.showPortrait(cover, fade = false)
        check(!hasTitle()) { "Title overlaps the late portrait" }
    } finally {
        content.removeView(tile)
    }
}
