package com.langame.lunet

import android.app.Activity
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.view.Gravity
import android.widget.FrameLayout
import android.widget.ImageButton
import android.widget.ImageView

/** The only interactive part of either session's strip is its settings button. */
internal open class HudOverlay(activity: Activity, streaming: Boolean) : FrameLayout(activity) {
    protected val strip = HudStrip(activity, streaming)
    val gear = ImageButton(activity).apply {
        setImageResource(R.drawable.ic_settings)
        setColorFilter(LunetStyle.foreground)
        scaleType = ImageView.ScaleType.FIT_CENTER
        background = LunetStyle.interactive(activity, Color.TRANSPARENT, 12, borderColor = Color.TRANSPARENT)
        isFocusable = true
        LunetStyle.pressFeedback(this, HomeMotion.BUTTON_PRESS_SCALE)
        setPadding(dp(10), dp(3), dp(10), dp(3))
    }

    init {
        visibility = GONE
        layoutDirection = LAYOUT_DIRECTION_LTR
        addView(strip, LayoutParams(-2, -2))
        addView(gear, LayoutParams(strip.gearWidth, -1, Gravity.END))
    }

    protected fun configure(settings: HudSettings) {
        val minimal = settings.mode == HudMode.Minimal
        val params = layoutParams as LayoutParams
        params.gravity = (if (settings.bottom) Gravity.BOTTOM else Gravity.TOP) or
            (if (minimal) Gravity.START else Gravity.CENTER_HORIZONTAL)
        layoutParams = params
        background = GradientDrawable().apply {
            setColor((LunetStyle.glass and 0x00ffffff) or ((settings.opacity * 255 / 100) shl 24))
            cornerRadius = dp(12).toFloat()
            setStroke(dp(1), LunetStyle.glassBorder)
        }
        gear.visibility = if (minimal) GONE else VISIBLE
        strip.configure(settings)
        gear.layoutParams = LayoutParams(strip.gearWidth, strip.barHeight, Gravity.END)
        visibility = VISIBLE
    }
}

internal class StreamSessionHudView(
    activity: Activity,
    onSettings: () -> Unit,
    private val reading: () -> StreamHudReading?,
) : HudOverlay(activity, streaming = true) {
    private val tick = object : Runnable {
        override fun run() {
            val sample = reading()
            strip.render(HudReading(fps = sample?.receiveFps, stream = sample), intArrayOf())
            postDelayed(this, 500L)
        }
    }

    init {
        gear.contentDescription = HomeUiText.hudMenu
        gear.tooltipText = gear.contentDescription
        gear.setOnClickListener { onSettings() }
    }

    fun start(settings: HudSettings) {
        stop()
        if (settings.mode == HudMode.Off) return
        configure(settings)
        tick.run()
    }

    fun stop() {
        removeCallbacks(tick)
        visibility = GONE
    }
}
