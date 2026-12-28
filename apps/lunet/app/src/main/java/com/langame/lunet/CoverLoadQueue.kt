package com.langame.lunet

import java.io.IOException
import java.util.concurrent.Executor

/** Subscribers and queue order belong to the UI thread. A running read can outlive a view. */
internal class CoverLoadQueue<K : Any, T : Any>(
    private val io: Executor,
    private val main: Executor,
    private val newestFirst: Boolean,
    private val read: (K) -> T?,
    private val parallelism: Int = 1,
    private val remember: (K, T) -> Unit,
) {
    private val waiting = linkedMapOf<K, MutableList<(T?) -> Unit>>()
    private val running = mutableSetOf<K>()
    val busy get() = running.isNotEmpty()

    fun load(key: K, done: (T?) -> Unit): AutoCloseable {
        if (newestFirst) waiting.remove(key)?.let { waiting[key] = it }
        val subscribers = waiting.getOrPut(key) { mutableListOf() }
        subscribers.add(done)
        startNext()
        return AutoCloseable {
            subscribers.remove(done)
            if (subscribers.isEmpty() && waiting[key] === subscribers) waiting.remove(key)
        }
    }

    fun cancel() = waiting.clear()

    private fun startNext() {
        while (running.size < parallelism) {
            val key = if (newestFirst) waiting.keys.lastOrNull { it !in running }
                else waiting.keys.firstOrNull { it !in running }
            if (key == null) return
            running += key
            io.execute {
                val image = try {
                    read(key)
                } catch (_: IOException) {
                    null
                } catch (_: SecurityException) {
                    null
                }
                main.execute {
                    running.remove(key)
                    waiting.remove(key)?.let { subscribers ->
                        if (image != null) remember(key, image)
                        subscribers.toList().forEach { it(image) }
                    }
                    startNext()
                }
            }
        }
    }
}
