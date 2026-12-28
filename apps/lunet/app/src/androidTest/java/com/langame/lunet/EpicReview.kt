package com.langame.lunet

import android.app.Instrumentation
import android.content.Context
import android.os.SystemClock
import android.view.KeyEvent
import android.view.View
import java.io.File
import java.nio.file.Files

/** Explicit network probe. Use fresh cache and guest roots and never execute the installer. */
internal fun verifyEpicBootstrap(context: Context): String {
    val root = Files.createTempDirectory(context.cacheDir.toPath(), "epic-bootstrap-").toFile().canonicalFile
    try {
        var received = 0L
        try {
            EpicBootstrap.download(root, { received < 1024 * 1024 }) { position, _ -> received = position }
            error("Expected a paused download")
        } catch (_: DownloadCancelled) {
            check(received in 1 until EpicBootstrap.SIZE)
        }
        var first = -1L
        val file = EpicBootstrap.download(root, { true }) { position, _ ->
            if (first < 0) first = position
            check(position >= received) { "Expected HTTP range support" }
        }
        check(first == received && file.length() == EpicBootstrap.SIZE)
        val staged = file.inputStream().use { input ->
            EpicClientFiles.stage(root, input, official = EpicBootstrap.Package.Launcher) { true }
        }
        check(staged.length() == EpicBootstrap.SIZE && staged.extension == "msi")
        check(EpicBootstrap.download(root, { true }) { bytes, _ -> check(bytes == EpicBootstrap.SIZE) } == file)
        val mono = EpicBootstrap.Package.MonoArm64
        val runtime = EpicBootstrap.download(root, { true }, mono) { _, _ -> }
        val second = runtime.inputStream().use { EpicClientFiles.stage(root, it, official = mono) { true } }
        check(second != staged && second.length() == mono.size)
        return "Epic launcher ${EpicBootstrap.VERSION} resumed at $first bytes. Wine Mono, SHA-256, both MSIs and cache reuse verified. No execution.\n"
    } catch (failure: Exception) {
        // The URL embedded in a transport exception may include a temporary signature.
        error("Epic installer network probe failed (${failure.javaClass.simpleName})")
    } finally {
        root.deleteRecursively()
    }
}

/** Read-only aggregate status. Keep account identifiers, titles, file paths and credentials out of reports. */
internal fun epicDeviceStatus(context: Context): String {
    val scan = EpicStore.scan(context, TitleScan(emptyList(), emptyList()))
    check(scan.failure == null) { scan.failure.orEmpty() }
    val state = requireNotNull(scan.epic)
    val complete = scan.rows.count { it.epic?.install?.complete == true }
    val known = scan.rows.count { it.epic?.metadata?.clientLibrary == true }
    val ready = scan.rows.count { it.epic?.install?.complete == true && it.epic.product != null }
    return "Epic cached state: launcher=${state.installed} accounts=${state.accounts.size} ownedRecords=$known " +
        "complete=$complete pending=${state.pending} invalid=${state.invalid} activationIds=$ready. " +
        "No sign-in, ownership, gameplay or cloud verification.\n"
}

/** Enter and leave the real Android Epic tab and client sheet without opening a URL or a session. */
internal fun verifyEpicEntry(test: Instrumentation): String {
    val activity = launchProbeActivity(test)
    fun views() = lunetViews(activity)
    // A translated parent can round a child's screen bounds outwards between animation frames.
    fun View.inPosition() = isLaidOut && generateSequence(this) { it.parent as? View }.all { it.matrix.isIdentity }
    fun await(label: String, ready: () -> Boolean) {
        val deadline = SystemClock.elapsedRealtime() + 15_000
        while (!ready()) {
            check(SystemClock.elapsedRealtime() < deadline) { "Timed out waiting for $label" }
            Thread.sleep(100)
        }
        test.waitForIdleSync()
    }
    fun shot(file: String) {
        val root = File(test.targetContext.cacheDir, "epic-review")
        check(root.isDirectory || root.mkdirs())
        test.saveUiScreenshot(File(root, file))
    }
    try {
        await("Lunet home") { test.onMainChecked("Home") { views().any { it is LunetHomeView } } }
        val home = test.onMainChecked("Select Epic") {
            views().filterIsInstance<LunetHomeView>().single().apply { selectTab(SystemTab.Epic) }
        }
        val required = listOf("epic-store", "epic-import", "epic-rescan", "epic-import-help")
        await("Epic actions") {
            test.onMainChecked("Epic actions") {
                required.all { tag -> views().any { it.tag == tag && it.isShown && it.isEnabled && it.width > 0 && it.inPosition() } }
            }
        }
        test.onMainChecked("Epic controls") {
            checkHomeActions(required.map { id -> views().single { it.tag == id } }, allowLabel = true)
            if (views().none { it.tag == "library-item-0" }) check(home.defaultFocusView()?.tag == "epic-store")
        }
        shot("library.png")
        test.onMainChecked("Open Epic panel") { check(views().single { it.tag == "epic-store" }.performClick()) }
        await("Epic library controls") {
            test.uiAutomation.rootInActiveWindow?.findAccessibilityNodeInfosByText("刷新游戏记录")?.isNotEmpty() == true
        }
        fun hasAction(label: String) = test.uiAutomation.rootInActiveWindow
            ?.findAccessibilityNodeInfosByText(label)?.isNotEmpty() == true
        fun closePanel() {
            test.sendKeyDownUpSync(KeyEvent.KEYCODE_BUTTON_B)
            await("back to Epic") { test.onMainChecked("Epic focus") { activity.hasWindowFocus() && home.isShown } }
        }
        val blocked = hasAction(HomeUiText.whyUnavailable)
        val entry = test.onMainChecked("Epic primary action") {
            val button = views().single { it.tag == "epic-store" }
            (if (button is android.widget.TextView) button.text else button.contentDescription).toString()
        }
        if (blocked) {
            check(entry == "Epic 游戏库" && hasAction("导入已有的游戏库快照"))
            check(!hasAction("下载并安装 Epic") && !hasAction("选择安装包") && !hasAction("打开 Epic 游戏库"))
            shot("library-offline.png")
            closePanel()
            // Exercise the installer controls separately on an emulator without a guest runtime.
            test.onMainChecked("Open Epic installer controls") {
                EpicStoreSheet(activity, {}) { _, _, _ -> error("Unexpected launch") }.show(null, null)
            }
            await("Installer controls") { hasAction("刷新游戏记录") }
        }
        if (hasAction("选择安装包")) {
            check(hasAction("下载并安装 Epic"))
            if (!blocked) check(entry == "安装 Epic")
        } else {
            check(hasAction("账号与下载") && hasAction("打开 Epic 游戏库"))
        }
        Thread.sleep(350)
        shot("client.png")
        closePanel()
        test.onMainChecked("Refresh") { check(views().single { it.tag == "epic-rescan" }.performClick()) }
        await("Epic after refresh") {
            test.onMainChecked("Refreshed") { views().any { it.tag == "epic-rescan" && it.isShown && it.isEnabled } }
        }
        // Exercise a second page and the uninstalled game details without writing to a real
        // launcher profile, changing the selected account, or dispatching an installation.
        val account = List(49) { index ->
            val id = "Test" + index.toString().padStart(2, '0')
            EpicCatalogEntry(id, "测试游戏 $id", "ns", "item$index", null, owned = true, clientLibrary = true)
        }
        val data = EpicStore.merge(TitleScan(emptyList(), emptyList()), EpicStore.prefix(activity),
            EpicInstallScan(emptyList()), emptyList(), account, launcher = true)
        test.onMainChecked("Show library") { home.showTitleScan(TitleSource.Epic, data) }
        await("Epic first page") {
            test.onMainChecked("First page") {
                views().filterIsInstance<HomeTile>().count() == 48 && views().any { it.tag == "epic-rescan" && it.inPosition() }
            }
        }
        test.sendKeyDownUpSync(KeyEvent.KEYCODE_DPAD_UP)
        test.waitForIdleSync()
        test.onMainChecked("Epic library toolbar") {
            val tools = required + listOf("library-search", "library-favorites", "library-options")
            checkHomeActions(tools.map { id -> views().single { it.tag == id } })
            val rescan = views().single { it.tag == "epic-rescan" }
            check(rescan.requestFocus())
            check(views().filterIsInstance<HintBar>().single { it.tag == "gamepad-hint" }.hint.startsWith("A ${HomeUiText.titleRescan} ·"))
        }
        shot("library-filled.png")
        fun step(label: String) = test.onMainChecked(label) {
            val button = views().filterIsInstance<android.widget.ImageButton>().single { it.contentDescription == label }
            check(button.isEnabled && button.tooltipText == label && button.performClick())
        }
        step("下一页")
        await("Epic last page") {
            test.onMainChecked("Page two") {
                views().filterIsInstance<HomeTile>().singleOrNull()?.card?.row?.id == "Test48"
            }
        }
        test.onMainChecked("Open account game") { check(views().filterIsInstance<HomeTile>().single().performClick()) }
        await("Account game actions") {
            test.onMainChecked("Account actions") {
                val expected = if (blocked) HomeUiText.whyUnavailable else "通过 Epic 安装"
                val play = views().singleOrNull { it.tag == "detail-play" } as? android.widget.Button
                play != null && play.text == expected && play.inPosition() &&
                    views().any { it.tag == "detail-epic-client" } == !blocked && views().none { it.tag == "detail-manage" }
            }
        }
        test.onMainChecked("Epic game detail tools") {
            fun tagged(id: String) = views().single { it.tag == "detail-$id" }
            val status = (tagged("status") as android.widget.TextView).text
            check(status.endsWith("未安装"))
            if (blocked) check(status.contains(HomeUiText.heroUnsupported) ||
                status.contains(HomeUiText.desktopUnsupportedCheckIncomplete))
            checkHomeActions(listOf(tagged("play"), tagged("favorite")), allowLabel = true)
            if (!blocked) checkHomeActions(listOf(tagged("epic-client")))
        }
        shot("game-details.png")
        test.onMainChecked("Back to page two") {
            val back = views().single { it.tag == "page-back" }
            check(back.contentDescription == "返回Epic" && back.performClick())
            check(views().filterIsInstance<HomeTile>().single().card.row?.id == "Test48")
        }
        step("上一页")
        test.onMainChecked("Return to page one") { check(views().filterIsInstance<HomeTile>().count() == 48) }
        val titles = listOf("北境航线", "回声港", "极光列车", "山海远行", "夜空旅人", "星河漂移")
        val posters = titles.mapIndexed { i, name -> data.rows[i].copy(title = name) }
        test.onMainChecked("Show Epic posters without cover art") {
            home.showTitleScan(TitleSource.Epic, data.copy(rows = posters))
        }
        await("Epic posters") {
            test.onMainChecked("Epic poster layout") {
                val tiles = views().filterIsInstance<HomeTile>()
                tiles.size == posters.size && tiles.all { it.inPosition() }
            }
        }
        test.onMainChecked("Epic poster focus and aspect ratio") {
            val tiles = views().filterIsInstance<HomeTile>()
            check(tiles.all { it.width > 0 && it.height == it.width * 3 / 2 && it.card.title in titles })
            check(tiles[1].requestFocus())
        }
        test.waitForIdleSync()
        Thread.sleep(HomeMotion.BASE_MS)
        shot("library-focused.png")
        if (!blocked) test.onMainChecked("Imported game has a single launcher action") {
            val row = data.rows.first()
            val imported = row.copy(error = "launcher_required", epic = requireNotNull(row.epic).copy(imported = true))
            home.showTitleScan(TitleSource.Epic, data.copy(rows = listOf(imported)))
            check(views().filterIsInstance<HomeTile>().single().performClick())
            val primary = views().single { it.tag == "detail-play" } as android.widget.Button
            check(primary.text == "打开 Epic 启动器" && primary.isEnabled)
            check(views().none { it.tag == "detail-epic-client" })
            check(views().any { it.tag == "detail-manage" })
        }
        return "Epic controls, gamepad back, rescan, paging and account game details passed. No store operation dispatched.\n"
    } finally {
        test.runOnMainSync { activity.finish() }
    }
}
