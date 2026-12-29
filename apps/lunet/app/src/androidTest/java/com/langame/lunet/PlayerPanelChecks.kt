package com.langame.lunet

import android.app.Activity
import android.app.AlertDialog
import android.app.Dialog
import android.app.Instrumentation
import android.graphics.Rect
import android.os.SystemClock
import android.view.KeyEvent
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import android.widget.Button
import android.widget.ImageButton
import android.widget.ProgressBar

/** Exercise the actual views without downloading Steam, writing saves or launching a game. */
internal fun checkSteamSetup(test: Instrumentation, activity: Activity, shot: (String) -> Unit) {
    var retries = 0
    var cancels = 0
    val mb = 1024L * 1024
    val overlay = test.onMainChecked("Show Steam download") {
        SteamSetupOverlay(activity, { retries++ }, { cancels++ }).apply {
            activity.addContentView(this, ViewGroup.LayoutParams(-1, -1))
            render(SteamSetupUiModel.fromProgress(SteamBootstrap.Progress(
                SteamBootstrap.Phase.Download, 42 * mb, 100 * mb, 3 * mb)))
        }
    }
    fun controls() = descendants(overlay).filter { it.isShown }
    try {
        test.waitForIdleSync()
        SystemClock.sleep(350)
        test.onMainChecked("Steam download progress and cancel") {
            val progress = controls().filterIsInstance<ProgressBar>().single()
            check(!progress.isIndeterminate && progress.progress == 42)
            checkHomeActions(controls().filterIsInstance<ImageButton>().also { check(it.size == 1) })
        }
        shot("14a-steam-download")
        test.onMainChecked("Show interrupted Steam download") {
            overlay.render(SteamSetupUiModel.failed(SteamBootstrap.Phase.Download,
                uiText(R.string.steam_interrupted), 42 * mb, 100 * mb))
        }
        test.waitForIdleSync()
        SystemClock.sleep(350)
        shot("14b-steam-resume")
        test.onMainChecked("Resume download without cancelling") {
            val actions = controls().filter { it is Button || it is ImageButton }
            check(actions.size == 3)
            checkHomeActions(actions, allowLabel = true)
            val retry = actions.first() as Button
            check(retry.text == uiText(R.string.steam_resume) && retry.performClick() && retries == 1 && cancels == 0)
            overlay.render(SteamSetupUiModel.fromProgress(SteamBootstrap.Progress(SteamBootstrap.Phase.Download)))
            val cancel = controls().filterIsInstance<ImageButton>().single()
            check(cancel.contentDescription == HomeUiText.takeoverCancel && cancel.performClick() && cancels == 1)
        }
    } finally { test.onMainChecked("Remove Steam setup") { (overlay.parent as ViewGroup).removeView(overlay) } }
}

internal fun checkEditor(test: Instrumentation, activity: Activity, shot: (String) -> Unit) {
    var submitted: String? = null
    val (dialog, field) = test.onMainChecked("Open game name editor") {
        val input = LunetStyle.input(activity, HomeUiText.titleRenameHint).apply { setText("月影行动") }
        showLunetEditor(activity, HomeUiText.titleRename, input) {
            submitted = input.text.toString()
            true
        } to input
    }
    test.waitForIdleSync()
    SystemClock.sleep(350)
    shot("14c-name")
    test.onMainChecked("Allow clearing a custom title with keyboard Done") {
        check(field.hasFocus() && dialog.getButton(AlertDialog.BUTTON_POSITIVE).height >= activity.dp(48))
        field.setText("")
        field.onEditorAction(EditorInfo.IME_ACTION_DONE)
        check(submitted == "" && !dialog.isShowing)
    }
}

internal fun checkPlayerSheets(test: Instrumentation, activity: Activity) {
    val dir = requireNotNull(activity.getExternalFilesDir(null))
    fun shot(name: String) {
        test.waitForIdleSync()
        SystemClock.sleep(360)
        test.saveUiScreenshot(dir.resolve("$name.png"))
    }
    fun back(dialog: Dialog) {
        test.sendKeyDownUpSync(KeyEvent.KEYCODE_BUTTON_B)
        test.waitForIdleSync()
        test.onMainChecked("Gamepad B closes the current sheet") { check(!dialog.isShowing) }
    }
    // The preceding toolbar gestures leave Android in touch mode. Navigate as a controller user.
    test.sendKeyDownUpSync(KeyEvent.KEYCODE_DPAD_UP)
    test.waitForIdleSync()
    test.onMainChecked("Setup waits for a choice before picking a file or opening streaming") {
        val choices = mutableListOf<String>()
        fun rows(sheet: LunetSheet) = descendants(requireNotNull(sheet.dialog.window).decorView).filter {
            it.isClickable && it.contentDescription != null && it.contentDescription != HomeUiText.close
        }
        fun labels(sheet: LunetSheet) = rows(sheet).map { it.contentDescription.toString() }
        fun action(label: String, description: String) = uiText(R.string.label_and_description, label, description)
        val sources = LunetSheet(activity, ComponentSetupText.title)
        sources.setupSources(fetchDefault = { choices += "fetch" }, pickLocal = { choices += "pick" })
        sources.show()
        check(choices.isEmpty())
        check(labels(sources) == listOf(
            action(ComponentSetupText.acquireDefault, ComponentSetupText.acquireDefaultDesc),
            action(ComponentSetupText.pickSetup, ComponentSetupText.pickSetupDesc),
        ))
        check(rows(sources).last().performClick() && choices == listOf("pick"))
        val local = LunetSheet(activity, ComponentSetupText.title)
        local.setupSources(fetchDefault = null) { choices += "retry" }
        local.show()
        check(labels(local) == listOf(uiText(R.string.setup_pick_again)))
        local.dialog.dismiss()
        val failed = LunetSheet(activity, ComponentSetupText.unavailableTitle)
        failed.setupFailureActions(SetupOfferCase.Unsupported, { choices += "retry" },
            { choices += "stream" }, { choices += "details" })
        failed.show()
        check(choices == listOf("pick"))
        check(labels(failed) == listOf(
            action(ComponentSetupText.openStream, ComponentSetupText.openStreamDesc),
            action(ComponentSetupText.details, ComponentSetupText.detailsDesc),
        ))
        check(rows(failed).first().performClick() && choices == listOf("pick", "stream"))
    }
    val unpin = uiText(R.string.setup_unpin, "DXVK")
    val components = test.onMainChecked("Reopen a component after pinning its version") {
        val sheet = LunetSheet(activity, HomeUiText.components)
        repeat(18) { sheet.action("Wine $it") {} }
        sheet.text(uiText(R.string.setup_in_use, "DXVK")).action(unpin) {}
        sheet.openAtLastAction()
        sheet.action(uiText(R.string.setup_change_config)) {}
        sheet.show()
    }
    test.awaitUi("The changed component stays visible and reachable by controller") {
        val row = components.currentFocus ?: return@awaitUi false
        val visible = Rect()
        row.contentDescription == unpin && row.getGlobalVisibleRect(visible) && visible.height() == row.height
    }
    back(components)
    var deleted = false
    val reset = test.onMainChecked("Open shared Wine prefix warning") {
        SelfRepairScreen.sharedPrefixReset(activity, "vkcube", {}, { deleted = true }).show()
    }
    test.awaitUi("Cancel is focused before deleting shared saves") {
        reset.currentFocus?.contentDescription == uiText(R.string.action_cancel)
    }
    back(reset)
    check(!deleted)
    var ended = false
    val menu = test.onMainChecked("Open local game menu") {
        SessionMenuSheets.showMenu(activity, onHome = {}, onInput = {}, onEnd = { ended = true },
            hudMode = HudMode.Standard, onHud = {}, onControls = {}, onPadEdit = {}, onQuickSwitch = {},
            onSuspend = {}, onCheckpoint = {}, onReview = {}, onLan = {})
    }
    shot("game-actions")
    test.onMainChecked("Default game action") {
        check(menu.currentFocus?.contentDescription == SessionMenuText.resume) {
            "Expected Resume, got ${menu.currentFocus?.contentDescription} (touch=${menu.window?.decorView?.isInTouchMode})"
        }
    }
    back(menu)
    val confirm = test.onMainChecked("Confirm end") { SessionMenuSheets.confirmEnd(activity) { ended = true } }
    shot("game-confirm")
    back(confirm)
    check(!ended)
    val settings = test.onMainChecked("Performance choices") {
        showHudSettings(activity, HudSettings(), {}, {})
    }
    shot("game-performance")
    test.onMainChecked("Performance choices retain space for text and touch") {
        val choices = descendants(requireNotNull(settings.window).decorView).filterIsInstance<Button>()
        val positions = choices.filter { it.text == uiText(R.string.hud_top) || it.text == uiText(R.string.hud_bottom) }
        check(positions.size == 2 && positions.all { it.width < activity.dp(120) })
        check(choices.all { it.height >= activity.dp(48) && it.layout.getEllipsisCount(0) == 0 })
    }
    back(settings)

    val roomHint = "房间码不正确，请核对房主显示的六位数字"
    // Native Chinese hints stay in Details when the player uses English.
    val chinese = activity.resources.configuration.locales[0].language == AppLanguage.Chinese.locale.language
    check(playerMessage(roomHint) == if (chinese) roomHint else null)
    check(playerMessage("无法写入街机存档：No space left (os error 28)") == null)
    check(playerMessage("无法读取 /data/user/0/example") == null)
    val hide = PadAutoHide().apply { onGamepadInput(SystemClock.uptimeMillis()) }
    var saving: Boolean? = null
    for (saved in listOf(false, true)) {
        val pause = test.onMainChecked("Open arcade pause") {
            arcadePauseSheet(activity, "星际竞速", if (saved) System.currentTimeMillis() - 900_000L else null, { saving = it }, { ended = true },
                ArcadePad(activity, 4, { _, _ -> }), hide).show()
        }
        shot(if (saved) "arcade-saved" else "arcade-pause")
        test.onMainChecked("Arcade save availability") {
            val root = requireNotNull(pause.window).decorView
            fun button(name: String) = checkNotNull(root.findViewWithTag<Button>("arcade-$name"))
            check(pause.currentFocus === button("resume"))
            for (name in listOf("resume", "layout", "save", "load")) {
                val button = button(name)
                check(button.height == activity.dp(48) && button.layout.getEllipsisCount(0) == 0) {
                    "Arcade $name at ${button.width}×${button.height}, ellipsis ${button.layout.getEllipsisCount(0)}"
                }
            }
            check(button("load").isEnabled == saved && button("load").isFocusable == saved)
            check(button(if (saved) "load" else "save").performClick() && saving == !saved)
        }
        back(pause)
        check(!ended)
    }
}
