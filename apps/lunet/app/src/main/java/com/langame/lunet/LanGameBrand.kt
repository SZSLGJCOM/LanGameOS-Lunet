package com.langame.lunet

import android.content.Context
import android.graphics.Typeface
import android.view.Gravity
import android.widget.ImageView
import android.widget.LinearLayout

/** Same symbol, wordmark and smaller branch name as the desktop WindowBar. */
internal class LanGameBrand(context: Context) : LinearLayout(context) {
    private val name = LunetStyle.text(context, HomeUiText.brand, 17f, 0xfff5f5f5.toInt()).apply {
        typeface = Typeface.create(Typeface.DEFAULT, 680, false)
        letterSpacing = -0.04f
    }
    private val branch = LunetStyle.text(context, HomeUiText.product, 17f * 0.8f, 0xffb1b1b1.toInt()).apply {
        typeface = Typeface.create(Typeface.DEFAULT, 500, false)
        letterSpacing = -0.015f
    }
    private val nameWidth: Int
    private val fullWidth: Int

    init {
        layoutDirection = LAYOUT_DIRECTION_LTR
        gravity = Gravity.CENTER_VERTICAL
        contentDescription = "${HomeUiText.brand} ${HomeUiText.product}"
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_YES
        addView(ImageView(context).apply {
            setImageResource(R.drawable.os_symbol)
            contentDescription = HomeUiText.brand
            importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        }, LayoutParams(dp(25), dp(25)))
        // Align both words on one baseline, then centre that line against the symbol.
        addView(LinearLayout(context).apply {
            importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
            addView(name, LayoutParams(-2, -2).apply { marginStart = dp(7) })
            addView(branch, LayoutParams(-2, -2).apply { marginStart = dp(4) })
        }, LayoutParams(-2, -2))
        name.measure(MeasureSpec.UNSPECIFIED, MeasureSpec.UNSPECIFIED)
        branch.measure(MeasureSpec.UNSPECIFIED, MeasureSpec.UNSPECIFIED)
        nameWidth = dp(25) + dp(7) + name.measuredWidth
        fullWidth = nameWidth + dp(4) + branch.measuredWidth
    }

    /** Keep the symbol at every size. Never leave the suffix on its own. */
    fun fitIn(width: Int) {
        name.visibility = if (width >= nameWidth) VISIBLE else GONE
        branch.visibility = if (width >= fullWidth) VISIBLE else GONE
    }
}
