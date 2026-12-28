package com.langame.lunet

import android.app.Activity
import android.app.Instrumentation
import android.content.Intent
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.system.Os
import android.system.OsConstants
import android.system.StructPollfd
import java.io.ByteArrayOutputStream

/** Shell launch avoids vendor background-start restrictions without changing device policy. */
internal fun launchProbeActivity(
    instrumentation: Instrumentation,
    uri: Uri? = null,
    connectLocalHost: Boolean = false,
): Activity {
    val component = "${instrumentation.targetContext.packageName}/${MainActivity::class.java.name}"
    val action = if (uri == null) Intent.ACTION_MAIN else Intent.ACTION_VIEW
    require(component.matches(Regex("[A-Za-z][A-Za-z0-9_.]*/[A-Za-z][A-Za-z0-9_.]*"))) {
        "Unexpected activity component"
    }
    require(action.matches(Regex("[A-Za-z][A-Za-z0-9_.]*"))) { "Unexpected activity action" }
    val mediaUri = uri?.toString()?.also {
        require(it.matches(Regex("content://media/(external|external_primary|internal)/video/media/[0-9]+"))) {
            "Surface probe requires its own numeric MediaStore video URI"
        }
    }
    // A fresh task ensures the monitor observes this launch, not a prior activity
    // receiving an intent that leaves the requested debug or media entry unused.
    val flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK or
        (if (uri == null) 0 else Intent.FLAG_GRANT_READ_URI_PERMISSION)
    // UiAutomationConnection uses Runtime.exec(String), which splits arguments
    // without interpreting shell quotes. Only validated, whitespace-free tokens
    // belong here; quotes would become part of the intent action/component/URI.
    val command = buildString {
        append("am start --user current -n $component -a $action -f $flags")
        if (mediaUri != null) append(" -d $mediaUri")
        if (connectLocalHost) append(" --ez connectLocalHost true")
    }
    val monitor = instrumentation.addMonitor(MainActivity::class.java.name, null, false)
    try {
        val output = readShellReceipt(instrumentation, command)
        check(!output.contains("Error:") && !output.contains("Exception")) { "Activity launch failed: $output" }
        val activity = instrumentation.waitForMonitorWithTimeout(monitor, 15_000)
            ?: error("MainActivity did not start within 15 seconds; shell receipt: $output")
        instrumentation.runOnMainSync {
            check(activity is MainActivity && activity.packageName == instrumentation.targetContext.packageName)
            check(activity.intent.action == action && activity.intent.data == uri) {
                "Activity monitor observed a different intent from the requested launch"
            }
        }
        awaitFixtureForeground(instrumentation, activity)
        return activity
    } finally { instrumentation.removeMonitor(monitor) }
}

internal fun readShellReceipt(instrumentation: Instrumentation, command: String): String {
    val descriptor = instrumentation.uiAutomation.executeShellCommand(command)
    ParcelFileDescriptor.AutoCloseInputStream(descriptor).use { input ->
        val readiness = StructPollfd().apply {
            fd = input.fd
            events = (OsConstants.POLLIN or OsConstants.POLLHUP or OsConstants.POLLERR).toShort()
        }
        val output = ByteArrayOutputStream()
        val buffer = ByteArray(4_096)
        val deadline = System.nanoTime() + 10_000_000_000L
        while (true) {
            val remainingMs = ((deadline - System.nanoTime()) / 1_000_000).toInt()
            check(remainingMs > 0) { "Activity launch command exceeded 10 seconds" }
            if (Os.poll(arrayOf(readiness), minOf(remainingMs, 500)) == 0) continue
            val count = input.read(buffer)
            if (count < 0) return output.toString(Charsets.UTF_8.name())
            check(output.size() + count <= 65_536) { "Activity launch receipt exceeded 64 KiB" }
            output.write(buffer, 0, count)
        }
    }
}

/** Exercise framework restoration of the original Intent, without relaunching a replacement task. */
internal fun recreateProbeActivity(instrumentation: Instrumentation, previous: Activity): Activity {
    val monitor = instrumentation.addMonitor(MainActivity::class.java.name, null, false)
    try {
        instrumentation.onMainChecked("recreate MainActivity") { previous.recreate() }
        val activity = instrumentation.waitForMonitorWithTimeout(monitor, 15_000)
            ?: error("MainActivity recreation exceeded 15 seconds")
        instrumentation.onMainChecked("verify recreated MainActivity") {
            check(activity is MainActivity && activity !== previous && previous.isDestroyed)
            check(!activity.intent.hasExtra("connectLocalHost")) { "Recreation retained a consumed direct request" }
        }
        awaitFixtureForeground(instrumentation, activity)
        return activity
    } finally { instrumentation.removeMonitor(monitor) }
}
