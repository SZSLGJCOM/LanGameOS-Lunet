package com.langame.lunet

import android.app.Activity
import android.app.Dialog
import android.view.Gravity
import android.widget.LinearLayout
import android.widget.TextView

/** Apply choices in place, keeping the current game and gamepad focus while the sheet is open. */
internal fun showHudSettings(
    activity: Activity,
    initial: HudSettings,
    onChange: (HudSettings) -> Unit,
    onDiagnostics: () -> Unit,
    streaming: Boolean = false,
): Dialog {
    val sheet = LunetSheet(activity, HomeUiText.hudMenu, compact = true)
    var settings = initial
    val refresh = mutableListOf<() -> Unit>()
    var initialFocus: TextView? = null
    val summary = LunetStyle.text(activity, "", 13f, LunetStyle.secondary).apply {
        setPadding(dp(10), dp(6), dp(10), dp(4))
    }
    fun choices(
        labels: List<String>,
        selected: (Int) -> Boolean,
        heading: String? = null,
        change: (Int) -> HudSettings,
    ) {
        val row = LinearLayout(activity).apply { gravity = Gravity.CENTER_VERTICAL }
        if (heading != null) {
            val title = LunetStyle.text(activity, heading, 13f, LunetStyle.secondary).apply {
                setPadding(dp(10), 0, 0, 0)
            }
            row.addView(title, LinearLayout.LayoutParams(0, -2, 4f - labels.size))
        }
        labels.forEachIndexed { i, caption ->
            val option = LunetStyle.button(activity, caption) {
                settings = change(i)
                onChange(settings)
                refresh.forEach { it() }
            }.apply {
                LunetStyle.compactButton(this)
                setSingleLine(false)
                maxLines = 2
                setPadding(dp(2), dp(4), dp(2), dp(4))
            }
            if (initialFocus == null && selected(i)) initialFocus = option
            refresh += { option.isSelected = selected(i) }
            row.addView(option, LinearLayout.LayoutParams(0, -2, 1f).apply {
                val margin = activity.dp(3)
                setMargins(margin, 0, margin, 0)
            })
        }
        sheet.view(row)
    }

    val modes = HudMode.entries
    choices(modes.map { it.label }, { settings.mode == modes[it] }) { settings.copy(mode = modes[it]) }
    refresh += {
        summary.text = if (!streaming) SessionHudFormat.menuDescription(settings.mode) else when (settings.mode) {
            HudMode.Off -> uiText(R.string.hud_stream_off)
            HudMode.Minimal -> uiText(R.string.hud_stream_minimal)
            HudMode.Standard -> uiText(R.string.hud_stream_standard)
            HudMode.Pro -> uiText(R.string.hud_stream_pro)
        }
    }
    sheet.view(summary)
    choices(listOf(uiText(R.string.hud_top), uiText(R.string.hud_bottom)),
        { settings.bottom == (it == 1) }, uiText(R.string.hud_position)) { settings.copy(bottom = it == 1) }
    val sizes = listOf(90, 100, 120)
    choices(listOf(uiText(R.string.hud_small), uiText(R.string.controls_default), uiText(R.string.hud_large)),
        { settings.size == sizes[it] }, uiText(R.string.hud_font_size)) { settings.copy(size = sizes[it]) }
    val opacity = listOf(60, 80, 95)
    choices(opacity.map { "$it%" }, { settings.opacity == opacity[it] }, uiText(R.string.controls_opacity)) { settings.copy(opacity = opacity[it]) }
    sheet.section(uiText(R.string.hud_metrics))
    for (metrics in HudMetric.entries.filter { it.streaming == streaming }.chunked(4)) {
        choices(metrics.map { it.label }, { metrics[it] !in settings.hidden }) {
            val item = metrics[it]
            val hidden = settings.hidden
            settings.copy(hidden = if (item in hidden) hidden - item else hidden + item)
        }
    }
    if (streaming) {
        sheet.text(uiText(R.string.hud_stream_hint))
        sheet.action(uiText(R.string.stream_playback_details), icon = R.drawable.ic_info, action = onDiagnostics)
    } else {
        sheet.text(uiText(R.string.hud_gpu_hint))
        sheet.action(uiText(R.string.hud_performance_details), icon = R.drawable.ic_info, action = onDiagnostics)
    }
    refresh.forEach { it() }
    return sheet.show().also {
        // Default to the current mode, not the diagnostic action below the scroll fold.
        initialFocus?.requestFocus()
    }
}
