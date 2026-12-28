package com.langame.lunet

import android.app.Activity
import android.graphics.Bitmap
import android.graphics.Typeface
import android.text.TextUtils
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView

internal class GameDetailsView(
    activity: Activity,
    card: WallCard,
    status: String?,
    warning: Boolean,
    private val launch: View,
    private val tools: View?,
) : LinearLayout(activity) {
    private val title = homeHeading(activity, card.title, 46f).apply {
        tag = "detail-title"
        tooltipText = card.title
        ellipsize = TextUtils.TruncateAt.END
    }
    private val note = LunetStyle.text(activity, status.orEmpty(), 14f,
        if (warning) LunetStyle.warning else LunetStyle.secondary).apply {
        visibility = if (status.isNullOrBlank()) GONE else VISIBLE
        tag = "detail-status"
        setShadowLayer(dp(4).toFloat(), 0f, dp(1).toFloat(), 0xcc000000.toInt())
    }
    private val actions = LinearLayout(activity).apply {
        gravity = Gravity.CENTER_VERTICAL
        isBaselineAligned = false
        addView(launch, LayoutParams(-2, -2))
        if (tools != null) addView(tools, LayoutParams(-2, -2))
    }
    private val cover = ImageView(activity).apply {
        scaleType = ImageView.ScaleType.FIT_CENTER
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        visibility = GONE
    }

    init {
        gravity = Gravity.CENTER_VERTICAL
        setPadding(dp(4), 0, dp(4), dp(4))
        val metadata = LinearLayout(activity).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(LunetStyle.text(activity, card.badge, 14f, LunetStyle.accent).apply {
                typeface = Typeface.create(Typeface.DEFAULT, 650, false)
                letterSpacing = 0.04f
            })
            HomeUiFormat.lastLaunch(card.lastPlayedMs, System.currentTimeMillis())?.let { time ->
                addView(View(activity).apply { setBackgroundColor(0x70ffffff) },
                    LayoutParams(dp(1), dp(12)).apply { marginStart = dp(12); marginEnd = dp(12) })
                addView(LunetStyle.text(activity, time, 13f, LunetStyle.secondary))
            }
        }
        val story = LinearLayout(activity).apply {
            orientation = VERTICAL
            gravity = Gravity.CENTER_VERTICAL
            addView(metadata, LayoutParams(-1, -2))
            addView(title, LayoutParams(-1, -2))
            addView(note, LayoutParams(-1, -2))
            addView(actions, LayoutParams(-2, -2))
        }
        addView(ScrollView(activity).apply {
            isFillViewport = true
            isVerticalScrollBarEnabled = false
            addView(story)
        }, LayoutParams(0, -1, 1f))
        addView(cover, LayoutParams(0, -1))

        // Reading a manifest may hit external storage. Only update this card, never the
        // currently selected card if the player has moved on while the worker was busy.
        card.steam?.let { game ->
            val app = activity.applicationContext
            ComponentManager.submit({
                BundledSteamCompatibility.read(app, game.appId, game.steamDir)
            }) { result ->
                val message = result.fold(
                    onSuccess = { it?.summary },
                    onFailure = { uiText(R.string.library_unverified) },
                ) ?: return@submit
                activity.runOnUiThread {
                    if (activity.isDestroyed || activity.isFinishing || parent == null) return@runOnUiThread
                    note.text = listOfNotNull(status?.takeIf { it.isNotBlank() }, message).joinToString("\n")
                    note.visibility = VISIBLE
                }
            }
        }
    }

    /** Keep portrait-only imports intact without stretching them into a background. */
    fun showCover(bitmap: Bitmap?) {
        cover.setImageBitmap(bitmap)
        cover.visibility = if (bitmap == null) GONE else VISIBLE
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val w = (MeasureSpec.getSize(widthMeasureSpec) - paddingLeft - paddingRight).coerceAtLeast(0)
        val h = MeasureSpec.getSize(heightMeasureSpec)
        cover.layoutParams.width = if (cover.visibility == VISIBLE) minOf(w / 4, dp(198)) else 0
        // Keep all actions readable beside portrait covers and at larger system font sizes.
        if (tools != null) {
            launch.measure(MeasureSpec.UNSPECIFIED, MeasureSpec.UNSPECIFIED)
            tools.measure(MeasureSpec.UNSPECIFIED, MeasureSpec.UNSPECIFIED)
            val wrap = launch.measuredWidth + tools.measuredWidth + dp(12) > w - cover.layoutParams.width
            actions.orientation = if (wrap) VERTICAL else HORIZONTAL
            (tools.layoutParams as LayoutParams).marginStart = if (wrap) 0 else dp(12)
        }
        val space = if (actions.orientation == VERTICAL) h - dp(LunetStyle.TOOL_DP) else h
        val compact = space < dp(200)
        val textWidth = (w * if (w < dp(620) && cover.visibility == GONE) 0.85f else 0.68f).toInt()
        val max = if (compact) 29 else if (space < dp(280)) 40 else 48
        if (title.autoSizeMaxTextSize != dp(max)) {
            title.setAutoSizeTextTypeUniformWithConfiguration(20, max, 1, TypedValue.COMPLEX_UNIT_DIP)
        }
        val lines = if (compact || (note.visibility == VISIBLE && space < dp(255))) 1 else 2
        if (title.maxLines != lines) title.maxLines = lines
        (title.layoutParams as LayoutParams).apply {
            width = textWidth
            topMargin = dp(if (compact) 3 else 6)
        }
        (note.layoutParams as LayoutParams).apply {
            width = textWidth
            topMargin = dp(if (compact) 2 else 6)
        }
        (actions.layoutParams as LayoutParams).topMargin = dp(if (compact) 6 else 14)
        super.onMeasure(widthMeasureSpec, heightMeasureSpec)
    }
}
