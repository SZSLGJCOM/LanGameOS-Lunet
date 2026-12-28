package com.langame.lunet

import android.animation.ValueAnimator
import android.app.Activity
import android.app.AlertDialog
import android.app.Dialog
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.text.Editable
import android.text.TextUtils
import android.text.TextWatcher
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewTreeObserver
import android.view.Window
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView

/** Style the platform's existing actions so custom validation and IME listeners stay intact. */
internal fun AlertDialog.showLunetDialog(destructiveNeutral: Boolean = false) {
    window?.setBackgroundDrawable(LunetStyle.shape(context, radius = LunetStyle.PILL_RADIUS).apply {
        setPadding(0, 0, 0, context.dp(12))
    })
    show()
    val width = minOf(context.dp(408), context.resources.displayMetrics.widthPixels - context.dp(32))
    window?.setLayout(width, ViewGroup.LayoutParams.WRAP_CONTENT)
    for (role in listOf(AlertDialog.BUTTON_NEUTRAL, AlertDialog.BUTTON_NEGATIVE, AlertDialog.BUTTON_POSITIVE)) {
        val button = getButton(role)?.takeIf { it.visibility == View.VISIBLE } ?: continue
        LunetStyle.compactButton(LunetStyle.styleButton(button), primary = role == AlertDialog.BUTTON_POSITIVE)
        (button.layoutParams as? ViewGroup.MarginLayoutParams)?.let {
            it.marginStart = context.dp(4)
            it.marginEnd = context.dp(4)
        }
        if (role == AlertDialog.BUTTON_NEUTRAL && destructiveNeutral) button.setTextColor(LunetStyle.danger)
    }
}

internal fun EditText.onTextEdited(action: (CharSequence) -> Unit) {
    addTextChangedListener(object : TextWatcher {
        override fun afterTextChanged(text: Editable) = action(text)
        override fun beforeTextChanged(text: CharSequence?, start: Int, count: Int, after: Int) = Unit
        override fun onTextChanged(text: CharSequence?, start: Int, before: Int, count: Int) = Unit
    })
}

/** Keep entered values on a validation failure. Keyboard Done uses the same action as the button. */
internal fun showLunetEditor(
    activity: Activity,
    title: String,
    vararg fields: EditText,
    confirm: String = uiText(R.string.action_save),
    delete: (() -> Unit)? = null,
    submit: () -> Boolean,
): AlertDialog {
    val form = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(dp(20), dp(8), dp(20), 0)
        fields.forEachIndexed { index, field ->
            if (index < fields.lastIndex) field.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_ACTION_NEXT
            addView(field, LinearLayout.LayoutParams(-1, -2).apply { if (index > 0) topMargin = dp(8) })
        }
    }
    val dialog = AlertDialog.Builder(activity)
        .setTitle(title)
        .setView(ScrollView(activity).apply { addView(form) })
        .setNegativeButton(R.string.action_cancel, null)
        .setPositiveButton(confirm, null)
        .apply { if (delete != null) setNeutralButton(R.string.action_delete) { _, _ -> delete() } }
        .create()
    dialog.showLunetDialog(destructiveNeutral = delete != null)
    val save = dialog.getButton(AlertDialog.BUTTON_POSITIVE)
    save.setOnClickListener { if (submit()) dialog.dismiss() }
    fields.last().setOnEditorActionListener { _, action, _ ->
        action == EditorInfo.IME_ACTION_DONE && save.performClick()
    }
    fields.first { it.isEnabled }.requestFocus()
    return dialog
}

/** Uncoded native errors are in Chinese. Keep them in Details when displaying English guidance. */
internal fun playerMessage(problem: String?): String? = problem?.trim()?.takeIf { text ->
    uiLocale.language == "zh" && text.any { it in '\u4e00'..'\u9fff' } && '/' !in text && '\\' !in text &&
        '\n' !in text && "os error" !in text
}

/** Only expand diagnostic details on request. All three launch paths start the same Android activity. */
internal fun showLaunchFailure(activity: Activity, error: Exception, title: String = HomeUiText.launchFailedTitle) {
    LunetSheet(activity, title, compact = true)
        .text(uiText(R.string.error_launch_help))
        .errorDetails(error.message?.takeIf { it.isNotBlank() } ?: error.javaClass.simpleName)
        .show()
}

/** Keep the title and exit pinned. In compact menus, focus the first available choice. */
internal class LunetSheet(
    private val activity: Activity,
    title: String,
    private val compact: Boolean = false,
    headerActions: List<View> = emptyList(),
    inlineDescriptions: Boolean = false,
) {
    private val inlineDescriptions = inlineDescriptions && activity.resources.configuration.let {
        it.screenWidthDp >= 400 && it.fontScale <= 1.2f
    }
    private var activeChild: Dialog? = null
    private val closing = SheetCloseHooks().apply { add { activeChild?.dismiss() } }
    val dialog = object : Dialog(activity) {
        override fun dismiss() {
            try { closing.close() } finally { super.dismiss() }
        }
    }
    private val content = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
    private val scroll = ScrollView(activity)
    // A header action may restore keyboard focus after a configuration change.
    private var initialSetting: View? = headerActions.firstOrNull { it.isFocusedByDefault }
    private var heightLimit = 0

    init {
        dialog.requestWindowFeature(Window.FEATURE_NO_TITLE)
        // Short menus wrap their contents. Long menus keep the header above the scrolling rows.
        val shell = object : LinearLayout(activity) {
            override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
                val height = if (compact && MeasureSpec.getSize(heightMeasureSpec) > heightLimit)
                    MeasureSpec.makeMeasureSpec(heightLimit, MeasureSpec.AT_MOST) else heightMeasureSpec
                super.onMeasure(widthMeasureSpec, height)
            }
        }.apply {
            orientation = LinearLayout.VERTICAL
            val v = if (compact) dp(10) else dp(14)
            setPadding(dp(16), v, dp(16), v)
        }
        shell.addView(LinearLayout(activity).apply {
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(12), 0, 0, 0)
            addView(LunetStyle.text(activity, title, 23f).apply {
                typeface = Typeface.create(Typeface.DEFAULT, 650, false)
                letterSpacing = -0.015f
                // A long game or host name must leave room to scroll to the actions.
                maxLines = 2
                ellipsize = TextUtils.TruncateAt.END
                tooltipText = title
                isAccessibilityHeading = true
            }, LinearLayout.LayoutParams(0, -2, 1f).apply { marginEnd = dp(8) })
            fun addTool(button: View) {
                val width = if (button is android.widget.Button) ViewGroup.LayoutParams.WRAP_CONTENT else dp(LunetStyle.TOOL_DP)
                addView(button, LinearLayout.LayoutParams(width, dp(LunetStyle.TOOL_DP)))
            }
            headerActions.forEach(::addTool)
            addTool(LunetStyle.icon(activity, R.drawable.ic_close, HomeUiText.close) { dialog.dismiss() })
        })
        shell.addView(View(activity).apply { setBackgroundColor(0x1fffffff) },
            LinearLayout.LayoutParams(-1, 1).apply {
                topMargin = activity.dp(if (compact) 6 else 10)
                bottomMargin = activity.dp(6)
            })
        shell.addView(scroll.apply {
            isVerticalScrollBarEnabled = true
            scrollBarSize = dp(2)
            addView(content)
        }, LinearLayout.LayoutParams(-1, 0, 1f))
        dialog.setContentView(shell)
        dialog.setOnKeyListener { _, _, event ->
            if (GamepadUi.isBack(event)) {
                dialog.dismiss()
                true
            } else {
                false
            }
        }
    }

    /** Optional synchronous close hook; ordinary sheets retain their existing behavior. */
    fun onClosing(action: () -> Unit) = apply { closing.primary = action }

    /** Additional owner hook; never replaces the task panel's synchronous revoke. */
    fun alsoOnClosing(action: () -> Unit) = apply { closing.add(action) }

    fun text(value: String) = apply {
        content.addView(LunetStyle.text(activity, value, 14f, LunetStyle.secondary).apply {
            val vertical = dp(if (compact) 6 else 10)
            setLineSpacing(dp(if (compact) 3 else 4).toFloat(), 1f)
            setPadding(dp(12), vertical, dp(12), vertical)
        })
    }

    fun failure(message: String, cause: Throwable?) = text(message).apply {
        if (cause != null) {
            val detail = cause.message?.takeIf { it.isNotBlank() } ?: cause.javaClass.simpleName
            if (detail !in message) errorDetails(detail)
        }
    }

    fun errorDetails(detail: String) = action(uiText(R.string.error_show_details), icon = R.drawable.ic_info, dismissBeforeAction = false) {
        showChild(LunetSheet(activity, uiText(R.string.error_details)).text(DiagnosticRedaction.redact(detail)))
    }

    fun section(label: String) = apply {
        val top = when { content.childCount == 0 -> 6; compact -> 12; else -> 18 }
        content.addView(LunetStyle.text(activity, label, 12f, LunetStyle.accent).apply {
            isAccessibilityHeading = true
            typeface = Typeface.create(Typeface.DEFAULT, 600, false)
            letterSpacing = 0.055f
            setPadding(dp(12), dp(top), dp(12), dp(if (compact) 4 else 6))
        })
    }

    fun action(label: String, selected: Boolean = false, enabled: Boolean = true,
        description: String = "", icon: Int? = null, destructive: Boolean = false, dismissBeforeAction: Boolean = true, action: () -> Unit) = apply {
        val tint = when {
            destructive -> LunetStyle.danger
            selected -> LunetStyle.accent
            else -> LunetStyle.foreground
        }
        val row = LinearLayout(activity).apply {
            gravity = Gravity.CENTER_VERTICAL
            minimumHeight = dp(LunetStyle.TOOL_DP)
            val v = dp(if (compact || description.isEmpty()) 6 else 9)
            setPadding(dp(12), v, dp(12), v)
            // The check mark persists while the focus ring moves independently.
            background = LunetStyle.interactive(activity,
                if (selected) LunetStyle.panel else Color.TRANSPARENT, 12, borderColor = Color.TRANSPARENT)
            isSelected = selected; isEnabled = enabled
            alpha = if (enabled) 1f else LunetStyle.disabledAlpha
            isClickable = true; isFocusable = enabled
            contentDescription = if (description.isEmpty()) label else uiText(R.string.label_and_description, label, description)
            accessibilityDelegate = object : View.AccessibilityDelegate() {
                override fun onInitializeAccessibilityNodeInfo(host: View, info: android.view.accessibility.AccessibilityNodeInfo) {
                    super.onInitializeAccessibilityNodeInfo(host, info)
                    info.className = android.widget.Button::class.java.name
                }
            }
            setOnClickListener { closing.performAction(enabled, dismissBeforeAction, dialog::dismiss, action) }
        }
        if (compact && enabled && !destructive && initialSetting == null) {
            initialSetting = row
            row.isFocusedByDefault = true
        }
        LunetStyle.pressFeedback(row)
        if (icon != null) row.addView(ImageView(activity).apply {
            setImageResource(icon); setColorFilter(tint)
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        }, LinearLayout.LayoutParams(activity.dp(22), activity.dp(22)).apply { marginEnd = activity.dp(14) })
        row.addView(LinearLayout(activity).apply {
            orientation = if (inlineDescriptions) LinearLayout.HORIZONTAL else LinearLayout.VERTICAL
            gravity = Gravity.CENTER_VERTICAL
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
            addView(LunetStyle.text(activity, label, 16f, tint).apply {
                typeface = Typeface.create(Typeface.DEFAULT, 550, false)
            })
            if (description.isNotEmpty()) addView(LunetStyle.text(activity, description, 12f, LunetStyle.secondary).apply {
                if (inlineDescriptions) gravity = Gravity.END
                setLineSpacing(dp(3).toFloat(), 1f)
            }, if (inlineDescriptions) LinearLayout.LayoutParams(0, -2, 1f).apply { marginStart = dp(12) }
               else LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(3) })
        }, LinearLayout.LayoutParams(0, -2, 1f))
        if (selected || enabled && !destructive) row.addView(
            LunetStyle.text(activity, if (selected) "✓" else "›", 20f, if (selected) tint else LunetStyle.muted).apply {
                gravity = Gravity.CENTER
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            }, LinearLayout.LayoutParams(-2, -2).apply { marginStart = activity.dp(12) })
        content.addView(row, LinearLayout.LayoutParams(-1, -2).apply { topMargin = activity.dp(2) })
    }

    /** A rebuilt list can have different row heights. Restore the action before the first frame. */
    fun openAtLastAction() {
        val row = content.getChildAt(content.childCount - 1)
        row.isFocusedByDefault = true
        row.viewTreeObserver.addOnPreDrawListener(object : ViewTreeObserver.OnPreDrawListener {
            override fun onPreDraw(): Boolean {
                row.viewTreeObserver.removeOnPreDrawListener(this)
                if (!row.isInTouchMode) row.requestFocus()
                scroll.scrollTo(0, row.top - (scroll.height - row.height).coerceAtLeast(0) / 2)
                return true
            }
        })
    }

    /** Keep the parent at its scroll position if the user backs out without choosing. */
    fun <T> choice(
        label: String,
        current: T?,
        options: List<Pair<T, String>>,
        fallback: String = uiText(R.string.action_custom),
        onSelect: (T) -> Unit,
    ) {
        val summary = options.firstOrNull { it.first == current }?.second ?: fallback
        action(label, description = summary, dismissBeforeAction = false) {
            val picker = LunetSheet(activity, label, compact = true)
            for ((value, text) in options) {
                picker.action(text, selected = value == current) {
                    dialog.dismiss()
                    onSelect(value)
                }
            }
            showChild(picker)
        }
    }

    fun showChild(child: LunetSheet) {
        child.alsoOnClosing { activeChild = null }
        activeChild = child.show()
    }

    fun view(view: View) = apply { content.addView(view) }

    fun show(): Dialog {
        // Set the surface and position before the first frame of the edge transition.
        dialog.window?.apply {
            setWindowAnimations(if (ValueAnimator.areAnimatorsEnabled()) R.style.LunetSheetAnimation else 0)
            setBackgroundDrawable(GradientDrawable(GradientDrawable.Orientation.TOP_BOTTOM,
                intArrayOf(LunetStyle.panel, LunetStyle.background)).apply {
                cornerRadius = activity.dp(24).toFloat()
                setStroke(1, 0x1affffff)
            })
            val bounds = activity.resources.displayMetrics
            val cutout = activity.window.decorView.rootWindowInsets?.displayCutout
            val left = cutout?.safeInsetLeft ?: 0
            val right = cutout?.safeInsetRight ?: 0
            val top = cutout?.safeInsetTop ?: 0
            val bottom = cutout?.safeInsetBottom ?: 0
            heightLimit = bounds.heightPixels - top - bottom - activity.dp(if (compact) 16 else 32)
            setLayout(minOf(activity.dp(408), bounds.widthPixels - left - right - activity.dp(32)),
                if (compact) ViewGroup.LayoutParams.WRAP_CONTENT else heightLimit)
            setGravity(Gravity.END or Gravity.CENTER_VERTICAL)
            attributes = attributes.apply { x = right + activity.dp(16) }
            addFlags(android.view.WindowManager.LayoutParams.FLAG_DIM_BEHIND)
            setDimAmount(0.55f)
        }
        dialog.show()
        return dialog
    }
}
