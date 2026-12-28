package com.langame.lunet

import android.graphics.Rect
import android.os.Build
import android.view.SurfaceView
import android.view.View
import android.view.WindowInsets

internal fun SurfaceView.followGuestIme(
    anchor: GuestImeAnchor,
    onVisibilityChanged: (Boolean) -> Unit,
    onTransform: () -> Unit,
): TypingFocus {
    val focus = TypingFocus(this, onTransform)
    anchor.onEdit = focus::edited
    addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> if (!focus.active) onTransform() }
    anchor.observeKeyboard { visible, height ->
        if (visible != anchor.keyboardVisible) {
            anchor.keyboardVisibilityChanged(visible)
            onVisibilityChanged(visible)
        }
        focus.occluded(height)
    }
    return focus
}

/** Measure relative to the stable window, never to a translated or magnified SurfaceView. */
internal fun GuestImeAnchor.observeKeyboard(changed: (Boolean, Int) -> Unit) {
    val location = IntArray(2)
    val frame = Rect()
    fun fit(insets: WindowInsets?) {
        if (!isAttachedToWindow || rootView.height == 0) return
        val visible: Boolean
        val height: Int
        if (Build.VERSION.SDK_INT >= 30 && insets != null) {
            visible = hasFocus() && insets.isVisible(WindowInsets.Type.ime())
            height = insets.getInsets(WindowInsets.Type.ime()).bottom
        } else {
            getWindowVisibleDisplayFrame(frame)
            rootView.getLocationOnScreen(location)
            height = rootView.height + location[1] - frame.bottom
            visible = hasFocus() && height > context.dp(80)
        }
        changed(visible, if (visible) height else 0)
    }
    addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> fit(rootWindowInsets) }
    if (Build.VERSION.SDK_INT >= 30) {
        setOnApplyWindowInsetsListener { _, insets ->
            fit(insets)
            insets
        }
    } else {
        val listener = android.view.ViewTreeObserver.OnGlobalLayoutListener { fit(null) }
        addOnAttachStateChangeListener(object : View.OnAttachStateChangeListener {
            override fun onViewAttachedToWindow(v: View) = viewTreeObserver.addOnGlobalLayoutListener(listener)
            override fun onViewDetachedFromWindow(v: View) = viewTreeObserver.removeOnGlobalLayoutListener(listener)
        })
        if (isAttachedToWindow) viewTreeObserver.addOnGlobalLayoutListener(listener)
    }
}

internal fun PointerCoordinateMapper.updateFromSurface(view: View) {
    val origin = IntArray(2)
    view.getLocationOnScreen(origin)
    update(
        origin[0].toFloat(), origin[1].toFloat(),
        view.width * view.scaleX, view.height * view.scaleY,
        view.width.toFloat(), view.height.toFloat(),
    )
}
