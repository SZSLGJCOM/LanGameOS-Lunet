package com.langame.lunet

import java.util.concurrent.Executor
import java.util.concurrent.FutureTask
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference

/** One selected Steam still, after the home has settled. Main thread only; no trailer lookup. */
internal class HeroArtPrefetch(
    private val clock: HeroClock,
    private val allowed: () -> Boolean,
    private val warm: (String) -> AutoCloseable,
) {
    private var key: String? = null
    private var pending: Runnable? = null
    private var work: AutoCloseable? = null
    private var launching = false
    private var generation = 0

    fun select(appId: String?) {
        val next = appId?.takeIf { !launching && allowed() }
        if (next == key) return
        cancel()
        key = next ?: return
        val gen = generation
        val task = Runnable {
            if (gen != generation) return@Runnable
            pending = null
            if (launching || !allowed()) { key = null; return@Runnable }
            if (key == next) {
                // A failed warm never changes the normal image or starts a retry loop.
                val started = runCatching { warm(next) }.getOrNull()
                if (gen == generation) work = started else started?.close()
            }
        }
        pending = task
        clock.postDelayed(700L, task)
    }

    fun cancel() {
        generation++
        pending?.let(clock::cancel)
        pending = null
        key = null
        work?.close()
        work = null
    }

    /** Never joins an I/O task. A new focus/resume is needed before speculative work resumes. */
    fun launch() { launching = true; cancel() }
    fun resume() { launching = false }
}

/** Separate speculative I/O from the existing foreground queue; foreground never waits for it. */
internal class CoverArtWork(private val foreground: Executor, private val background: Executor) {
    private val foregroundCount = AtomicInteger()
    private val speculative = AtomicReference<AutoCloseable?>()

    fun cancelPrefetch() { speculative.getAndSet(null)?.close() }

    fun execute(load: () -> Unit) {
        foregroundCount.incrementAndGet()
        cancelPrefetch()
        try {
            foreground.execute {
                try { load() } finally { foregroundCount.decrementAndGet() }
            }
        } catch (failure: RejectedExecutionException) {
            foregroundCount.decrementAndGet()
            throw failure
        }
    }

    fun prefetch(load: (cancelled: () -> Boolean) -> Unit): AutoCloseable {
        val cancelled = AtomicBoolean()
        val task = FutureTask {
            val stopped = { cancelled.get() || Thread.currentThread().isInterrupted || foregroundCount.get() != 0 }
            try { if (!stopped()) load(stopped) } catch (_: Exception) { /* Optional art only. */ }
            Unit
        }
        val handle = AutoCloseable {
            cancelled.set(true)
            task.cancel(true)
            (background as? ThreadPoolExecutor)?.remove(task)
        }
        speculative.getAndSet(handle)?.close()
        try { background.execute(task) } catch (_: RejectedExecutionException) { handle.close() }
        return handle
    }
}
