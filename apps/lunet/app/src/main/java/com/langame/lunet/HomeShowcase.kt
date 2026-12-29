package com.langame.lunet

import android.animation.ValueAnimator
import android.app.Activity
import android.graphics.Typeface
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.widget.LinearLayout

internal fun homeHeading(activity: Activity, text: String, size: Float) =
    LunetStyle.text(activity, text, size).apply {
        typeface = Typeface.create(Typeface.DEFAULT, 720, false)
        letterSpacing = -0.02f
        isAccessibilityHeading = true
        setShadowLayer(dp(6).toFloat(), 0f, dp(1).toFloat(), 0x80000000.toInt())
    }

/** The entire strip remains interactive even when the artwork or its trailer is late. */
internal class HomeShowcase(activity: Activity, private val actions: View) : LinearLayout(activity) {
    var hasReturnBand = false

    private val source = LunetStyle.text(activity, "", 13f, LunetStyle.accent).apply {
        typeface = Typeface.create(Typeface.DEFAULT, 600, false)
        letterSpacing = 0.035f
        setSingleLine()
    }
    val title = homeHeading(activity, "", 36f).apply {
        tag = "wall-title"
        gravity = Gravity.CENTER_VERTICAL
        maxLines = 1
        ellipsize = TextUtils.TruncateAt.END
    }
    private val problem = LunetStyle.text(activity, "", 13f, LunetStyle.warning).apply {
        maxLines = 1
        ellipsize = TextUtils.TruncateAt.END
        accessibilityLiveRegion = ACCESSIBILITY_LIVE_REGION_POLITE
    }
    private val info = LinearLayout(activity).apply {
        gravity = Gravity.CENTER_VERTICAL
        isBaselineAligned = false
        addView(source, LayoutParams(-2, -2))
        addView(problem, LayoutParams(-2, -2).apply { marginStart = dp(12) })
    }
    init {
        tag = "wall-hero"
        orientation = VERTICAL
        gravity = Gravity.CENTER_VERTICAL
        setPadding(dp(4), 0, 0, 0)
        addView(info, LayoutParams(-1, -2))
        addView(title, LayoutParams(-1, -2))
        addView(actions, LayoutParams(-2, dp(LunetStyle.TOOL_DP)))
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val h = MeasureSpec.getSize(heightMeasureSpec)
        val compact = h < dp(166)
        val widthSpec = MeasureSpec.getSize(widthMeasureSpec)
        // Choose the same title size before and after the resume/reopen row takes its space.
        // The actual height still controls the margins and the space left for the actions.
        val titleArea = if (hasReturnBand) h else h - dp(LunetStyle.TOOL_DP)
        val titleSize = when {
            titleArea < dp(126) -> 22
            titleArea < dp(166) -> 30
            titleArea > dp(225) -> 44
            else -> 40
        }
        val scale = resources.configuration.fontScale.coerceAtLeast(1f)
        val max = (titleSize * minOf(1.18f, scale)).toInt()
        if (title.autoSizeMaxTextSize != dp(max)) {
            title.setAutoSizeTextTypeUniformWithConfiguration(19, max, 1, android.util.TypedValue.COMPLEX_UNIT_DIP)
        }
        val tight = h < dp(126)
        source.textSize = if (tight) 11f else 13f
        problem.textSize = if (tight) 11f else 13f
        problem.visibility = if (problem.text.isNotEmpty()) VISIBLE else GONE
        info.visibility = if (h >= dp(108)) VISIBLE else GONE
        title.visibility = if (h >= dp(HomeWall.HERO_MIN_DP)) VISIBLE else GONE
        val infoHeight = if (info.visibility == GONE) 0 else {
            measureChildWithMargins(info, widthMeasureSpec, 0, heightMeasureSpec, 0)
            info.measuredHeight
        }
        val actionRow = (actions.layoutParams as LayoutParams).apply {
            topMargin = dp(if (tight) 1 else if (compact) 4 else 10)
        }
        (title.layoutParams as LayoutParams).apply {
            this.width = (widthSpec * if (widthSpec > dp(610)) 0.69f else 0.85f).toInt()
            topMargin = if (tight) 0 else dp(4)
            // WRAP_CONTENT would inherit the previous auto-sized text height. Keep room for
            // the controls and cap the row at one line including CJK fallback metrics.
            val remaining = (h - infoHeight - topMargin - actionRow.height - actionRow.topMargin).coerceAtLeast(0)
            height = if (compact) remaining else minOf(remaining, dp(max) * 3 / 2)
        }
        super.onMeasure(widthMeasureSpec, heightMeasureSpec)
    }

    fun bind(card: WallCard, reason: String?, changed: Boolean) {
        val ago = HomeUiFormat.playedAgo(card.lastPlayedMs, System.currentTimeMillis())
        val controls = card.arcade?.let { context.getString(R.string.arcade_library_controls, it.players, it.buttons) }
        source.text = listOfNotNull(card.badge, controls, ago).joinToString("  ·  ")
        problem.text = reason.orEmpty()
        title.text = card.title
        title.tooltipText = card.title
        title.animate().cancel()
        title.alpha = 1f
        title.translationY = 0f
        if (changed && isLaidOut && ValueAnimator.areAnimatorsEnabled()) {
            title.alpha = 0.25f
            title.translationY = dp(8).toFloat()
            title.animate().alpha(1f).translationY(0f).setDuration(HomeMotion.BASE_MS)
                .setInterpolator(HomeMotion.EASE.interpolator()).start()
        }
    }
}

/** The empty library offers installation, remote play and direct imports. */
internal fun welcomePage(
    activity: Activity,
    target: LinearLayout,
    intro: String,
    notice: String?,
    actions: View,
    onImport: (TitleSource) -> Unit,
) {
    val layout = HomeWall.emptyLayout(activity.resources.configuration.screenHeightDp - 52)
    val compact = layout == EmptyWallLayout.COMPACT
    val hero = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        gravity = Gravity.CENTER_VERTICAL
        setPadding(dp(4), dp(if (compact) 2 else 6), 0, dp(if (compact) 4 else 10))
        addView(homeHeading(activity, HomeUiText.wallEmptyTitle, if (compact) 22f else 34f))
        val tight = resources.configuration.screenHeightDp < 400
        if (!tight) addView(LunetStyle.text(activity, intro, 14f, LunetStyle.secondary).apply {
            maxWidth = dp(450)
            setLineSpacing(dp(3).toFloat(), 1f)
        }, LinearLayout.LayoutParams(-2, -2).apply { topMargin = dp(7) })
        addView(actions, LinearLayout.LayoutParams(-2, -2).apply { topMargin = dp(if (compact) 10 else 21) })
        if (notice != null) addView(LunetStyle.text(activity, notice, 12f, LunetStyle.secondary).apply {
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }, LinearLayout.LayoutParams(-2, -2).apply { topMargin = dp(7) })
    }
    target.addView(hero, LinearLayout.LayoutParams(-1, -2, 1f))
    val config = activity.resources.configuration
    val stacked = config.screenWidthDp < 520 || config.fontScale > 1.35f
    val narrow = !stacked && (config.screenWidthDp < 735 || config.fontScale > 1.15f)
    val ways = LinearLayout(activity).apply {
        orientation = if (stacked) LinearLayout.VERTICAL else LinearLayout.HORIZONTAL
    }
    fun shortcut(source: TitleSource, icon: Int, label: String, detail: String) {
        val view = homeShortcut(activity, icon, label, if (narrow) "" else detail,
            "wall-import-${source.id}") { onImport(source) }
        view.minimumHeight = activity.dp(if (narrow && compact) 54 else layout.shortcutHeightDp)
        val params = if (stacked) LinearLayout.LayoutParams(-1, -2) else LinearLayout.LayoutParams(0, -2, 1f)
        if (ways.childCount > 0) {
            if (stacked) params.topMargin = activity.dp(8) else params.marginStart = activity.dp(10)
        }
        ways.addView(view, params)
    }
    shortcut(TitleSource.Local, R.drawable.ic_folder, HomeUiText.wallEmptyImportLocal, HomeUiText.wallEmptyImportLocalSub)
    shortcut(TitleSource.Epic, R.drawable.ic_collection, HomeUiText.wallEmptyImportEpic, HomeUiText.wallEmptyImportEpicSub)
    shortcut(TitleSource.Gog, R.drawable.ic_package, HomeUiText.importGog, HomeUiText.gogStepCopy)
    target.addView(ways, LinearLayout.LayoutParams(-1, -2).apply { topMargin = activity.dp(layout.shelfGapDp) })
    target.setPadding(0, 0, 0, activity.dp(layout.pageBottomDp))
}
