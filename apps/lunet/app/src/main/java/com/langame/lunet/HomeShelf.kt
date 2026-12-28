package com.langame.lunet

import android.app.Activity
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView

/** A wrapping gallery with a stable column width. The final row keeps the other rows' alignment. */
internal class HomeGrid(activity: Activity, width: Int, layout: LibraryLayout, availableHeight: Int) : LinearLayout(activity) {
    val list = layout == LibraryLayout.List
    private val gap = dp(layout.gapDp)
    private val columns = layout.columns(width, availableHeight) { dp(it) }
    private val tileWidth = ((width - (columns - 1) * gap) / columns).coerceAtLeast(1)
    private val tileHeight = if (list) dp(78) else tileWidth * 3 / 2
    private var count = 0

    init { orientation = VERTICAL }

    fun add(tile: HomeTile) {
        val col = count % columns
        if (col == 0) addView(LinearLayout(context), LayoutParams(-1, tileHeight).apply {
            if (count != 0) topMargin = gap
        })
        val line = getChildAt(childCount - 1) as LinearLayout
        line.addView(tile, LayoutParams(tileWidth, -1).apply { if (col > 0) marginStart = gap })
        count++
    }
}

/** Some stores place the logo against the trim. Use the whole poster inside our 2:3 frame. */
internal fun ImageView.showPoster(image: Bitmap) {
    scaleType = ImageView.ScaleType.FIT_CENTER
    setImageBitmap(image)
}

/** Show the real art edge-to-edge. Keep a native label until the cover is available. */
internal class HomeTile(
    activity: Activity, val card: WallCard, list: Boolean, favorite: Boolean = false, mixed: Boolean = false,
    subtitle: String? = null, load: ((HomeTile) -> Unit)? = null,
    onClick: () -> Unit, onFocused: (() -> Unit)? = null,
) : FrameLayout(activity) {
    private var request = load
    private val image = if (card.arcade == null) ImageView(activity).apply {
        scaleType = ImageView.ScaleType.CENTER_CROP
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        background = CoverDrawable(card.key)
    } else null
    private val arcadePreview = card.arcade?.let { ArcadePreview(activity, it, card = true) }
    private val artOnly = !list
    private val caption = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        gravity = Gravity.CENTER_VERTICAL
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
        setPadding(dp(12), 0, dp(10), if (list) 0 else dp(12))
        addView(WallStyle.title(activity, card.title, if (list) 16f else 14f).apply {
            if (list) maxLines = 1 else if (subtitle != null) maxLines = 2
        }, LayoutParams(-1, -2))
        if (!list && subtitle != null) addView(LunetStyle.text(activity, subtitle, 12f, LunetStyle.secondary).apply {
            setSingleLine()
            ellipsize = TextUtils.TruncateAt.MIDDLE
        }, LayoutParams(-1, -2).apply { topMargin = dp(4) })
    }

    init {
        isClickable = true
        isFocusable = true
        isFocusableInTouchMode = LunetStyle.gamepadNavigation
        val last = HomeUiFormat.playedAgo(card.lastPlayedMs, System.currentTimeMillis())
        contentDescription = listOfNotNull(card.title, card.badge, uiText(R.string.library_favorited).takeIf { favorite }, card.blockedReason, last)
            .joinToString(uiText(R.string.list_separator))
        tooltipText = listOfNotNull(card.title, card.blockedReason).joinToString("\n")
        background = LunetStyle.shape(activity, LunetStyle.glass, HomeWall.CARD_RADIUS_DP, Color.TRANSPARENT)
        clipToOutline = true
        val art = image ?: requireNotNull(arcadePreview)
        addView(art, LayoutParams(if (list) dp(56) else -1, -1))
        if (art is ArcadePreview && !list) {
            val shade = View(activity).apply { background = WallStyle.titleShade() }
            addView(shade, LayoutParams(-1, -1))
            art.onPoster = { available ->
                val label = if (available && subtitle == null) INVISIBLE else VISIBLE
                shade.visibility = label
                caption.visibility = label
            }
        }
        if (list) {
            val status = subtitle ?: card.blockedReason ?: listOfNotNull(card.badge, last).joinToString("  ·  ")
            caption.addView(LunetStyle.text(activity, status, 12f,
                if (card.needsAttention) LunetStyle.warning else LunetStyle.secondary).apply {
                maxLines = 1
                ellipsize = TextUtils.TruncateAt.END
            }, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(4) })
            addView(caption, LayoutParams(-1, -1).apply { marginStart = dp(56); marginEnd = dp(if (favorite) 38 else 0) })
        } else {
            val epic = card.managedEpic
            when {
                epic != null && epic.install == null -> mark(R.drawable.ic_download, LunetStyle.foreground, Gravity.START)
                card.needsAttention -> mark(R.drawable.ic_info, LunetStyle.warning, Gravity.START)
                mixed -> addView(WallStyle.badge(activity, card.source, 10f),
                    LayoutParams(-2, -2, Gravity.TOP or Gravity.START).apply { marginStart = dp(7); topMargin = dp(7) })
            }
            addView(caption, LayoutParams(-1, -2, Gravity.BOTTOM))
        }
        if (favorite) mark(R.drawable.ic_favorite_on, LunetStyle.accent, Gravity.END)
        foreground = WallStyle.frame(activity, focus = true)
        LunetStyle.pressFeedback(this)
        setOnClickListener { onClick() }
        if (onFocused != null) setOnFocusChangeListener { _, focused -> if (focused) onFocused() }
    }

    override fun getAccessibilityClassName(): CharSequence = android.widget.Button::class.java.name

    private fun mark(icon: Int, tint: Int, side: Int) {
        addView(ImageView(context).apply {
            setImageResource(icon)
            setColorFilter(tint)
            setPadding(dp(5), dp(5), dp(5), dp(5))
            background = LunetStyle.shape(context, LunetStyle.glass, 14, Color.TRANSPARENT)
            importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        }, LayoutParams(dp(25), dp(25), side or if (artOnly) Gravity.TOP else Gravity.CENTER_VERTICAL).apply {
            if (side == Gravity.START) marginStart = dp(7) else marginEnd = dp(7)
            if (artOnly) topMargin = dp(7)
        })
    }

    // The ScrollView clips offscreen rows. Avoid queuing an entire collection on each search.
    override fun dispatchDraw(canvas: android.graphics.Canvas) {
        request?.let { load -> request = null; load(this) }
        super.dispatchDraw(canvas)
    }

    fun reloadArcadeCover() = arcadePreview?.reload()

    fun cover(bitmap: android.graphics.Bitmap) {
        if (artOnly) caption.visibility = INVISIBLE
        image?.background = null
        if (artOnly && card.source == WallSource.Epic) image?.showPoster(bitmap)
        else image?.setImageBitmap(bitmap)
    }
}

/** A labelled entry in the 「更多」 row that opens another real part of the app. */
internal fun homeShortcut(
    activity: Activity,
    iconRes: Int,
    title: String,
    subtitle: String,
    tag: String,
    onClick: () -> Unit,
): View = LinearLayout(activity).apply {
    orientation = LinearLayout.HORIZONTAL
    gravity = Gravity.CENTER_VERTICAL
    isClickable = true
    isFocusable = true
    isFocusableInTouchMode = LunetStyle.gamepadNavigation
    this.tag = tag
    contentDescription = if (subtitle.isEmpty()) title else uiText(R.string.label_and_description, title, subtitle)
    background = LunetStyle.interactive(activity, LunetStyle.glass, 14, borderColor = 0x26ffffff)
    val side = dp(if (subtitle.isEmpty()) 10 else 14)
    setPadding(side, dp(7), side, dp(7))
    addView(ImageView(activity).apply {
        setImageResource(iconRes)
        setColorFilter(LunetStyle.accent)
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
    }, LinearLayout.LayoutParams(dp(22), dp(22)))
    val text = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
    text.addView(LunetStyle.text(activity, title, 15f).apply {
        setAutoSizeTextTypeUniformWithConfiguration(11, 15, 1, android.util.TypedValue.COMPLEX_UNIT_SP)
        typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
        maxLines = 1
        ellipsize = TextUtils.TruncateAt.END
    })
    if (subtitle.isNotEmpty()) text.addView(LunetStyle.text(activity, subtitle, 12f, LunetStyle.secondary).apply {
        maxLines = 1
        ellipsize = TextUtils.TruncateAt.END
    }, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(3) })
    addView(text, LinearLayout.LayoutParams(0, -2, 1f).apply { leftMargin = dp(12) })
    LunetStyle.pressFeedback(this)
    setOnClickListener { onClick() }
}

/** One numbered step of an empty state; [state] is a real status line when there is one. */
internal data class HomeStep(val text: String, val state: String? = null, val stateColor: Int = LunetStyle.secondary)

/** Vertical list of numbered steps for the right half of an empty state. Not focusable. */
internal fun homeSteps(activity: Activity, title: String, steps: List<HomeStep>): View =
    LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        background = LunetStyle.shape(activity, LunetStyle.panel, 16)
        setPadding(dp(20), dp(16), dp(20), dp(16))
        addView(LunetStyle.text(activity, title, 16f).apply {
            typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
            isAccessibilityHeading = true
        })
        steps.forEachIndexed { index, step ->
            val row = LinearLayout(activity).apply {
                gravity = Gravity.CENTER_VERTICAL
                isBaselineAligned = false
            }
            row.addView(TextView(activity).apply {
                text = (index + 1).toString()
                textSize = 13f
                gravity = Gravity.CENTER
                setTextColor(LunetStyle.foreground)
                background = GradientDrawable().apply {
                    shape = GradientDrawable.OVAL
                    setStroke(dp(1), LunetStyle.secondary)
                }
            }, LinearLayout.LayoutParams(dp(26), dp(26)))
            val col = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
            col.addView(LunetStyle.text(activity, step.text, 14f))
            if (step.state != null) col.addView(LunetStyle.text(activity, step.state, 12f, step.stateColor),
                LinearLayout.LayoutParams(-2, -2).apply { topMargin = dp(2) })
            row.addView(col, LinearLayout.LayoutParams(0, -2, 1f).apply { leftMargin = dp(12) })
            addView(row, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(12) })
        }
    }

/** Empty / info state: copy and primary action on the left, real next steps on the right. */
internal fun homeInfoBand(activity: Activity, title: String, eyebrow: String?, body: String, action: View?, side: View?,
    eyebrowColor: Int = LunetStyle.secondary): View {
    val config = activity.resources.configuration
    val stacked = side != null && (config.screenWidthDp < 560 || config.fontScale > 1.35f)
    val band = LinearLayout(activity).apply {
        orientation = if (stacked) LinearLayout.VERTICAL else LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        isBaselineAligned = false
    }
    val left = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(activity.dp(8), activity.dp(8), activity.dp(24), activity.dp(8))
    }
    val compact = activity.resources.configuration.screenHeightDp < 400
    left.addView(homeHeading(activity, title, if (compact) 22f else 28f), LinearLayout.LayoutParams(-2, -2))
    if (!eyebrow.isNullOrEmpty()) left.addView(LunetStyle.text(activity, eyebrow, 16f, eyebrowColor).apply {
        typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
    }, LinearLayout.LayoutParams(-2, -2).apply { topMargin = activity.dp(8) })
    left.addView(LunetStyle.text(activity, body, if (compact) 13f else 15f, LunetStyle.secondary).apply {
        setLineSpacing(activity.dp(if (compact) 2 else 4).toFloat(), 1f)
    }, LinearLayout.LayoutParams(-1, -2).apply { topMargin = activity.dp(if (compact) 7 else 12) })
    if (action != null) {
        (action.parent as? android.view.ViewGroup)?.removeView(action)
        left.addView(action, LinearLayout.LayoutParams(-2, activity.dp(48)).apply { topMargin = activity.dp(if (compact) 11 else 20) })
    }
    if (stacked) {
        band.addView(left, LinearLayout.LayoutParams(-1, -2))
        band.addView(side, LinearLayout.LayoutParams(-1, -2).apply { topMargin = activity.dp(10) })
    } else {
        band.addView(left, LinearLayout.LayoutParams(0, -2, 1.1f))
        if (side != null) band.addView(side, LinearLayout.LayoutParams(0, -2, 1f))
    }
    return band
}

internal fun FrameLayout.addScrollPage(): LinearLayout {
    val page = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(0, 0, 0, dp(12))
    }
    addView(ScrollView(context).apply {
        isVerticalScrollBarEnabled = false
        isFillViewport = true
        addView(page, FrameLayout.LayoutParams(-1, -2))
    }, FrameLayout.LayoutParams(-1, -1))
    return page
}
