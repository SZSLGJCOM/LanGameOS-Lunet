package com.langame.lunet

import android.animation.AnimatorSet
import android.animation.ObjectAnimator
import android.animation.StateListAnimator
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.ClipDrawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.InsetDrawable
import android.graphics.drawable.LayerDrawable
import android.graphics.drawable.RippleDrawable
import android.graphics.drawable.StateListDrawable
import android.view.Gravity
import android.view.View
import android.view.inputmethod.EditorInfo
import android.widget.Button
import android.widget.EditText
import android.widget.ImageButton
import android.widget.SeekBar
import android.widget.TextView
import kotlin.math.roundToInt

/** Shared native UI tokens; decoded video never passes through the UI renderer. */
internal object LunetStyle {
    const val background = 0xff080808.toInt()
    const val panel = 0xff121212.toInt()
    const val foreground = 0xfff3f3f3.toInt()
    const val secondary = 0xffc8c8c8.toInt()
    const val muted = 0xffababab.toInt()
    const val border = 0xff383838.toInt()
    const val accent = 0xffe6e6e6.toInt()
    const val accentStrong = 0xfff5f5f5.toInt()
    const val accentSoft = 0x1fffffff
    const val onAccent = background
    const val success = 0xff69e5a5.toInt()
    const val warning = 0xfff4bd60.toInt()
    const val danger = 0xffff8895.toInt()
    const val glass = 0xdb080808.toInt()
    const val glassBorder = 0x38ffffff
    const val disabledAlpha = 0.5f
    const val TOOL_DP = 48
    const val PILL_RADIUS = TOOL_DP / 2
    private const val TOOL_INSET = 6
    const val TOOL_FACE_DP = TOOL_DP - 2 * TOOL_INSET
    private const val TOOL_RADIUS = TOOL_FACE_DP / 2

    /** When true, interactive controls accept focus in touch mode so a gamepad ring can appear. */
    var gamepadNavigation = false

    fun shape(context: Context, color: Int = panel, radius: Int = 16, stroke: Int = border) =
        GradientDrawable().apply {
            setColor(color); cornerRadius = context.dp(radius).toFloat()
            setStroke(context.dp(1), stroke)
        }

    fun progressDrawable(
        context: Context,
        fillColor: Int = accent,
        trackColor: Int = border,
        radiusDp: Int = 4,
    ): LayerDrawable {
        val r = context.dp(radiusDp).toFloat()
        val track = GradientDrawable().apply {
            setColor(trackColor)
            cornerRadius = r
        }
        val fill = ClipDrawable(
            GradientDrawable().apply {
                setColor(fillColor)
                cornerRadius = r
            },
            Gravity.START,
            ClipDrawable.HORIZONTAL,
        )
        return LayerDrawable(arrayOf(track, fill)).apply {
            setId(0, android.R.id.background)
            setId(1, android.R.id.progress)
        }
    }

    // A newly bound control has no ripple to fade out. Apply selection and activation
    // immediately, then let Android handle every transition after the first interaction.
    private class ControlRipple(color: Int, private val surface: StateListDrawable, mask: GradientDrawable) :
        RippleDrawable(ColorStateList.valueOf(color), surface, mask) {
        private var interacted = false

        override fun onStateChange(stateSet: IntArray): Boolean {
            if (!interacted) {
                interacted = stateSet.any {
                    it == android.R.attr.state_pressed || it == android.R.attr.state_focused || it == android.R.attr.state_hovered
                }
                if (!interacted) return surface.setState(stateSet)
            }
            return super.onStateChange(stateSet)
        }
    }

    fun interactive(context: Context, color: Int = panel, radius: Int = 16, selected: Boolean = false,
        borderColor: Int = border, selectable: Boolean = false): RippleDrawable {
        val states = StateListDrawable().apply {
            if (selectable) {
                addState(intArrayOf(android.R.attr.state_selected, android.R.attr.state_focused), focusedFill(context, radius))
                addState(intArrayOf(android.R.attr.state_selected), shape(context, accent, radius, Color.TRANSPARENT))
            }
            addState(intArrayOf(android.R.attr.state_focused), shape(context, color, radius).apply {
                setStroke(context.dp(2), if (Color.luminance(color) > 0.55f) background else accentStrong)
            })
            addState(intArrayOf(android.R.attr.state_activated), shape(context, border, radius, foreground))
            addState(intArrayOf(), shape(context, color, radius, if (selected) secondary else borderColor))
        }
        return ControlRipple(0x30ffffff, states, shape(context, Color.WHITE, radius))
    }

    fun text(context: Context, value: String, size: Float = 14f, color: Int = foreground) = TextView(context).apply {
        text = value; textSize = size; setTextColor(color)
        typeface = Typeface.create("sans-serif", Typeface.NORMAL)
        includeFontPadding = false
    }

    fun input(context: Context, hint: String) = EditText(context).apply {
        this.hint = hint
        setTextColor(LunetStyle.foreground)
        setHintTextColor(muted)
        textSize = 16f
        setSingleLine()
        imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_ACTION_DONE
        background = interactive(context, LunetStyle.background, 12)
        minHeight = dp(TOOL_DP)
        setPadding(dp(12), 0, dp(12), 0)
    }

    fun button(context: Context, label: String, action: () -> Unit) = styleButton(Button(context)).apply {
        text = label
        isFocusableInTouchMode = gamepadNavigation
        setOnClickListener { action() }
    }

    fun styleButton(button: Button) = button.apply {
        textSize = 14f; isAllCaps = false
        typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
        setTextColor(controlInk); background = controlSurface(context)
        minWidth = 0; minimumWidth = 0; minHeight = context.dp(TOOL_DP); minimumHeight = context.dp(TOOL_DP)
        setPadding(context.dp(16), context.dp(8), context.dp(16), context.dp(8))
        isFocusable = true
        pressFeedback(this, HomeMotion.BUTTON_PRESS_SCALE)
    }

    // Selection belongs to the control. Keyboard focus can move away without losing its fill.
    val controlInk = ColorStateList(
        arrayOf(intArrayOf(android.R.attr.state_selected), intArrayOf()), intArrayOf(onAccent, foreground))

    fun controlSurface(context: Context, radius: Int = PILL_RADIUS, fill: Int = glass) =
        interactive(context, fill, radius, borderColor = glassBorder, selectable = true)

    fun toolbar(context: Context) = shape(context, glass, PILL_RADIUS, glassBorder)

    /** Keep a 48dp hit area around the compact 36dp glyph surface. */
    fun iconSurface(context: Context, embedded: Boolean = false, fill: Int = glass) = InsetDrawable(
        if (embedded) interactive(context, Color.TRANSPARENT, TOOL_RADIUS, borderColor = Color.TRANSPARENT,
            selectable = true)
        else controlSurface(context, TOOL_RADIUS, fill), context.dp(TOOL_INSET))

    /** A labelled action on the same baseline and touch target as the circular tools. */
    fun pageAction(context: Context, resource: Int, label: String, showLabel: Boolean = true, action: () -> Unit): View {
        if (!showLabel) return icon(context, resource, label, action)
        return pageAction(button(context, label, action), resource)
    }

    fun pageAction(button: Button, resource: Int, primary: Boolean = true) =
        compactButton(glyph(button, resource, primary, size = 18), primary).apply {
            compoundDrawablePadding = dp(6)
            setPadding(dp(14), 0, dp(16), 0)
        }

    fun compactButton(button: Button, primary: Boolean = false) = button.apply {
        val inset = context.dp(TOOL_INSET)
        val surface = if (primary) primaryBackground(context, TOOL_RADIUS) else controlSurface(context, TOOL_RADIUS)
        background = InsetDrawable(surface, 0, inset, 0, inset)
        if (primary) setTextColor(onAccent) else setTextColor(controlInk)
        includeFontPadding = false
        setSingleLine()
        ellipsize = android.text.TextUtils.TruncateAt.END
        setPadding(dp(14), 0, dp(14), 0)
    }

    /** Keep native SeekBar dragging, key increments and accessibility, with a 48dp touch row. */
    fun slider(context: Context) = SeekBar(context).apply {
        fun track(color: Int) = GradientDrawable().apply {
            setColor(color)
            cornerRadius = context.dp(3).toFloat()
        }
        val filled = ClipDrawable(track(accent), Gravity.START, ClipDrawable.HORIZONTAL)
        progressDrawable = LayerDrawable(arrayOf(track(0xff525252.toInt()), filled)).apply {
            setId(0, android.R.id.background)
            setId(1, android.R.id.progress)
            for (i in 0..1) {
                setLayerHeight(i, context.dp(5))
                setLayerGravity(i, Gravity.CENTER_VERTICAL or Gravity.FILL_HORIZONTAL)
            }
        }
        fun dot(active: Boolean) = GradientDrawable().apply {
            shape = GradientDrawable.OVAL
            setSize(context.dp(22), context.dp(22))
            setColor(if (active) accent else LunetStyle.foreground)
            setStroke(context.dp(2), if (active) Color.WHITE else panel)
        }
        thumb = StateListDrawable().apply {
            addState(intArrayOf(android.R.attr.state_pressed), dot(true))
            addState(intArrayOf(android.R.attr.state_focused), dot(true))
            addState(intArrayOf(), dot(false))
        }
        thumbOffset = context.dp(11)
        splitTrack = false
        minimumHeight = context.dp(48)
        setPadding(context.dp(12), 0, context.dp(12), 0)
    }

    /** Filled main action. The inset keyline remains visible when parents clip their children. */
    fun primary(button: Button, radius: Int = PILL_RADIUS): Button = button.apply {
        setTextColor(onAccent)
        background = primaryBackground(context, radius)
    }

    private fun focusedFill(context: Context, radius: Int): LayerDrawable {
        val inset = context.dp(2)
        val keyline = GradientDrawable().apply {
            setColor(Color.TRANSPARENT)
            cornerRadius = (context.dp(radius) - inset).coerceAtLeast(0).toFloat()
            setStroke(context.dp(2), onAccent)
        }
        val surface = shape(context, accentStrong, radius, Color.TRANSPARENT)
        return LayerDrawable(arrayOf(surface, keyline)).apply { setLayerInset(1, inset, inset, inset, inset) }
    }

    private fun primaryBackground(context: Context, radius: Int): RippleDrawable {
        val states = StateListDrawable().apply {
            addState(intArrayOf(android.R.attr.state_focused), focusedFill(context, radius))
            addState(intArrayOf(), shape(context, accent, radius, Color.TRANSPARENT))
        }
        return ControlRipple(0x26000000, states, shape(context, Color.WHITE, radius))
    }

    /**
     * Pressed views shrink to [scale] and spring back ([HomeMotion.EASE]); replaces the platform
     * button's elevation lift, whose shadow is invisible on the dark pages. Follows the system
     * animator duration scale, so "animations off" means no motion.
     */
    fun pressFeedback(view: View, scale: Float = HomeMotion.PRESS_SCALE) {
        fun to(value: Float, ms: Long) = AnimatorSet().apply {
            playTogether(ObjectAnimator.ofFloat(view, View.SCALE_X, value), ObjectAnimator.ofFloat(view, View.SCALE_Y, value))
            duration = ms
            interpolator = HomeMotion.EASE.interpolator()
        }
        view.stateListAnimator = StateListAnimator().apply {
            addState(intArrayOf(android.R.attr.state_pressed, android.R.attr.state_enabled), to(scale, HomeMotion.FAST_MS))
            addState(intArrayOf(), to(1f, HomeMotion.BASE_MS))
        }
    }

    fun icon(context: Context, resource: Int, label: String, action: () -> Unit) =
        makeIcon(context, resource, label, false, action)

    fun toolbarIcon(context: Context, resource: Int, label: String, action: () -> Unit) =
        makeIcon(context, resource, label, true, action)

    private fun makeIcon(context: Context, resource: Int, label: String, embedded: Boolean, action: () -> Unit) = ImageButton(context).apply {
        setImageResource(resource)
        imageTintList = controlInk
        scaleType = android.widget.ImageView.ScaleType.CENTER_INSIDE
        contentDescription = label; tooltipText = label
        minimumWidth = dp(TOOL_DP); minimumHeight = dp(TOOL_DP)
        background = iconSurface(context, embedded)
        setPadding(dp(12), dp(12), dp(12), dp(12))
        pressFeedback(this, HomeMotion.BUTTON_PRESS_SCALE)
        isFocusable = true; setOnClickListener { action() }
    }

    /** Center the label and glyph as a group even on buttons with a minimum width. */
    fun glyph(button: Button, icon: Int, primary: Boolean = true, size: Int = 20) = button.apply {
        val mark = context.getDrawable(icon)?.mutate()?.apply {
            if (primary) setTint(onAccent) else setTintList(controlInk)
            setBounds(0, 0, dp(size), dp(size))
        }
        setCompoundDrawablesRelative(mark, null, null, null)
        compoundDrawablePadding = dp(8)
        setPadding(dp(17), 0, dp(19), 0)
    }

    fun key(button: Button) {
        button.apply {
            setTextColor(controlInk); background = controlSurface(context, radius = 12)
            minWidth = 0; minimumWidth = 0; minHeight = 0; minimumHeight = 0
            gravity = Gravity.CENTER; isAllCaps = false
            setPadding(0, 0, 0, 0)
        }
    }
}

internal fun Context.dp(value: Int): Int = (value * resources.displayMetrics.density).roundToInt()
internal fun View.dp(value: Int): Int = context.dp(value)
