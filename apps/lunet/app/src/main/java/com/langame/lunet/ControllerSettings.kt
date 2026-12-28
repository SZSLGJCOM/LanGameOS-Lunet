package com.langame.lunet

import android.app.Activity
import android.app.Dialog
import android.content.res.ColorStateList
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.Window
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.SeekBar
import android.widget.Switch
import kotlin.math.roundToInt

/** The preview uses the production input views with a local sink; it never sends input to a host. */
internal fun showControllerSettings(activity: Activity, onChanged: () -> Unit = {}) {
    val preferences = ControllerPreferences(activity)
    var configuration = preferences.read()
    val dialog = Dialog(activity)
    dialog.requestWindowFeature(Window.FEATURE_NO_TITLE)
    val shell = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(dp(20), dp(8), dp(20), dp(12))
        setBackgroundColor(LunetStyle.background)
    }
    shell.addView(LinearLayout(activity).apply {
        gravity = Gravity.CENTER_VERTICAL
        val tool = dp(LunetStyle.TOOL_DP)
        addView(LunetStyle.text(activity, HomeUiText.virtualController, 20f), LinearLayout.LayoutParams(0, -2, 1f))
        addView(LunetStyle.pageAction(activity, R.drawable.ic_arcade_expand, uiText(R.string.controls_try_full_screen)) {
            showControllerTrial(activity, configuration)
        }, LinearLayout.LayoutParams(-2, tool).apply { marginEnd = dp(6) })
        addView(LunetStyle.icon(activity, R.drawable.ic_close, uiText(R.string.controls_close_settings)) { dialog.dismiss() },
            LinearLayout.LayoutParams(tool, tool))
    })
    val preview = ControllerPreview(activity) { showControllerTrial(activity, configuration) }
    val controls = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
    val layoutButtons = mutableListOf<View>()
    lateinit var size: SeekBar
    lateinit var opacity: SeekBar
    lateinit var haptics: Switch
    lateinit var gyroSensitivity: SeekBar
    lateinit var gyroInvertY: Switch
    val gyroModeButtons = mutableListOf<View>()
    val gyroTargetButtons = mutableListOf<View>()
    fun update(next: ControllerConfiguration) {
        configuration = next; preferences.save(next)
        preview.configure(next)
        layoutButtons.forEachIndexed { index, button -> button.isSelected = ControllerLayout.entries[index] == next.layout }
        gyroModeButtons.forEachIndexed { index, button -> button.isSelected = GyroActivationMode.entries[index] == next.gyroMode }
        gyroTargetButtons.forEachIndexed { index, button -> button.isSelected = GyroOutputTarget.entries[index] == next.gyroTarget }
        onChanged()
    }
    controls.addView(LinearLayout(activity).apply {
        ControllerLayout.entries.forEach { layout ->
            val button = ControllerLayoutChoice(activity, layout) { update(configuration.copy(layout = layout)) }
            button.isSelected = configuration.layout == layout
            layoutButtons.add(button)
            addView(button, LinearLayout.LayoutParams(0, -2, 1f).apply {
                if (layout == ControllerLayout.STICK) marginEnd = dp(8)
            })
        }
    }, LinearLayout.LayoutParams(-1, -2).apply { bottomMargin = activity.dp(16) })
    val sizeLabel = uiText(R.string.controls_button_size)
    size = controllerSlider(activity, controls, sizeLabel, sizeLabel, 100, 130, configuration.sizePercent) {
        update(configuration.copy(sizePercent = it))
    }
    val opacityLabel = uiText(R.string.controls_opacity)
    opacity = controllerSlider(activity, controls, opacityLabel, opacityLabel, 35, 100, configuration.opacityPercent) {
        update(configuration.copy(opacityPercent = it))
    }
    fun controlSwitch() = Switch(activity).apply {
        val states = arrayOf(intArrayOf(android.R.attr.state_checked), intArrayOf())
        thumbTintList = ColorStateList(states, intArrayOf(LunetStyle.accentStrong, LunetStyle.muted))
        trackTintList = ColorStateList(states, intArrayOf(0xff737373.toInt(), LunetStyle.border))
    }
    haptics = controlSwitch().apply {
        text = uiText(R.string.controls_haptics); textSize = 14f; setTextColor(LunetStyle.secondary)
        minHeight = dp(48); isChecked = configuration.haptics
        setOnCheckedChangeListener { _, checked -> update(configuration.copy(haptics = checked)) }
    }
    controls.addView(haptics, LinearLayout.LayoutParams(-1, -2))
    controls.addView(LunetStyle.text(activity, uiText(R.string.controls_gyro_aim), 14f, LunetStyle.secondary),
        LinearLayout.LayoutParams(-1, -2).apply { topMargin = activity.dp(10); bottomMargin = activity.dp(6) })
    controls.addView(LinearLayout(activity).apply {
        GyroActivationMode.entries.forEachIndexed { index, mode ->
            val btn = LunetStyle.button(activity, mode.label) { update(configuration.copy(gyroMode = mode)) }.apply {
                textSize = 12f
                isSelected = configuration.gyroMode == mode
                setPadding(dp(4), dp(4), dp(4), dp(4))
            }
            gyroModeButtons.add(btn)
            addView(btn, LinearLayout.LayoutParams(0, -2, 1f).apply {
                if (index < GyroActivationMode.entries.size - 1) marginEnd = dp(6)
            })
        }
    }, LinearLayout.LayoutParams(-1, -2).apply { bottomMargin = activity.dp(8) })
    controls.addView(LinearLayout(activity).apply {
        GyroOutputTarget.entries.forEachIndexed { index, target ->
            val btn = LunetStyle.button(activity, target.label) { update(configuration.copy(gyroTarget = target)) }.apply {
                textSize = 12f
                isSelected = configuration.gyroTarget == target
                setPadding(dp(4), dp(4), dp(4), dp(4))
            }
            gyroTargetButtons.add(btn)
            addView(btn, LinearLayout.LayoutParams(0, -2, 1f).apply {
                if (index == 0) marginEnd = dp(6)
            })
        }
    }, LinearLayout.LayoutParams(-1, -2).apply { bottomMargin = activity.dp(6) })
    gyroSensitivity = controllerSlider(activity, controls, uiText(R.string.controls_sensitivity),
        uiText(R.string.controls_gyro_sensitivity), 25, 400, configuration.gyroSensitivityPercent) {
        update(configuration.copy(gyroSensitivityPercent = it))
    }
    gyroInvertY = controlSwitch().apply {
        text = uiText(R.string.controls_invert_y)
        contentDescription = uiText(R.string.controls_gyro_invert_y)
        textSize = 14f; setTextColor(LunetStyle.secondary)
        minHeight = dp(48); isChecked = configuration.gyroInvertY
        setOnCheckedChangeListener { _, checked -> update(configuration.copy(gyroInvertY = checked)) }
    }
    controls.addView(gyroInvertY, LinearLayout.LayoutParams(-1, -2))
    controls.addView(LunetStyle.button(activity, uiText(R.string.action_reset)) {
        val defaults = preferences.reset()
        update(defaults); size.progress = defaults.sizePercent - 100
        opacity.progress = defaults.opacityPercent - 35; haptics.isChecked = defaults.haptics
        gyroSensitivity.progress = defaults.gyroSensitivityPercent - 25
        gyroInvertY.isChecked = defaults.gyroInvertY
    }.apply {
        textSize = 13f; setTextColor(LunetStyle.secondary)
        background = LunetStyle.interactive(activity, Color.TRANSPARENT, 10, borderColor = Color.TRANSPARENT)
    }, LinearLayout.LayoutParams(-1, -2).apply { topMargin = activity.dp(8) })
    val body = LinearLayout(activity).apply {
        // The production layout owns the main visual field; only the compact settings rail scrolls.
        orientation = LinearLayout.HORIZONTAL
        addView(preview, LinearLayout.LayoutParams(0, -1, 0.62f).apply { marginEnd = dp(24) })
        addView(ScrollView(activity).apply {
            isVerticalScrollBarEnabled = false; isVerticalFadingEdgeEnabled = true; setFadingEdgeLength(dp(16))
            clipToPadding = false
            addView(controls)
        }, LinearLayout.LayoutParams(0, -1, 0.38f))
    }
    shell.addView(body, LinearLayout.LayoutParams(-1, 0, 1f).apply { topMargin = activity.dp(12) })
    applyControllerSafeArea(shell, 20, 8, 20, 12)
    preview.configure(configuration)
    dialog.setContentView(shell)
    dialog.setOnDismissListener { preview.cancel() }
    dialog.show()
    dialog.window?.apply {
        setBackgroundDrawableResource(android.R.color.transparent)
        setLayout(-1, -1)
    }
    makeControllerDialogImmersive(dialog)
}

private fun controllerSlider(activity: Activity, parent: LinearLayout, label: String, accessibleLabel: String, min: Int, max: Int,
    initial: Int, changed: (Int) -> Unit): SeekBar {
    val value = LunetStyle.text(activity, "$initial%", 14f).apply { fontFeatureSettings = "tnum" }
    parent.addView(LinearLayout(activity).apply {
        gravity = Gravity.CENTER_VERTICAL
        addView(LunetStyle.text(activity, label, 14f, LunetStyle.secondary), LinearLayout.LayoutParams(0, -2, 1f))
        addView(value, LinearLayout.LayoutParams(-2, -2).apply { marginStart = dp(8) })
    })
    return LunetStyle.slider(activity).apply {
        this.max = max - min; progress = initial - min
        contentDescription = accessibleLabel
        setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
            override fun onProgressChanged(seekBar: SeekBar, progress: Int, fromUser: Boolean) {
                value.text = "${progress + min}%"
                if (fromUser) changed(progress + min)
            }
            override fun onStartTrackingTouch(seekBar: SeekBar) = Unit
            override fun onStopTrackingTouch(seekBar: SeekBar) = Unit
        })
        parent.addView(this, LinearLayout.LayoutParams(-1, activity.dp(48)))
    }
}

private class ControllerLayoutChoice(activity: Activity, layout: ControllerLayout, chosen: () -> Unit) : LinearLayout(activity) {
    init {
        orientation = VERTICAL; gravity = Gravity.CENTER
        minimumHeight = dp(76); minimumWidth = dp(48)
        setPadding(dp(8), dp(8), dp(8), dp(8))
        contentDescription = layout.label
        isClickable = true; isFocusable = true
        background = LunetStyle.controlSurface(activity, radius = 16)
        LunetStyle.pressFeedback(this)
        addView(ControllerLayoutDiagram(activity, layout), LayoutParams(dp(60), dp(28)))
        val caption = if (layout == ControllerLayout.STICK) R.string.controls_stick else R.string.controls_dpad
        addView(LunetStyle.text(activity, uiText(caption), 12f).apply {
            setTextColor(LunetStyle.controlInk)
            gravity = Gravity.CENTER
            importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        }, LayoutParams(-2, -2).apply { topMargin = dp(8) })
        setOnClickListener { chosen() }
    }

    override fun getAccessibilityClassName(): CharSequence = "android.widget.Button"
}

/** A positional diagram explains which control sits under the left thumb without explanatory copy. */
private class ControllerLayoutDiagram(activity: Activity, private val layout: ControllerLayout) : View(activity) {
    private val ink = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = LunetStyle.foreground; strokeWidth = dp(2).toFloat(); strokeCap = Paint.Cap.ROUND
    }

    init { importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        ink.color = if (isSelected) LunetStyle.onAccent else LunetStyle.foreground
        val outsideX = width * 0.25f; val outsideY = height * 0.3f
        val insideX = width * 0.75f; val insideY = height * 0.7f
        val stickX = if (layout == ControllerLayout.STICK) outsideX else insideX
        val stickY = if (layout == ControllerLayout.STICK) outsideY else insideY
        val directionX = if (layout == ControllerLayout.STICK) insideX else outsideX
        val directionY = if (layout == ControllerLayout.STICK) insideY else outsideY
        val radius = dp(5).toFloat()
        ink.style = Paint.Style.STROKE
        canvas.drawCircle(stickX, stickY, radius, ink)
        ink.style = Paint.Style.FILL
        canvas.drawCircle(stickX, stickY, dp(1).toFloat(), ink)
        canvas.drawLine(directionX - radius, directionY, directionX + radius, directionY, ink)
        canvas.drawLine(directionX, directionY - radius, directionX, directionY + radius, ink)
    }
}

/** A scaled visual overview; its single accessible action opens touch targets at their actual size. */
private class ControllerPreview(activity: Activity, opened: () -> Unit) : FrameLayout(activity) {
    private val controls = GamepadControls(activity, object : GamepadActions {
        override fun button(index: Int, pressed: Boolean) = Unit
        override fun axis(index: Int, value: Int) = Unit
        override fun releaseAll() = Unit
    }).apply {
        setPadding(dp(20), 0, dp(20), dp(16))
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
        pivotX = 0f; pivotY = 0f
    }

    init {
        addView(controls)
        contentDescription = uiText(R.string.controls_open_test)
        isFocusable = true; isClickable = true
        setOnClickListener { opened() }
        background = LunetStyle.interactive(activity, Color.TRANSPARENT, 0, borderColor = Color.TRANSPARENT)
    }

    fun configure(configuration: ControllerConfiguration) = controls.applyConfiguration(configuration)
    fun cancel() = controls.cancel()
    override fun onInterceptTouchEvent(event: MotionEvent): Boolean = true
    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val width = MeasureSpec.getSize(widthMeasureSpec)
        val canonicalWidth = dp(720); val canonicalHeight = dp(380)
        val naturalHeight = (canonicalHeight * width / canonicalWidth.toFloat()).roundToInt()
        val height = when (MeasureSpec.getMode(heightMeasureSpec)) {
            MeasureSpec.EXACTLY -> MeasureSpec.getSize(heightMeasureSpec)
            MeasureSpec.AT_MOST -> minOf(naturalHeight, MeasureSpec.getSize(heightMeasureSpec))
            else -> naturalHeight
        }
        val scale = minOf(width / canonicalWidth.toFloat(), height / canonicalHeight.toFloat())
        controls.measure(MeasureSpec.makeMeasureSpec(canonicalWidth, MeasureSpec.EXACTLY),
            MeasureSpec.makeMeasureSpec(canonicalHeight, MeasureSpec.EXACTLY))
        controls.scaleX = scale; controls.scaleY = scale
        setMeasuredDimension(width, height)
    }
    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        controls.layout(0, 0, controls.measuredWidth, controls.measuredHeight)
        controls.translationX = (width - controls.measuredWidth * controls.scaleX) / 2f
        controls.translationY = (height - controls.measuredHeight * controls.scaleY) / 2f
    }
}

private fun showControllerTrial(activity: Activity, configuration: ControllerConfiguration) {
    val dialog = Dialog(activity)
    dialog.requestWindowFeature(Window.FEATURE_NO_TITLE)
    val prompt = uiText(R.string.controls_test_prompt)
    val feedback = LunetStyle.text(activity, prompt, 13f, LunetStyle.secondary)
    val pressedButtons = mutableSetOf<Int>()
    val axes = IntArray(6)
    val labels = listOf("A", "B", "X", "Y", "LB", "RB", "Select", "Start", "L3", "R3", "↑", "↓", "←", "→")
    fun renderFeedback() {
        val active = pressedButtons.map { labels[it] } + axes.indices.mapNotNull { index ->
            val value = axes[index]
            if (value == 0) null else "${listOf("LX", "LY", "RX", "RY", "LT", "RT")[index]} ${value * 100 / 32767}%"
        }
        feedback.text = active.joinToString("  ").ifEmpty { prompt }
    }
    val gamepad = GamepadControls(activity, object : GamepadActions {
        override fun button(index: Int, pressed: Boolean) {
            if (pressed) pressedButtons.add(index) else pressedButtons.remove(index)
            renderFeedback()
        }
        override fun axis(index: Int, value: Int) { axes[index] = value; renderFeedback() }
        override fun releaseAll() { pressedButtons.clear(); axes.fill(0); renderFeedback() }
    }).apply { setPadding(dp(24), dp(12), dp(24), dp(16)); applyConfiguration(configuration) }
    val stage = FrameLayout(activity).apply {
        setBackgroundColor(LunetStyle.panel)
        addView(gamepad, FrameLayout.LayoutParams(-1, -1))
        addView(LinearLayout(activity).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(dp(24), dp(8), dp(24), 0)
            val tool = dp(LunetStyle.TOOL_DP)
            addView(LunetStyle.icon(activity, R.drawable.ic_back, uiText(R.string.controls_back_to_settings)) { dialog.dismiss() },
                LinearLayout.LayoutParams(tool, tool).apply { marginEnd = dp(6) })
            addView(feedback, LinearLayout.LayoutParams(0, -2, 1f))
        }, FrameLayout.LayoutParams(-1, -2, Gravity.TOP))
    }
    applyControllerSafeArea(stage, 0, 0, 0, 0)
    dialog.setContentView(stage)
    dialog.setOnDismissListener { gamepad.cancel() }
    dialog.show()
    dialog.window?.apply { setBackgroundDrawableResource(android.R.color.transparent); setLayout(-1, -1) }
    makeControllerDialogImmersive(dialog)
}

internal fun makeControllerDialogImmersive(dialog: Dialog) {
    val window = dialog.window ?: return
    window.layoutBehindSystemBars()
    window.hideLunetSystemBars()
    window.decorView.requestApplyInsets()
}

private fun applyControllerSafeArea(view: View, left: Int, top: Int, right: Int, bottom: Int) {
    view.setOnApplyWindowInsetsListener { target, insets ->
        val safe = insets.safeWindowInsets(includeIme = true)
        target.setPadding(target.dp(left) + safe.left, target.dp(top) + safe.top,
            target.dp(right) + safe.right, target.dp(bottom) + safe.bottom)
        insets
    }
    view.requestApplyInsets()
}
