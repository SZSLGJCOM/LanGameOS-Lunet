package com.langame.lunet

import android.graphics.Insets
import android.os.Build
import android.view.View
import android.view.Window
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager

internal fun Window.layoutBehindSystemBars(allowShortEdgeCutout: Boolean = true) {
    // Android 15 enforces edge-to-edge for this app's target SDK.
    if (Build.VERSION.SDK_INT >= 30 && Build.VERSION.SDK_INT < 35) {
        @Suppress("DEPRECATION")
        setDecorFitsSystemWindows(false)
    }
    if (allowShortEdgeCutout) {
        attributes = attributes.apply {
            layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
        }
    }
}

internal fun Window.hideLunetSystemBars(layoutBehindBarsOnAndroid10: Boolean = true) {
    if (Build.VERSION.SDK_INT >= 30) {
        insetsController?.apply {
            systemBarsBehavior = WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            hide(WindowInsets.Type.systemBars())
        }
    } else {
        @Suppress("DEPRECATION")
        val layout = if (layoutBehindBarsOnAndroid10) {
            View.SYSTEM_UI_FLAG_LAYOUT_STABLE or View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN or
                View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
        } else 0
        @Suppress("DEPRECATION")
        decorView.systemUiVisibility = View.SYSTEM_UI_FLAG_FULLSCREEN or View.SYSTEM_UI_FLAG_HIDE_NAVIGATION or
            View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY or layout
    }
}

internal fun WindowInsets.cutoutInsets(): Insets = displayCutout?.let {
    Insets.of(it.safeInsetLeft, it.safeInsetTop, it.safeInsetRight, it.safeInsetBottom)
} ?: Insets.NONE

internal fun WindowInsets.contentInsets(): Insets = if (Build.VERSION.SDK_INT >= 30) {
    getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.ime())
} else {
    @Suppress("DEPRECATION")
    systemWindowInsets
}

internal fun WindowInsets.safeWindowInsets(includeIme: Boolean): Insets {
    val system = if (!includeIme && Build.VERSION.SDK_INT >= 30) {
        getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
    } else contentInsets()
    return Insets.max(system, cutoutInsets())
}

internal fun WindowInsets.gestureBottom(): Int = if (Build.VERSION.SDK_INT >= 30) {
    getInsets(WindowInsets.Type.systemGestures()).bottom
} else {
    @Suppress("DEPRECATION")
    systemGestureInsets.bottom
}

internal fun WindowInsets.navigationBottom(): Int = if (Build.VERSION.SDK_INT >= 30) {
    getInsets(WindowInsets.Type.navigationBars()).bottom
} else {
    @Suppress("DEPRECATION")
    stableInsetBottom
}

// Keep the pad clear of the gesture handle without moving it when the keyboard opens.
internal fun WindowInsets.gamepadInsets(): Insets {
    val cutout = cutoutInsets()
    return Insets.of(cutout.left, cutout.top, cutout.right, maxOf(cutout.bottom, gestureBottom()))
}
