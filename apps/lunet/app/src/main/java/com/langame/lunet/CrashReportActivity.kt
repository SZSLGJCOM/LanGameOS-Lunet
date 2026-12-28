package com.langame.lunet

import android.app.Activity
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Intent
import android.graphics.Typeface
import android.os.Build
import android.os.Bundle
import android.os.PersistableBundle
import android.util.Log
import android.view.Gravity
import android.view.View
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import java.io.File

/** Displays a locally recorded exit in the isolated crash process. */
class CrashReportActivity : LunetActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        showReport()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        showReport()
    }

    private fun showReport() {
        val report = loadReport() ?: run {
            finish()
            return
        }
        CrashReportStore.acknowledge(this, report.timestampMs)

        setContentView(crashReportView(report, ::returnHome, { copyReport(report) }, ::finish))
    }

    private fun loadReport(): CrashReportData? {
        intent.getStringExtra(EXTRA_REPORT_JSON)?.let { raw ->
            CrashReportData.fromJsonString(raw)?.let { return it }
        }
        intent.getStringExtra(EXTRA_REPORT_PATH)?.let { path ->
            runCatching { File(path).takeIf { it.isFile }?.readText(Charsets.UTF_8) }
                .getOrNull()
                ?.let(CrashReportData::fromJsonString)
                ?.let { return it }
        }
        return CrashReportStore.readPending(this)
    }

    private fun copyReport(report: CrashReportData) {
        val clipboard = getSystemService(ClipboardManager::class.java)
        if (clipboard == null) {
            Toast.makeText(this, uiText(R.string.files_clipboard), Toast.LENGTH_SHORT).show()
            return
        }
        val clip = ClipData.newPlainText("Lunet", report.formattedForClipboard())
        if (Build.VERSION.SDK_INT >= 33) {
            clip.description.extras = PersistableBundle().apply { putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true) }
        }
        try {
            clipboard.setPrimaryClip(clip)
        } catch (e: RuntimeException) {
            Log.w("CrashReport", "Cannot copy report", e)
            Toast.makeText(this, uiText(R.string.files_copy_failed), Toast.LENGTH_SHORT).show()
            return
        }
        if (Build.VERSION.SDK_INT < 33) Toast.makeText(this, uiText(R.string.files_copied), Toast.LENGTH_SHORT).show()
    }

    private fun returnHome() {
        startActivity(
            Intent(this, MainActivity::class.java).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
            },
        )
        finish()
    }

    companion object {
        const val EXTRA_REPORT_JSON = "com.langame.lunet.extra.CRASH_REPORT_JSON"
        const val EXTRA_REPORT_PATH = "com.langame.lunet.extra.CRASH_REPORT_PATH"
    }
}

internal fun Activity.crashReportView(
    report: CrashReportData,
    onHome: () -> Unit,
    onCopy: () -> Unit,
    onClose: () -> Unit,
): View {
    // Android's recorded reason wins over incidental matches in earlier guest logs.
    val (title, guidance) = when (report.kind) {
        CrashReportStore.KIND_LOW_MEMORY ->
            uiText(R.string.files_low_title) to uiText(R.string.files_low_help)
        CrashReportStore.KIND_EXCESSIVE_RESOURCE ->
            uiText(R.string.files_closed_title) to uiText(R.string.files_closed_help)
        CrashReportStore.KIND_ANR ->
            uiText(R.string.files_anr_title) to uiText(R.string.files_anr_help)
        CrashReportStore.KIND_RUNTIME_EXCEPTION ->
            uiText(R.string.files_game_closed) to uiText(R.string.files_game_help)
        else ->
            uiText(R.string.files_app_closed) to uiText(R.string.files_app_help)
    }
    val panel = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        gravity = Gravity.CENTER_VERTICAL
        val side = dp((resources.configuration.screenWidthDp / 12).coerceIn(20, 72))
        setPadding(side, dp(24), side, dp(24))
    }
    panel.addView(LanGameBrand(this))
    panel.addView(LunetStyle.text(this, title, 28f).apply {
        isAccessibilityHeading = true
        typeface = Typeface.create(Typeface.DEFAULT, 650, false)
        setPadding(0, dp(20), 0, dp(8))
    })
    panel.addView(LunetStyle.text(this, guidance, 16f, LunetStyle.secondary).apply {
        setLineSpacing(dp(4).toFloat(), 1f)
    })
    val log = TextView(this).apply {
        tag = "crash-details"
        visibility = View.GONE
        background = LunetStyle.shape(context)
        setTextColor(LunetStyle.foreground)
        setPadding(dp(16), dp(14), dp(16), dp(14))
        textSize = 13f
        typeface = Typeface.MONOSPACE
        setTextIsSelectable(true)
    }
    val home = LunetStyle.pageAction(this, R.drawable.ic_back, uiText(R.string.files_home), action = onHome).apply { tag = "crash-home" }
    val details = LunetStyle.icon(this, R.drawable.ic_info, uiText(R.string.session_details)) {}.apply {
        tag = "crash-toggle"
        setOnClickListener {
            val expand = log.visibility != View.VISIBLE
            if (expand && log.text.isEmpty()) {
                val raw = report.formattedForClipboard()
                val diagnosis = report.diagnosis()?.details()
                log.text = listOfNotNull(diagnosis, raw).joinToString("\n\n")
            }
            log.visibility = if (expand) View.VISIBLE else View.GONE
            isSelected = expand
            contentDescription = if (expand) uiText(R.string.files_hide_details) else uiText(R.string.session_details)
            tooltipText = contentDescription
        }
    }
    val copy = LunetStyle.icon(this, R.drawable.ic_copy, uiText(R.string.files_copy_report), onCopy).apply { tag = "crash-copy" }
    val close = LunetStyle.icon(this, R.drawable.ic_close, HomeUiText.close, onClose).apply { tag = "crash-close" }
    panel.addView(sessionActions(home, details, copy, close), LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(18) })
    panel.addView(log, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(16) })
    return ScrollView(this).apply {
        isFillViewport = true
        fitsSystemWindows = true
        setBackgroundColor(LunetStyle.background)
        addView(panel, -1, -2)
    }
}
