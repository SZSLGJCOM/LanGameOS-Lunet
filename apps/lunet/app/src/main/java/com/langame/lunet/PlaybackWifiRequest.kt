package com.langame.lunet

import android.content.Context
import android.net.wifi.WifiManager

/** One playback worker owns this request. Android activates low-latency Wi-Fi
 * only while connected to an AP, with the app foreground and the screen on.
 * A held request does not prove driver support or a measured latency reduction. */
internal class PlaybackWifiRequest(private val context: Context) : AutoCloseable {
    private var lock: WifiManager.WifiLock? = null
    private var attempted = false
    private var status = uiText(R.string.stream_wifi_idle)

    fun acquire() {
        check(!attempted) { "Wi-Fi playback request already used" }
        attempted = true
        try {
            val manager = context.applicationContext.getSystemService(WifiManager::class.java)
            if (manager == null) {
                status = uiText(R.string.stream_wifi_unavailable)
                return
            }
            val requested = manager.createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "Lunet:playback")
            requested.setReferenceCounted(false)
            // Retain ownership even if a vendor throws after granting the request;
            // finally must still release anything the system reports as held.
            lock = requested
            requested.acquire()
            status = if (requested.isHeld) uiText(R.string.stream_wifi_held)
                else uiText(R.string.stream_wifi_refused)
        } catch (failure: RuntimeException) {
            // This is a performance hint, not permission to receive media. Its
            // rejection stays visible without turning working Ethernet/Wi-Fi off.
            status = uiText(R.string.stream_wifi_failed, failure.javaClass.simpleName)
        }
    }

    fun details(): String = status

    override fun close() {
        val current = lock ?: return
        if (current.isHeld) current.release()
        lock = null
        status = uiText(R.string.stream_wifi_released)
    }
}
