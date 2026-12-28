package com.langame.lunet

import android.accessibilityservice.AccessibilityServiceInfo
import android.app.Instrumentation
import android.app.LocaleManager
import android.graphics.Rect
import android.os.Build
import android.view.KeyEvent
import android.view.View
import android.view.accessibility.AccessibilityNodeInfo
import android.view.inspector.WindowInspector
import android.widget.Button
import android.widget.TextView
import java.io.File
import java.util.UUID

/** Run the production menu in both directions and restore the original language override. */
internal fun verifyAppLanguage(test: Instrumentation): String {
    val context = test.targetContext
    val store = UiLanguageStore(context.noBackupFilesDir)
    val restore: () -> Unit = if (Build.VERSION.SDK_INT >= 33) {
        val manager = context.getSystemService(LocaleManager::class.java)
        val original = manager.applicationLocales
        val reset: () -> Unit = { manager.applicationLocales = original }
        reset
    } else {
        val original = store.read()
        val reset: () -> Unit = {
            if (original == null) store.clear() else check(store.save(original))
            AppLanguages.bind(context)
        }
        reset
    }
    val guest = GuestLanguage.locale(context)
    val override = GuestLanguage.stored(context)
    val system = GuestLanguage.systemLocale(context)
    val original = AppLanguage.preferred(listOf(uiLocale))
    val activity = launchProbeActivity(test)
    val automation = test.uiAutomation
    fun button() = focusedWindowViews().singleOrNull { it.tag == "settings-language" } as? Button
    fun dismissFirstRunHint() {
        // Android 12 can show the immersive-mode hint after the activity has already gained focus.
        val root = automation.rootInActiveWindow ?: return
        if (root.packageName != "android" ||
            root.findAccessibilityNodeInfosByViewId("android:id/immersive_cling_title").isEmpty()) return
        root.findAccessibilityNodeInfosByViewId("android:id/ok")
            .singleOrNull { it.isClickable }?.performAction(AccessibilityNodeInfo.ACTION_CLICK)
    }
    fun checkMenu(language: AppLanguage, afterSwitch: Boolean) {
        val chinese = language == AppLanguage.Chinese
        val title = if (chinese) "设置" else "Settings"
        val target = if (chinese) "English" else "中文"
        val display = if (chinese) "画面设置" else "Display"
        test.awaitUi("Open $title in $language", onPending = ::dismissFirstRunHint) {
            val control = button() ?: return@awaitUi false
            control.isShown && control.isLaidOut && control.text.toString() == target &&
                (!afterSwitch || control.isFocused)
        }
        test.onMainChecked("Check localized menu, background and guest settings") {
            val views = focusedWindowViews()
            val control = checkNotNull(button())
            val bounds = Rect()
            check(control.getGlobalVisibleRect(bounds))
            check(bounds.width() >= control.dp(48) && bounds.height() >= control.dp(48))
            check(control.contentDescription.toString() == if (chinese) "切换界面语言到 English" else "Switch interface language to 中文")
            check(views.filterIsInstance<TextView>().any { it.isAccessibilityHeading && it.text.toString() == title })
            check(views.any { it.isClickable && it.contentDescription?.startsWith(display) == true })
            check(views.any { it.contentDescription == if (chinese) "关于 Lunet" else "About Lunet" })
            check(views.any { it.contentDescription == if (chinese) "关闭" else "Close" })
            val all = WindowInspector.getGlobalWindowViews().filter(View::isShown).flatMap(::descendants)
            check(all.single { it.tag == "tab-epic" }.isSelected)
            check(all.single { it.tag == "open-settings" }.contentDescription == title)
            check(uiLocale.language == language.locale.language)
            check(GuestLanguage.systemLocale(context) == system && GuestLanguage.locale(context) == guest)
            check(GuestLanguage.stored(context) == override)
            if (afterSwitch && Build.VERSION.SDK_INT >= 33) {
                check(context.getSystemService(LocaleManager::class.java).applicationLocales[0] == language.locale)
            } else if (afterSwitch) check(store.read() == language)
        }
    }
    val flags = automation.serviceInfo.flags
    try {
        automation.serviceInfo = automation.serviceInfo.apply {
            this.flags = flags or AccessibilityServiceInfo.FLAG_REPORT_VIEW_IDS
        }
        test.onMainChecked("Open settings from Epic") {
            val home = lunetViews(activity)
            check(home.single { it.tag == "tab-epic" }.performClick())
            check(home.single { it.tag == "open-settings" }.performClick())
        }
        checkMenu(original, afterSwitch = false)
        test.onMainChecked("Focus interface language") { check(checkNotNull(button()).requestFocusFromTouch()) }
        test.sendKeyDownUpSync(KeyEvent.KEYCODE_DPAD_CENTER)
        checkMenu(original.other, afterSwitch = true)
        test.sendKeyDownUpSync(KeyEvent.KEYCODE_DPAD_CENTER)
        checkMenu(original, afterSwitch = true)
        test.sendKeyDownUpSync(KeyEvent.KEYCODE_BACK)
        test.awaitUi("Return to the original Epic tab") {
            focusedWindowViews().any { it.tag == "tab-epic" && it.isSelected }
        }
    } finally {
        restore()
        automation.serviceInfo = automation.serviceInfo.apply { this.flags = flags }
    }
    verifyLegacyLanguageFile(File(context.cacheDir, "ui-language-" + UUID.randomUUID()))
    return "Both languages, settings focus and navigation, guest isolation and language storage passed"
}

private fun verifyLegacyLanguageFile(directory: File) {
    check(directory.mkdir())
    val store = UiLanguageStore(directory)
    try {
        check(store.read() == null)
        for (language in AppLanguage.entries) {
            check(store.save(language))
            check(UiLanguageStore(directory).read() == language)
        }
        File(directory, "ui-language").writeText("invalid")
        check(store.read() == null)
    } finally {
        store.clear()
        check(directory.delete())
    }
}
