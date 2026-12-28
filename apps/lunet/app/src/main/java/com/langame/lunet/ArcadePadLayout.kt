package com.langame.lunet

import android.app.Activity
import android.app.Dialog
import android.content.Context
import android.graphics.Color
import android.graphics.Typeface
import android.util.TypedValue
import android.view.Gravity
import android.view.Window
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams as Row
import android.widget.ScrollView
import android.widget.SeekBar

/** Arcade overrides follow the shared controller defaults until the player changes a value. */
internal data class ArcadePadLayout(val sizePercent: Int, val opacityPercent: Int, val position: Int = 50) {
    fun save(context: Context, defaults: ArcadePadLayout) {
        val editor = preferences(context).edit()
        fun put(key: String, value: Int, default: Int) {
            if (value == default) editor.remove(key) else editor.putInt(key, value)
        }
        put("size", sizePercent, defaults.sizePercent)
        put("opacity", opacityPercent, defaults.opacityPercent)
        put("position", position, defaults.position)
        editor.apply()
    }

    companion object {
        private fun preferences(context: Context) = context.getSharedPreferences("arcade-pad", Context.MODE_PRIVATE)

        fun read(context: Context, defaults: ControllerConfiguration): ArcadePadLayout {
            val values = preferences(context)
            return ArcadePadLayout(
                values.getInt("size", defaults.sizePercent).coerceIn(100, 130),
                values.getInt("opacity", defaults.opacityPercent).coerceIn(35, 100),
                values.getInt("position", 50).coerceIn(0, 100),
            )
        }
    }
}

/** A local, full-size pad sits over the pause menu, which continues to own the paused session. */
internal fun showArcadePadLayout(activity: Activity, pad: ArcadePad): Dialog {
    val preview = pad.newPreview()
    var chordEditor: Dialog? = null
    val dialog = object : Dialog(activity) {
        override fun onStop() {
            chordEditor?.dismiss()
            chordEditor = null
            preview.releaseTouch()
            super.onStop()
        }
    }
    dialog.requestWindowFeature(Window.FEATURE_NO_TITLE)
    fun label(id: Int) = activity.getString(id)
    val controls = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(dp(14), dp(4), dp(14), dp(12))
    }
    controls.addView(LinearLayout(activity).apply {
        gravity = Gravity.CENTER_VERTICAL
        addView(LunetStyle.text(activity, label(R.string.arcade_player_layout), 17f).apply {
            isAccessibilityHeading = true
            typeface = Typeface.create(Typeface.DEFAULT, 670, false)
        }, Row(0, -2, 1f))
        addView(LunetStyle.icon(activity, R.drawable.ic_close, label(R.string.arcade_player_cancel), dialog::dismiss).apply {
            tag = "arcade-layout-cancel"
        }, Row(dp(48), dp(48)))
    }, Row(-1, -2))

    val configure = LunetStyle.compactButton(LunetStyle.styleButton(Button(activity))).apply {
        tag = "arcade-layout-chord"
        isFocusableInTouchMode = false
        setAutoSizeTextTypeUniformWithConfiguration(11, 14, 1, TypedValue.COMPLEX_UNIT_SP)
    }
    fun updateChord(next: ActionChord) {
        preview.applyChord(next)
        val label = next.label(preview.chordChoices)
        configure.text = uiText(R.string.arcade_ui_chord_label, label)
        configure.contentDescription = uiText(R.string.arcade_ui_chord_description, label, uiText(if (next.rolling) R.string.arcade_ui_enabled else R.string.arcade_ui_disabled))
    }
    if (preview.chordChoices.size >= 2) {
        updateChord(preview.chord)
        configure.setOnClickListener {
            if (chordEditor?.isShowing != true) {
                chordEditor = showActionChordSheet(activity, preview.chordChoices, preview.chord, ::updateChord)
            }
        }
        controls.addView(configure, Row(-1, activity.dp(48)))
    }

    fun slider(tagName: String, caption: Int, range: IntRange, initial: Int,
        update: (ArcadePadLayout, Int) -> ArcadePadLayout): SeekBar {
        val value = LunetStyle.text(activity, "", 13f, LunetStyle.accent).apply { fontFeatureSettings = "tnum" }
        fun describe(n: Int) = when {
            caption != R.string.arcade_player_height -> "$n%"
            n < 50 -> label(R.string.arcade_player_higher)
            n > 50 -> label(R.string.arcade_player_lower)
            else -> label(R.string.arcade_player_center)
        }
        value.text = describe(initial)
        controls.addView(LinearLayout(activity).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(LunetStyle.text(activity, label(caption), 13f, LunetStyle.secondary), Row(0, -2, 1f))
            addView(value, Row(-2, -2))
        }, Row(-1, -2))
        val slider = LunetStyle.slider(activity).apply {
            tag = tagName
            min = range.first
            max = range.last
            progress = initial
            contentDescription = label(caption)
            setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
                override fun onProgressChanged(seekBar: SeekBar, progress: Int, fromUser: Boolean) {
                    value.text = describe(progress)
                    preview.applyLayout(update(preview.touchLayout, progress))
                }
                override fun onStartTrackingTouch(seekBar: SeekBar) = Unit
                override fun onStopTrackingTouch(seekBar: SeekBar) = Unit
            })
        }
        controls.addView(slider, Row(-1, activity.dp(48)))
        return slider
    }

    val size = slider("arcade-layout-size", R.string.arcade_player_size, 100..130, pad.touchLayout.sizePercent) {
        current, n -> current.copy(sizePercent = n)
    }.apply { isFocusedByDefault = true }
    val opacity = slider("arcade-layout-opacity", R.string.arcade_player_opacity, 35..100, pad.touchLayout.opacityPercent) {
        current, n -> current.copy(opacityPercent = n)
    }
    val position = slider("arcade-layout-height", R.string.arcade_player_height, 0..100, pad.touchLayout.position) {
        current, n -> current.copy(position = n)
    }
    controls.addView(LinearLayout(activity).apply {
        isBaselineAligned = false
        addView(LunetStyle.compactButton(LunetStyle.button(activity, label(R.string.arcade_player_reset)) {
            size.progress = pad.defaultLayout.sizePercent
            opacity.progress = pad.defaultLayout.opacityPercent
            position.progress = pad.defaultLayout.position
            updateChord(ActionChord())
        }).apply {
            tag = "arcade-layout-reset"
            isFocusableInTouchMode = false
            textSize = 13f
            setPadding(dp(4), 0, dp(4), 0)
        }, Row(0, -2, 1.2f).apply { marginEnd = dp(8) })
        addView(LunetStyle.compactButton(LunetStyle.button(activity, label(R.string.arcade_player_apply)) {
            val next = preview.touchLayout
            next.save(pad.context, pad.defaultLayout)
            pad.applyLayout(next)
            pad.applyChord(preview.chord)
            dialog.dismiss()
        }, primary = true).apply {
            tag = "arcade-layout-apply"
            isFocusableInTouchMode = false
            setPadding(dp(4), 0, dp(4), 0)
        }, Row(0, -2, 1f))
    }, Row(-1, -2))

    val panel = ScrollView(activity).apply {
        background = LunetStyle.shape(activity, LunetStyle.panel, 18, Color.TRANSPARENT)
        addView(controls)
    }
    val stage = FrameLayout(activity).apply {
        setBackgroundColor(LunetStyle.background)
        addView(preview, FrameLayout.LayoutParams(-1, -1))
        // ArcadePad reserves the middle third of the viewport. Keep the sliders stationary as
        // either hand grows so a drag never moves the widget out from under the finger.
        val panelWidth = minOf(dp(312), resources.displayMetrics.widthPixels / 3 - dp(8))
        addView(panel, FrameLayout.LayoutParams(panelWidth, -2, Gravity.CENTER).apply {
            topMargin = dp(8)
            bottomMargin = dp(8)
        })
        panel.translationX = (pad.paddingLeft - pad.paddingRight) / 2f
    }
    dialog.setContentView(stage)
    dialog.setOnKeyListener { _, _, event ->
        if (GamepadUi.isBack(event)) { dialog.dismiss(); true }
        else GamepadUi.dispatchConfirm(stage, event)
    }
    dialog.window?.apply {
        setBackgroundDrawableResource(android.R.color.transparent)
        setLayout(-1, -1)
    }
    dialog.show()
    makeControllerDialogImmersive(dialog)
    return dialog
}
