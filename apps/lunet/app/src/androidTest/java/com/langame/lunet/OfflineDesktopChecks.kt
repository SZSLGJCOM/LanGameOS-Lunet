package com.langame.lunet

import android.app.Instrumentation
import android.graphics.Bitmap
import android.graphics.PixelFormat
import android.media.ImageReader
import android.os.SystemClock
import android.util.Log
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference

/** Opt-in device check. Only the debug APK's own desktop store may be populated.
 * Use the actual guest and compositor with an app-owned surface, without screen capture
 * permissions, changes to device settings, a host PC, or input sent to Android. */
internal fun verifyOfflineDesktop(test: Instrumentation): String {
    val app = test.targetContext.applicationContext
    check(!sessionLive() && ComponentManager.desktopKit(app) != null) { "Requires an idle offline desktop build" }
    val games = GuestRuntimeFiles.defaultSteamDir(app)?.takeIf { File(it, "steamapps").isDirectory }
        ?.let { ComponentManager.steamLibrary(app, it).games.size }
    val installer = ComponentDesktopInstall(app)
    val finished = CountDownLatch(1)
    val outcome = AtomicReference<DesktopInstallState>()
    val watch = test.onMainChecked("Observe desktop setup") {
        installer.observe { state ->
            Log.i("LunetKdeCheck", "desktop=$state")
            when {
                DesktopInstallModel.autoInstall(state) -> installer.start()
                // This explicit check can also continue an installation paused by Activity.onStop.
                state is DesktopInstallState.NotInstalled && state.bundled && !state.discarded &&
                    state.downloadedBytes > 0 -> installer.start()
                state !is DesktopInstallState.Installing -> {
                    outcome.set(state)
                    finished.countDown()
                }
            }
        }
    }
    try {
        check(finished.await(600, TimeUnit.SECONDS)) { "Desktop setup timed out" }
        check(outcome.get() is DesktopInstallState.Ready) { "Desktop setup: ${outcome.get()}" }
    } finally {
        watch.close()
    }
    XkbData.install(app)
    GuestDns.publish(app)
    GuestLocaleEnv.apply(GuestLanguage.locale(app))
    val spec = PlaySessionNative.linuxGuestSpec(app, GuestSessionType.DESKTOP)
    val output = File(app.cacheDir, "offline-desktop-check-${SystemClock.elapsedRealtime()}")
    check(output.mkdir())
    Log.i("LunetKdeCheck", "Output ${output.name}")
    return ImageReader.newInstance(1280, 720, PixelFormat.RGBA_8888, 4).use { reader ->
        val handle = PlaySessionNative.start(spec, emptyArray(), reader.surface)
        check(handle != 0L)
        try {
            val start = SystemClock.elapsedRealtime()
            var readyAt = 0L
            var frames = 0
            var clickedAt = 0L
            var firstMs: Long? = null
            var latest: Bitmap? = null
            var desktop: Bitmap? = null
            while (SystemClock.elapsedRealtime() - start < 190_000) {
                val status = PlaySessionNative.status(handle)
                check(GuestLaunchStatus.failure(status) == null && GuestLaunchStatus.sessionEnd(status) == null) {
                    "Desktop stopped: ${status.takeLast(1400)}"
                }
                val now = SystemClock.elapsedRealtime()
                if (readyAt == 0L && GuestLaunchStatus.firstPresent(status)) {
                    check(GuestLaunchStatus.sessionKind(status) == "desktop")
                    check(File(app.filesDir, "guest/run/plasma-ready").isFile)
                    readyAt = now
                    firstMs = GuestLaunchStatus.firstPresentMs(status)
                }
                reader.acquireLatestImage()?.use { frame ->
                    frames++
                    // Plasma can paint once and then stay idle. Keep even the first frame after input.
                    val plane = frame.planes[0]
                    check(plane.pixelStride == 4)
                    val buffer = latest ?: Bitmap.createBitmap(plane.rowStride / 4, frame.height, Bitmap.Config.ARGB_8888)
                    buffer.copyPixelsFromBuffer(plane.buffer)
                    latest = buffer
                }
                if (readyAt != 0L && latest != null && clickedAt == 0L && now - readyAt >= 2500) {
                    desktop = saveFrame(checkNotNull(latest), File(output, "desktop.png"))
                    latest = null
                    NativeBridge.movePointerAbsolute(handle, 460, 320)
                    Thread.sleep(40)
                    NativeBridge.mouseButton(handle, 1, 0)
                    Thread.sleep(90)
                    NativeBridge.mouseButton(handle, 1, 1)
                    clickedAt = SystemClock.elapsedRealtime()
                }
                if (clickedAt != 0L && now - clickedAt >= 3000) {
                    val after = saveFrame(checkNotNull(latest) { "No frame after right click" }, File(output, "menu.png"))
                    check(frames > 1 && !after.sameAs(checkNotNull(desktop))) { "No visible response to right click" }
                    after.recycle()
                    desktop.recycle()
                    check(PlaySessionNative.requestLogout(handle))
                    val deadline = SystemClock.elapsedRealtime() + 12_000
                    while (SystemClock.elapsedRealtime() < deadline) {
                        reader.acquireLatestImage()?.close()
                        if (GuestLaunchStatus.sessionEnd(PlaySessionNative.status(handle)) != null) break
                        Thread.sleep(80)
                    }
                    val end = checkNotNull(GuestLaunchStatus.sessionEnd(PlaySessionNative.status(handle))) { "Logout timed out" }
                    return "KDE firstPresentMs=$firstMs frames=$frames end=$end steamGames=$games"
                }
                Thread.sleep(40)
            }
            error("No desktop present: ${PlaySessionNative.status(handle).takeLast(1200)}")
        } finally {
            PlaySessionNative.stop(handle)
        }
    }
}

private fun saveFrame(buffer: Bitmap, file: File): Bitmap {
    val visible = Bitmap.createBitmap(buffer, 0, 0, 1280, 720)
    file.outputStream().use { check(visible.compress(Bitmap.CompressFormat.PNG, 100, it)) }
    if (buffer !== visible) buffer.recycle()
    return visible
}
