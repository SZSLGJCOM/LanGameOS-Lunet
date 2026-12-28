package com.langame.lunet

import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit

/** A release failure cannot be recovered by creating another codec on the same owner. */
internal class SurfaceOwnershipFailure(message: String, cause: Exception? = null) :
    IllegalStateException(message, cause)

/** Shared codec execution/health survives Activity recreation until process exit. */
internal class SurfacePlaybackCoordinator(private val processOwned: Boolean = false) {
    val monitor = Object()
    var failure: Exception? = null
    val owners = mutableMapOf<SurfacePlaybackWorker, (Exception) -> Unit>()
    val executor = ThreadPoolExecutor(1, 1, 30, TimeUnit.SECONDS,
        ArrayBlockingQueue<Runnable>(1), { task -> Thread(task, "lunet-surface") },
        ThreadPoolExecutor.AbortPolicy()).apply { allowCoreThreadTimeOut(true) }

    fun retireIfUnused() { if (!processOwned && owners.isEmpty()) executor.shutdown() }
}

private val processSurfacePlayback = SurfacePlaybackCoordinator(processOwned = true)

/** Local completion receipts on the process's single Surface execution lane. */
internal class SurfacePlaybackWorker(
    private val coordinator: SurfacePlaybackCoordinator = processSurfacePlayback,
    onFailure: (Exception) -> Unit = {},
) {
    private val monitor get() = coordinator.monitor
    private val tasks = mutableSetOf<PlaybackTask>()
    private var closed = false
    private val executor get() = coordinator.executor

    init { synchronized(monitor) { coordinator.owners[this] = onFailure } }

    fun failure(): Exception? = synchronized(monitor) { coordinator.failure }

    fun quarantine(cause: Exception) {
        val listeners = synchronized(monitor) {
            val existing = coordinator.failure
            if (existing != null) {
                if (existing !== cause && existing.suppressed.none { it === cause }) existing.addSuppressed(cause)
                emptyList()
            } else {
                coordinator.failure = cause
                coordinator.owners.values.toList()
            }
        }
        listeners.forEach { it(cause) }
    }

    fun releaseResource(name: String, action: () -> Unit) {
        try { action() } catch (releaseFailure: Exception) {
            val reason = releaseFailure.message ?: releaseFailure.javaClass.simpleName
            quarantine(SurfaceOwnershipFailure(uiText(R.string.video_resource_release_failed, name, reason), releaseFailure))
        }
    }

    fun execute(action: () -> Unit): Boolean {
        synchronized(monitor) {
            if (closed || coordinator.failure != null) return false
            // Only obsolete, not-yet-started work can be replaced. It has no resources.
            (executor.queue.poll() as? PlaybackTask)?.discard()
            val task = PlaybackTask(action)
            tasks += task
            try { executor.execute(task) } catch (rejected: Exception) {
                task.discard()
                throw rejected
            }
            return true
        }
    }

    private inner class PlaybackTask(private val action: () -> Unit) : Runnable {
        val owner get() = this@SurfacePlaybackWorker
        override fun run() {
            try {
                // Quarantine may have happened after this job was queued.
                if (failure() == null) action()
            } catch (unexpected: Exception) {
                quarantine(unexpected)
            } finally { discard() }
        }

        fun discard() = synchronized(monitor) {
            tasks.remove(this)
            monitor.notifyAll()
        }
    }

    /** No diagnostic task is enqueued: observing idle cannot discard a real replacement. */
    fun awaitIdle(timeoutMillis: Long): Boolean {
        require(timeoutMillis >= 0)
        val deadline = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(timeoutMillis)
        synchronized(monitor) {
            while (tasks.isNotEmpty()) {
                val remaining = deadline - System.nanoTime()
                if (remaining <= 0) return false
                TimeUnit.NANOSECONDS.timedWait(monitor, remaining)
            }
            return coordinator.failure == null
        }
    }

    /** SurfaceHolder requires teardown before return; a timeout remains an explicit failed handoff. */
    fun handoff(timeoutMillis: Long): Boolean {
        val released = try { awaitIdle(timeoutMillis) } catch (interrupted: InterruptedException) {
            Thread.currentThread().interrupt()
            quarantine(SurfaceOwnershipFailure(uiText(R.string.video_release_interrupted), interrupted))
            return false
        }
        if (!released && failure() == null) {
            quarantine(SurfaceOwnershipFailure(uiText(R.string.video_release_timeout, timeoutMillis)))
        }
        return released
    }

    fun shutdown() {
        synchronized(monitor) {
            closed = true
            for (queued in executor.queue.toList().filterIsInstance<PlaybackTask>()) {
                if (queued.owner === this && executor.remove(queued)) queued.discard()
            }
            coordinator.owners.remove(this)
            coordinator.retireIfUnused()
        }
    }
}
