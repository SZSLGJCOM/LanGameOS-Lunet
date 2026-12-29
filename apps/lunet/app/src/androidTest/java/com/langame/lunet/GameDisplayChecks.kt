package com.langame.lunet

import android.app.Activity
import android.app.Instrumentation
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.SystemClock
import android.view.View
import android.view.ViewGroup
import android.view.inspector.WindowInspector
import android.widget.EditText
import android.widget.ScrollView
import android.widget.TextView
import org.json.JSONObject
import java.util.UUID

/** Exercise both production dialogs and the JNI-backed settings record for one disposable title. */
internal fun verifyGameDisplay(test: Instrumentation): String {
    val activity = launchProbeActivity(test)
    val game = "display-${UUID.randomUUID()}"
    fun controls(v: View): List<View> = listOf(v) + if (v is ViewGroup)
        (0 until v.childCount).flatMap { controls(v.getChildAt(it)) } else emptyList()
    fun choose(selected: String, next: String, capture: Boolean = false) {
        val deadline = SystemClock.elapsedRealtime() + 10_000
        while (SystemClock.elapsedRealtime() < deadline) {
            val done = test.onMainChecked("Select $next after $selected") {
                val root = WindowInspector.getGlobalWindowViews().lastOrNull { root ->
                    root.isAttachedToWindow && root.width > 0 && controls(root).any {
                        it.isSelected && it.contentDescription?.toString()?.substringBefore('，') == selected
                    }
                } ?: return@onMainChecked false
                val views = controls(root)
                fun row(name: String) = views.single { it.contentDescription?.toString()?.substringBefore('，') == name }
                if (capture) {
                    val scroll = views.filterIsInstance<ScrollView>().single()
                    scroll.scrollTo(0, row("智能适配（推荐）").top)
                    val bitmap = Bitmap.createBitmap(root.width, root.height, Bitmap.Config.ARGB_8888)
                    try {
                        root.draw(Canvas(bitmap))
                        requireNotNull(activity.getExternalFilesDir(null)).resolve("game-display.png")
                            .outputStream().use { check(bitmap.compress(Bitmap.CompressFormat.PNG, 100, it)) }
                    } finally { bitmap.recycle() }
                }
                check(row(next).performClick())
                true
            }
            if (done) return
            SystemClock.sleep(50)
        }
        error("Display selection did not appear: $selected")
    }
    fun saved() = ComponentManager.gameConfig(activity, "steam", game).getJSONObject("config")
    check(!ComponentManager.gameConfig(activity, "steam", game).getBoolean("custom"))
    try {
        test.onMainChecked("Open game settings") {
            GameSettingsSheet(activity, "steam", game, name = "显示测试") { error("Unexpected launch") }.show()
        }
        choose("智能适配（推荐）", "900p", capture = true)
        choose("900p", "铺满屏幕")
        clickLunetDialog(test, "帧率上限")
        clickLunetDialog(test, "45 FPS")
        clickLunetDialog(test, "帧生成")
        clickLunetDialog(test, "2 倍插帧")
        choose("铺满屏幕", HomeUiText.close)
        check(saved().getInt("fpsLimit") == 45 && saved().getString("frameGen") == "2x")
        check(saved().getString("displayMode") == "crop" && saved().getString("resolution") == "1600x900")
        val effects = mutableListOf<String>()
        val quick = test.onMainChecked("Open quick settings") {
            val launch = Intent().putExtra(LinuxSessionActivity.EXTRA_TYPE, "steam")
                .putExtra(LinuxSessionActivity.EXTRA_GAME, game)
            SessionGameSettings(activity, launch,
                onLiveUpscale = { mode, pct -> effects += "upscale $mode $pct" },
                onLiveFrameGen = { mode -> effects += "frames ${mode.nativeMode}" },
            ).also { it.show() }
        }
        clickLunetDialog(test, "帧生成")
        choose("2 倍插帧", "自适应屏幕刷新率")
        clickLunetDialog(test, "超分辨率与锐化")
        clickLunetDialog(test, "CAS 锐化")
        clickLunetDialog(test, "帧率上限")
        choose("45 FPS", "60 FPS")
        choose("铺满屏幕", "拉伸全屏")
        choose("拉伸全屏", "保持比例")
        choose("保持比例", "智能适配（推荐）")
        choose("900p", HomeUiText.close)
        check(saved().getString("displayMode") == "smart" && saved().getString("resolution") == "1600x900")
        check(saved().getInt("fpsLimit") == 60 && saved().getString("frameGen") == "auto")
        check(saved().getString("upscaleMode") == "cas")
        test.onMainChecked("Only instant settings reach the current game") {
            check(effects == listOf("frames 3", "upscale 1 55"))
        }
        test.onMainChecked("Reopen game settings") { quick.show() }
        clickLunetDialog(test, "帧生成")
        test.waitForIdleSync()
        test.onMainChecked("Close the outgoing game's picker") {
            check(WindowInspector.getGlobalWindowViews().any { root ->
                root.isAttachedToWindow && controls(root).any {
                    it.isSelected && it.contentDescription?.toString()?.startsWith("自适应屏幕刷新率") == true
                }
            })
            quick.close()
        }
        test.waitForIdleSync()
        test.onMainChecked("No stale setting survives the game") {
            check(WindowInspector.getGlobalWindowViews().none { root ->
                root.isAttachedToWindow && controls(root).any {
                    it.contentDescription?.toString()?.startsWith("2 倍插帧") == true
                }
            })
        }
        val custom = saved().put("separatePrefix", true).put("env", JSONObject().put("DXVK_HUD", "fps"))
        ComponentManager.setGameConfig(activity, "steam", game, custom)
        test.onMainChecked("Open settings by ID without a library selection") {
            GameSettingsSheet(activity, "steam", game) { error("Unexpected launch") }.show()
        }
        test.awaitUi("The previous library title is not reused") {
            focusedWindowViews().filterIsInstance<TextView>().any { it.text.toString() == "游戏 $game" }
        }
        clickLunetDialog(test, "查看推荐设置")
        clickLunetDialog(test, "应用推荐设置")
        choose("900p", "恢复默认")
        check(saved().getBoolean("separatePrefix") && saved().getJSONObject("env").getString("DXVK_HUD") == "fps")
        clickLunetDialog(test, "恢复默认设置")
        choose("720p（默认）", HomeUiText.close)
        val reset = saved()
        check(reset.length() == 1 && reset.getBoolean("separatePrefix"))
        RuntimeDataLease.acquire(activity.filesDir).use {
            val failure = runCatching { ComponentManager.resetPrefix(activity, "steam", game) }.exceptionOrNull()
            check(failure is RuntimeDataLease.Busy)
        }
        checkDriverSelection(test, activity)
        var entered: String? = null
        test.onMainChecked("Open the Steam ID editor") { GameSettingsSheet.ask(activity) { entered = it } }
        test.awaitUi("The Steam ID field is focused") { focusedWindowViews().any { it is EditText && it.hasFocus() } }
        test.onMainChecked("Only game IDs that Steam can launch reach settings") {
            val views = focusedWindowViews()
            val input = views.filterIsInstance<EditText>().single()
            val submit = views.single { it.id == android.R.id.button1 }
            input.setText("4294967296")
            check(submit.performClick() && input.error != null && entered == null)
            input.setText("570")
            check(submit.performClick() && entered == "570")
        }
        return "Verified per-game and live display settings, picker lifetime, driver selection and save location.\n"
    } finally {
        ComponentManager.removeGameConfig(activity, "steam", game)
        test.onMainChecked("Finish display fixture") { activity.finish() }
    }
}

private fun checkDriverSelection(test: Instrumentation, activity: Activity) {
    val status = JSONObject("""{"slots":[{"slot":"vulkanDriver","active":"current","candidates":[
        {"id":"current","version":"26.3","installed":true},{"id":"other","version":"27.0","installed":false}]}]}""")
    val current = JSONObject("""{"components":{"vulkanDriver":"removed","dxvk":"pinned"},"env":{"A":"custom"}}""")
    val config = JSONObject("""{"dxvk":false,"env":{"A":"default","B":"suggested"}}""")
    keepGameOverrides(config, current)
    check(config.optBoolean("dxvk", true) && config.getJSONObject("env").getString("A") == "custom" &&
        config.getJSONObject("env").getString("B") == "suggested")
    test.onMainChecked("Show driver settings with a removed version") {
        val sheet = LunetSheet(activity, "测试游戏")
        sheet.componentChoice("Vulkan 驱动", "vulkanDriver", status, config) { change -> change(config) }
        sheet.show()
    }
    test.awaitUi("The removed pin is visible") {
        focusedWindowViews().any { it.contentDescription == "Vulkan 驱动，已指定的版本不可用" }
    }
    clickLunetDialog(test, "Vulkan 驱动")
    test.awaitUi("Only installed drivers can be selected") {
        focusedWindowViews().filter { it.isClickable }.mapNotNull { it.contentDescription?.toString() }
            .filterNot { it == HomeUiText.close } == listOf("跟随组件库 · 26.3", "26.3")
    }
    clickLunetDialog(test, "跟随组件库 · 26.3")
    val pins = config.getJSONObject("components")
    check(!pins.has("vulkanDriver") && pins.getString("dxvk") == "pinned")
}
