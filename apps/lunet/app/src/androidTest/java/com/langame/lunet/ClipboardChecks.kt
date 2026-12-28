package com.langame.lunet

import android.app.Instrumentation
import android.content.ClipData
import android.content.ClipboardManager
import android.os.SystemClock
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference

/** Actual Android clipboard and lifecycle bridge; the remote endpoint is an explicit fixture. */
internal fun verifyClipboardBridge(instrumentation: Instrumentation) {
    val activity = launchProbeActivity(instrumentation)
    awaitFixtureForeground(instrumentation, activity)
    val remote = AtomicReference("主机内容🙂\n第二行")
    val pending = CountDownLatch(1)
    val complete = CountDownLatch(1)
    var delayed = false
    val session = object : RemoteClipboardSession {
        override fun sessionIdentity() = 7L
        override fun inputPermissions() = 8 // Clipboard works without keyboard or mouse grants.
        override fun readClipboard(generation: Long): String {
            check(generation == 7L)
            if (delayed) { pending.countDown(); check(complete.await(3, TimeUnit.SECONDS)) }
            return remote.get()
        }
        override fun writeClipboard(generation: Long, text: String) {
            check(generation == 7L); remote.set(text)
        }
    }
    var current: RemoteClipboardSession? = session
    lateinit var bridge: RemoteClipboard
    val clipboard = activity.getSystemService(ClipboardManager::class.java)
    fun awaitIdle() {
        val deadline = SystemClock.elapsedRealtime() + 3_000
        while (instrumentation.onMainChecked("Read clipboard operation state") { bridge.busy }) {
            check(SystemClock.elapsedRealtime() < deadline) { "Clipboard operation did not finish" }
            SystemClock.sleep(10)
        }
    }
    try {
        instrumentation.onMainChecked("Copy Android text to remote fixture") {
            bridge = RemoteClipboard(activity) { current }
            clipboard.setPrimaryClip(ClipData.newPlainText("Fixture", "手机中文🙂"))
            bridge.transfer(true)
        }
        awaitIdle()
        check(remote.get() == "手机中文🙂")
        remote.set("主机内容🙂\n第二行")
        instrumentation.onMainChecked("Copy remote fixture to Android clipboard") { bridge.transfer(false) }
        awaitIdle()
        instrumentation.onMainChecked("Verify Android clipboard") {
            check(clipboard.primaryClip?.getItemAt(0)?.text?.toString() == "主机内容🙂\n第二行")
            delayed = true
            bridge.transfer(false)
        }
        check(pending.await(3, TimeUnit.SECONDS))
        instrumentation.onMainChecked("Disconnect while clipboard is pending") {
            current = null
            clipboard.setPrimaryClip(ClipData.newPlainText("Fixture", "本机新内容"))
        }
        complete.countDown()
        awaitIdle()
        instrumentation.onMainChecked("Reject the departed session response") {
            check(clipboard.primaryClip?.getItemAt(0)?.text?.toString() == "本机新内容")
        }
    } finally {
        complete.countDown()
        instrumentation.onMainChecked("Close clipboard fixture") { bridge.close(); activity.finish() }
    }
}
