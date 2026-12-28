package com.langame.lunet

import android.app.Instrumentation
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import java.util.concurrent.Callable
import java.util.concurrent.ExecutionException
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException

/** Keep UI assertions on the instrumentation failure path, with a bounded wait. */
internal fun <T> Instrumentation.onMainChecked(description: String, action: () -> T): T =
    onMainCheckedAt(SystemClock.uptimeMillis(), description, action)

internal fun <T> Instrumentation.onMainCheckedAt(uptime: Long, description: String, action: () -> T): T {
    check(Looper.myLooper() != Looper.getMainLooper()) { "UI checks must be awaited off the main thread" }
    val handler = Handler(Looper.getMainLooper())
    val task = FutureTask(Callable(action))
    check(handler.postAtTime(task, uptime)) { "$description could not be posted to the main thread" }
    try {
        return task.get(10, TimeUnit.SECONDS)
    } catch (failure: ExecutionException) {
        throw IllegalStateException("$description failed", failure.cause ?: failure)
    } catch (failure: TimeoutException) {
        throw IllegalStateException("$description exceeded the 10-second main-thread deadline", failure)
    } finally {
        handler.removeCallbacks(task)
        task.cancel(false)
    }
}
