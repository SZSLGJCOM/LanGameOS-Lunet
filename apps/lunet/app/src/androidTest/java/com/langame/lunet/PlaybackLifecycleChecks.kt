package com.langame.lunet

import android.content.Context
import android.content.Intent
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/** Controlled owners exercise lifecycle policy; they never claim actual codec or Surface evidence. */
internal fun verifyPlaybackLifecycle(context: Context): Int {
    verifyConnectionIntentCancellation()
    verifyOneShotDirectRequest(context)
    verifyQueuedOwnerReplacement()
    verifyPreparationQuarantine()
    verifyCleanupQuarantine()
    verifyHandoffTimeout()
    verifyActivityOwnerHandoff()
    return 7
}

private fun verifyConnectionIntentCancellation() {
    val request = PlaybackRequest()
    val loadingRevision = request.revision()
    request.stop()
    check(!request.connectIfCurrent(loadingRevision) && !request.requested) {
        "A late imported host restarted explicitly stopped playback"
    }
    val pendingRevision = request.revision()
    request.connect()
    request.stop()
    check(!request.connectIfCurrent(pendingRevision) && !request.requested) {
        "An obsolete direct request overrode a newer connect/disconnect sequence"
    }
    check(request.connectIfCurrent(request.revision()) && request.requested)

    val manual = PlaybackRequest()
    val beforeLoad = manual.revision()
    manual.connect()
    check(!manual.connectIfCurrent(beforeLoad) && manual.requested) {
        "A late direct result cleared the user's newer explicit connect"
    }
    manual.stop()
    check(!manual.connectIfCurrent(beforeLoad) && !manual.requested) {
        "A connect during loading could not subsequently be cancelled"
    }
}

private fun verifyOneShotDirectRequest(context: Context) {
    val intent = Intent().putExtra("connectLocalHost", true)
    val recreatedIntent = Intent(intent)
    check(DebugLocalConnection.takeRequest(context, intent))
    check(!intent.hasExtra("connectLocalHost") && !DebugLocalConnection.takeRequest(context, intent)) {
        "A consumed debug request remained replayable"
    }
    check(!DebugLocalConnection.takeRequest(context, recreatedIntent, recreated = true)) {
        "Activity restoration replayed a deleted staging file"
    }
    check(!recreatedIntent.hasExtra("connectLocalHost"))
}

private fun verifyQueuedOwnerReplacement() {
    val worker = SurfacePlaybackWorker(SurfacePlaybackCoordinator())
    val entered = CountDownLatch(1)
    val allowRelease = CountDownLatch(1)
    val events = ConcurrentLinkedQueue<String>()
    try {
        check(worker.execute {
            entered.countDown()
            check(allowRelease.await(3, TimeUnit.SECONDS))
            events += "released"
        })
        check(entered.await(3, TimeUnit.SECONDS))
        check(worker.execute { events += "obsolete" })
        check(worker.execute { events += "replacement" })
        check(!worker.awaitIdle(0)) { "Queued or running work was reported idle" }
        allowRelease.countDown()
        check(worker.handoff(3_000)) { "An obsolete queued owner prevented successful Surface handoff" }
        check(events.toList() == listOf("released", "replacement")) {
            "Replacement acquired ownership before release, or obsolete work ran: $events"
        }
    } finally {
        allowRelease.countDown()
        worker.shutdown()
        worker.awaitIdle(3_000)
    }
}

private fun verifyPreparationQuarantine() {
    val worker = SurfacePlaybackWorker(SurfacePlaybackCoordinator())
    val entered = CountDownLatch(1)
    val allowFailure = CountDownLatch(1)
    val created = AtomicInteger()
    val configureFailure = IllegalStateException("configuration root")
    val releaseFailure = IllegalStateException("release root")
    try {
        check(worker.execute {
            entered.countDown()
            check(allowFailure.await(3, TimeUnit.SECONDS))
            prepareDecoderCandidates(listOf(
                DecoderCandidate("a", "a", SurfaceDecoderKind.HARDWARE, false),
                DecoderCandidate("b", "b", SurfaceDecoderKind.HARDWARE, false),
            ), cancelled = { false },
                create = { created.incrementAndGet(); Any() },
                configure = { _, _, _ -> throw configureFailure },
                start = { error("Failed configuration reached start") },
                release = { throw releaseFailure },
            )
        })
        check(entered.await(3, TimeUnit.SECONDS))
        check(worker.execute { created.incrementAndGet() })
        allowFailure.countDown()
        check(!worker.awaitIdle(3_000))
        val failure = requireNotNull(worker.failure())
        check(failure is SurfaceOwnershipFailure && failure.cause === configureFailure)
        check(failure.suppressed.any { it === releaseFailure })
        check(created.get() == 1 && !worker.execute { created.incrementAndGet() }) {
            "A queued or subsequent playback opened a codec after uncertain release"
        }
    } finally {
        allowFailure.countDown()
        worker.shutdown()
        worker.awaitIdle(3_000)
    }
}

private fun verifyCleanupQuarantine() {
    val worker = SurfacePlaybackWorker(SurfacePlaybackCoordinator())
    val codecFailure = IllegalStateException("codec-release")
    val callbackFailure = IllegalStateException("callback-release")
    try {
        check(worker.execute {
            worker.releaseResource("codec") { throw codecFailure }
            worker.releaseResource("callbacks") { throw callbackFailure }
        })
        check(!worker.awaitIdle(3_000))
        val failure = requireNotNull(worker.failure())
        check(failure.cause === codecFailure)
        check(failure.suppressed.any { it.cause === callbackFailure }) {
            "Secondary cleanup failure was lost"
        }
        check(!worker.execute { error("Quarantined owner ran new work") })
        check(!worker.handoff(0)) { "Failed cleanup was reported as a successful Surface handoff" }
    } finally { worker.shutdown() }
}

private fun verifyHandoffTimeout() {
    val worker = SurfacePlaybackWorker(SurfacePlaybackCoordinator())
    val entered = CountDownLatch(1)
    val allowRelease = CountDownLatch(1)
    val released = CountDownLatch(1)
    try {
        check(worker.execute {
            entered.countDown()
            try { check(allowRelease.await(3, TimeUnit.SECONDS)) } finally { released.countDown() }
        })
        check(entered.await(3, TimeUnit.SECONDS))
        check(!worker.handoff(10)) { "Surface destruction ignored a still-running owner" }
        val failure = requireNotNull(worker.failure())
        check(failure.message?.contains("10 ms") == true)
        check(!worker.execute { error("Timed-out owner accepted another codec") })
        allowRelease.countDown()
        check(released.await(3, TimeUnit.SECONDS))
        check(!worker.awaitIdle(3_000) && worker.failure() === failure) {
            "Late release silently reset the failed handoff"
        }
    } finally {
        allowRelease.countDown()
        worker.shutdown()
        worker.awaitIdle(3_000)
    }
}

private fun verifyActivityOwnerHandoff() {
    val coordinator = SurfacePlaybackCoordinator()
    val oldOwner = SurfacePlaybackWorker(coordinator)
    val reported = CountDownLatch(1)
    val newOwner = SurfacePlaybackWorker(coordinator) { reported.countDown() }
    val entered = CountDownLatch(1)
    val allowRelease = CountDownLatch(1)
    val startedReplacement = AtomicInteger()
    val releaseFailure = IllegalStateException("old Activity codec release failed")
    try {
        check(oldOwner.execute {
            entered.countDown()
            check(allowRelease.await(3, TimeUnit.SECONDS))
            oldOwner.releaseResource("codec") { throw releaseFailure }
        })
        check(entered.await(3, TimeUnit.SECONDS))
        oldOwner.shutdown()
        check(newOwner.execute { startedReplacement.incrementAndGet() })
        check(!newOwner.awaitIdle(0)) { "A new Activity bypassed its predecessor's running codec" }
        allowRelease.countDown()
        check(reported.await(3, TimeUnit.SECONDS)) { "Late failure from a destroyed Activity was invisible to its replacement" }
        check(!newOwner.awaitIdle(3_000))
        check(newOwner.failure()?.cause === releaseFailure && startedReplacement.get() == 0)
        check(!newOwner.execute { startedReplacement.incrementAndGet() })
    } finally {
        allowRelease.countDown()
        oldOwner.shutdown()
        newOwner.shutdown()
        oldOwner.awaitIdle(3_000)
        newOwner.awaitIdle(3_000)
    }
}
