package com.langame.lunet

import android.graphics.Typeface
import android.os.Bundle
import android.view.Gravity
import android.widget.Button
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams as Row
import android.widget.ScrollView

/** Reads the notices packaged under assets/licenses without a network connection. */
class LicensesActivity : LunetActivity() {
    private var selected: Button? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val wide = resources.configuration.screenWidthDp >= 560
        val page = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL; fitsSystemWindows = true }
        val header = LinearLayout(this).apply {
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(12), dp(6), dp(16), dp(6))
        }
        header.addView(LunetStyle.icon(this, R.drawable.ic_back, uiText(R.string.files_back_settings)) { finish() },
            Row(dp(LunetStyle.TOOL_DP), dp(LunetStyle.TOOL_DP)))
        header.addView(LunetStyle.text(this, HomeUiText.openSourceLicenses, 21f).apply {
            isAccessibilityHeading = true
        }, Row(0, -2, 1f).apply { marginStart = dp(10) })
        page.addView(header, Row(-1, -2))
        val panes = LinearLayout(this).apply {
            orientation = if (wide) LinearLayout.HORIZONTAL else LinearLayout.VERTICAL
            setPadding(dp(16), 0, dp(16), dp(12))
        }
        val directory = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        val list = ScrollView(this).apply { addView(directory) }
        val body = LunetStyle.text(this, "", 13f, LunetStyle.secondary).apply {
            typeface = Typeface.MONOSPACE
            setTextIsSelectable(true)
            setLineSpacing(dp(3).toFloat(), 1f)
            setPadding(dp(16), dp(14), dp(16), dp(14))
        }
        val document = ScrollView(this).apply {
            background = LunetStyle.shape(context, LunetStyle.glass, 18, LunetStyle.glassBorder)
            addView(body)
        }
        panes.addView(list, if (wide) Row(dp(254), -1) else Row(-1, 0, 0.36f))
        panes.addView(document, if (wide) Row(0, -1, 1f).apply { marginStart = dp(14) }
            else Row(-1, 0, 0.64f).apply { topMargin = dp(10) })
        page.addView(panes, Row(-1, 0, 1f))
        setContentView(page)
        val names = assets.list(DIR).orEmpty().sorted()
        val initial = savedInstanceState?.getString("file")?.takeIf { it in names }
            ?: names.firstOrNull { it == "README.md" } ?: names.firstOrNull()
        fun select(button: Button) {
            selected?.isSelected = false
            selected = button
            button.isSelected = true
            body.text = readNotice(button.text.toString())
            document.scrollTo(0, 0)
        }
        if (initial == null) body.text = uiText(R.string.files_no_licenses)
        for (name in names) {
            lateinit var button: Button
            button = LunetStyle.button(this, name) { select(button) }.apply {
                textSize = 13f
                gravity = Gravity.START or Gravity.CENTER_VERTICAL
            }
            directory.addView(button, Row(-1, -2).apply { bottomMargin = dp(6) })
            if (name == initial) select(button)
        }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putString("file", selected?.text?.toString())
    }

    private fun readNotice(name: String) = try {
        assets.open("$DIR/$name").bufferedReader().use { it.readText() }
    } catch (e: java.io.IOException) {
        uiText(R.string.files_license_error, name, e.message)
    }

    private companion object {
        const val DIR = "licenses"
    }
}
