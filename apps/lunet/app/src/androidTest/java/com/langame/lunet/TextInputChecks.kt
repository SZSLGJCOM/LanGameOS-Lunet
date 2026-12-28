package com.langame.lunet

import android.app.AlertDialog
import android.app.Instrumentation
import android.graphics.Rect
import android.view.View
import android.view.inputmethod.EditorInfo
import android.widget.Button
import android.widget.EditText
import android.widget.TextView
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/** Real Android editor/InputConnection; recorded commits are fixtures, not host application proof. */
internal fun verifyImeTextComposition(instrumentation: Instrumentation) {
    val activity = launchProbeActivity(instrumentation)
    val commits = mutableListOf<String>()
    fun editorIn(view: View) = descendants(view).filterIsInstance<EditText>().single()
    lateinit var dialog: AlertDialog
    fun button(label: String) = descendants(dialog.window!!.decorView).filterIsInstance<Button>()
        .single { it.isShown && it.text.toString() == label }
    val placed = CountDownLatch(1)
    val closed = CountDownLatch(1)
    var occluded = 0
    instrumentation.onMainChecked("Open Android IME editor") {
        dialog = showRemoteTextComposer(activity, onOccludedHeight = { height ->
            occluded = height
            if (height > 0) placed.countDown() else closed.countDown()
        }) { commits.add(it); true }
    }
    check(placed.await(5, TimeUnit.SECONDS)) { "No editor position reported" }
    instrumentation.waitForIdleSync()
    instrumentation.onMainChecked("Compose Android IME text") {
        val editor = requireNotNull(editorIn(dialog.window!!.decorView))
        check(occluded in editor.height until activity.window.decorView.height)
        check(editor.imeOptions and EditorInfo.IME_FLAG_NO_FULLSCREEN != 0)
        val connection = requireNotNull(editor.onCreateInputConnection(EditorInfo()))
        check(connection.setComposingText("zhong", 1))
        check(commits.isEmpty()) { "Uncommitted IME composition escaped to the host" }
        check(connection.commitText("中文🙂", 1))
        check(commits.isEmpty())
        check(connection.performEditorAction(EditorInfo.IME_ACTION_SEND))
        check(commits == listOf("中文🙂")) { "Unexpected fixture IME commits: $commits" }
        check(!dialog.isShowing)
        connection.closeConnection()
    }
    check(closed.await(5, TimeUnit.SECONDS) && occluded == 0) { "Editor did not release the picture" }
    instrumentation.onMainChecked("Open a fresh local draft") {
        dialog = showRemoteTextComposer(activity) { commits.add(it); true }
    }
    instrumentation.waitForIdleSync()
    instrumentation.onMainChecked("Validate composed text before sending") {
        val bounded = requireNotNull(editorIn(dialog.window!!.decorView))
        bounded.setText("界".repeat(257))
        button("发送").performClick()
        check(dialog.isShowing && commits.size == 1)
    }
    instrumentation.waitForIdleSync()
    instrumentation.onMainChecked("Validation feedback leaves dialog actions reachable") {
        val feedback = descendants(dialog.window!!.decorView).filterIsInstance<TextView>()
            .single { it !is EditText && it.text.toString() == "文字太长，请分段发送。" }
        val feedbackBounds = Rect()
        check(feedback.getGlobalVisibleRect(feedbackBounds))
        val bounded = editorIn(dialog.window!!.decorView)
        val editorBounds = Rect()
        check(bounded.getGlobalVisibleRect(editorBounds))
        for (action in listOf("取消", "发送")) {
            val buttonBounds = Rect()
            check(button(action).getGlobalVisibleRect(buttonBounds))
            check(!Rect.intersects(feedbackBounds, buttonBounds)) { "Text validation obscures a dialog action" }
            check(editorBounds.centerY() in buttonBounds.top until buttonBounds.bottom &&
                !Rect.intersects(editorBounds, buttonBounds)) { "$action must sit alongside the editor" }
        }
        bounded.setText("第一行\n第二行")
        check(!feedback.isShown)
        button("发送").performClick()
        check(dialog.isShowing && commits.size == 1)
        check(feedback.isShown && feedback.text.toString() == "请去掉换行或不支持的字符。")
        bounded.setText("取消的输入")
        check(!feedback.isShown)
    }
    instrumentation.waitForIdleSync()
    instrumentation.uiAutomation.waitForIdle(350, 5_000)
    // The keyboard is a separate window. A child can fit the dialog and still be covered on screen.
    instrumentation.awaitUi("The draft and both actions fit above the keyboard") {
        val root = requireNotNull(dialog.window).decorView
        val editor = editorIn(root)
        check(editor.text.toString() == "取消的输入")
        val display = Rect()
        root.getWindowVisibleDisplayFrame(display)
        val position = IntArray(2)
        val bounds = Rect()
        root.hasWindowFocus() && !root.isLayoutRequested && listOf(editor, button("取消"), button("发送")).all { control ->
            control.getLocationOnScreen(position)
            control.getGlobalVisibleRect(bounds) && bounds.width() == control.width && bounds.height() == control.height &&
                display.contains(position[0], position[1], position[0] + control.width, position[1] + control.height)
        }
    }
    val files = requireNotNull(instrumentation.targetContext.getExternalFilesDir(null))
    instrumentation.saveUiScreenshot(files.resolve("lunet-ime-composer.png"))
    instrumentation.onMainChecked("Cancel IME and reject closed JNI generations") {
        button("取消").performClick()
        check(!dialog.isShowing && commits.size == 1)
        for (operation in listOf<() -> Unit>(
            { NativeBridge.commitText(0, "closed") },
            { NativeBridge.readClipboard(0) },
            { NativeBridge.writeClipboard(0, "closed") },
        )) {
            check(runCatching(operation).exceptionOrNull() is IllegalStateException)
        }
        activity.finish()
    }
}
