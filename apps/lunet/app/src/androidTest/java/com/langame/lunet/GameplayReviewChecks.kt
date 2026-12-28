package com.langame.lunet

import android.app.Instrumentation
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.view.View
import android.view.inspector.WindowInspector
import android.widget.TextView
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.nio.file.Files
import java.util.UUID

/** The HUD fixture owns only this temporary title and its isolated preferences. */
internal fun verifyGameplayReview(test: Instrumentation, activity: MainActivity, images: File) {
    check(LocalPlayReview.capture(0) == null)
    val key = "fixture-${UUID.randomUUID()}"
    val config = JSONObject().put("fpsLimit", 40)
    val trial = JSONObject().put("game", key).put("driver", "mali|panvk_d3d12_limited|test-panvk@v26.3.1-3")
        .put("config", config).put("startedAtMs", 1_797_048_000_000L)
        .put("versions", JSONObject().put("vulkanDriver", "v26.3.1-3").put("dxvk", "2.6")).put("digests", JSONObject())
    val times = JSONArray(List(120) { if (it < 10) 60_000 else 20_000 })
    val window = JSONObject().put("intervalsUs", times).put("trial", trial)
    val data = JSONObject().put("window", window).put("atMs", 1_797_048_012_000L)
        .put("outcome", PlayOutcome.Graphics.name)
    val temp = Files.createTempDirectory(activity.cacheDir.toPath(), "review-").toFile()
    val prefs = activity.getSharedPreferences(key, Context.MODE_PRIVATE)
    try {
        val file = temp.resolve("play-reviews-v1/$key.json")
        check(file.parentFile!!.mkdirs())
        file.writeText(data.toString())
        val sample = checkNotNull(LocalPlayReview.read(temp, key))
        check(sample.summary.contains("42.9 FPS") && sample.summary.contains("60.0 ms"))
        check(sample.summary.contains("10 个超过 50 ms"))
        check(sample.outcome == PlayOutcome.Graphics && LocalPlayReview.read(temp, "other") == null)
        sample.save(temp, PlayOutcome.Playable)
        val good = checkNotNull(LocalPlayReview.read(temp, key))
        check(good.outcome == PlayOutcome.Playable && good.trial.getString("game") == key)
        file.writeText(data.put("window", window.put("trial", trial.put("game", "other"))).toString())
        check(runCatching { LocalPlayReview.read(temp, key) }.isFailure)

        val legacy = JSONObject().put("manual", JSONObject().put("fpsLimit", 30))
        check(prefs.edit().putString("$key.good", legacy.toString()).commit())
        val points = GameRecoveryPoints(prefs, key)
        check(points.confirmed() == null && points.snapshot()!!.has("manual"))
        points.saveTrial(good.trial)
        check(points.snapshot()!!.getJSONObject("manual").getInt("fpsLimit") == 30)
        points.saveManual(JSONObject().put("fpsLimit", 60))
        check(points.snapshot()!!.getJSONObject("manual").getInt("fpsLimit") == 60)
        check(points.confirmed()!!.getJSONObject("trial").getJSONObject("config").getInt("fpsLimit") == 40)

        fun screenshot(root: View, name: String) {
            val bitmap = Bitmap.createBitmap(root.width, root.height, Bitmap.Config.ARGB_8888)
            try {
                root.draw(Canvas(bitmap))
                images.resolve("hud-$name.png").outputStream().use {
                    check(bitmap.compress(Bitmap.CompressFormat.PNG, 100, it))
                }
            } finally { bitmap.recycle() }
        }
        fun openProfiles(review: LocalPlayReview) {
            val settings = JSONObject().put("trial", review.trial).put("config", config)
            val profiles = GameProfiles(activity, "vkcube", key, "掌机游戏", null, settings, Result.success(review)) {}
            val sheet = LunetSheet(activity, "游戏设置")
            profiles.addActions(sheet)
            val entry = sheet.show()
            val actions = descendants(requireNotNull(entry.window).decorView)
            check(actions.single { it.contentDescription?.startsWith("可玩配置与兼容性记录") == true }.performClick())
        }
        fun dialogWith(title: String) = WindowInspector.getGlobalWindowViews().single { root ->
            root.isAttachedToWindow && descendants(root).filterIsInstance<TextView>().any { it.text == title }
        }
        val dialog = test.onMainChecked("Review pre-menu intervals") { sample.show(activity) }
        test.waitForIdleSync()
        test.onMainChecked("Inspect review choices and cancel") {
            val view = requireNotNull(dialog.window).decorView
            screenshot(view, "review")
            val choices = descendants(view)
            check(choices.filterIsInstance<TextView>().any { it.text == sample.summary })
            check(choices.single { it.contentDescription == "跳过，返回游戏" }.performClick())
            check(!dialog.isShowing)
            openProfiles(sample)
        }
        test.waitForIdleSync()
        test.onMainChecked("Negative gameplay cannot be promoted from the same launch") {
            val view = dialogWith("本机游戏表现")
            screenshot(view, "review-profile")
            val items = descendants(view).filterIsInstance<TextView>().map { it.text.toString() }
            check(items.any { it.contains("画面异常") })
            check(items.any { it.contains("Mali · PanVK") && it.contains("v26.3.1-3") && it.contains("DXVK 2.6") })
            check(items.none { it.contains("panvk_d3d12_limited") })
            check(items.none { it == "保存为可玩配置" || it == "确认上次启动的配置可玩" })
            check(descendants(view).single { it.contentDescription == HomeUiText.close }.performClick())
            openProfiles(good)
        }
        test.waitForIdleSync()
        test.onMainChecked("A playable review requires separate confirmation") {
            val actions = descendants(dialogWith("本机游戏表现"))
            check(actions.single { it.contentDescription?.startsWith("保存为可玩配置") == true }.performClick())
        }
        test.waitForIdleSync()
        test.onMainChecked("Cancel without writing a recovery point") {
            val actions = descendants(dialogWith("确认游戏可以正常游玩"))
            check(actions.any { it.contentDescription == "确认并保存" })
            check(actions.single { it.contentDescription == "取消" }.performClick())
        }
    } finally {
        activity.deleteSharedPreferences(key)
        temp.deleteRecursively()
    }
}
