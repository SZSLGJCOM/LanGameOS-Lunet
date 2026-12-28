package com.langame.lunet

import android.Manifest
import android.app.Activity
import android.app.Dialog
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.Color
import android.text.InputType
import android.view.Gravity
import android.view.TextureView
import android.view.View
import android.view.inputmethod.EditorInfo
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import java.util.concurrent.ExecutorService
import java.util.LinkedHashMap
import java.util.concurrent.atomic.AtomicBoolean

/** Dismissal fences one bounded attempt; reopening cannot enqueue unbounded network work. */
internal class NearbyHostPicker(private val activity: Activity, private val store: GrantStore,
    private val worker: ExecutorService,
    private val accepted: (NearbyGrant, List<SavedHost>) -> Unit) : AutoCloseable {
    private var dialog: Dialog? = null
    private var progress: ProgressBar? = null
    private var retry: Button? = null
    private var cancelled = AtomicBoolean(true)
    private val working = AtomicBoolean()
    private var scanner: NearbyQrScanner? = null
    private var pendingCamera: (() -> Unit)? = null

    fun show() {
        close()
        val cancellation = AtomicBoolean(false); cancelled = cancellation
        val content = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(12), 0, dp(12), 0)
        }
        val scanButton = LunetStyle.compactButton(LunetStyle.button(activity, HomeUiText.scanQr) {})
        val discoveryStatus = LunetStyle.text(activity, HomeUiText.discoveringHosts, 13f, LunetStyle.secondary).apply {
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
        content.addView(LinearLayout(activity).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(scanButton, LinearLayout.LayoutParams(-2, -2).apply { marginEnd = dp(12) })
            addView(discoveryStatus, LinearLayout.LayoutParams(0, -2, 1f))
        })
        val scanPreview = TextureView(activity).apply { visibility = View.GONE; contentDescription = HomeUiText.scanPreview }
        content.addView(scanPreview, LinearLayout.LayoutParams(-1, activity.dp(200)).apply {
            topMargin = activity.dp(8); bottomMargin = activity.dp(8)
        })
        val verifyHint = uiText(R.string.stream_verify_hint)
        val status = LunetStyle.text(activity, verifyHint, 14f, LunetStyle.secondary).apply {
            setLineSpacing(dp(3).toFloat(), 1f)
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
        content.addView(status)
        val savedDevices = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
        val foundDevices = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
        content.addView(savedDevices)
        content.addView(foundDevices)
        val endpointInput = LunetStyle.input(activity, uiText(R.string.stream_endpoint_hint)).apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_ACTION_NEXT
            contentDescription = uiText(R.string.stream_endpoint_label)
        }
        val fingerprintInput = LunetStyle.input(activity, uiText(R.string.stream_fingerprint_hint)).apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            contentDescription = uiText(R.string.stream_fingerprint)
        }
        content.addView(endpointInput, LinearLayout.LayoutParams(-1, -2).apply { topMargin = activity.dp(12) })
        content.addView(fingerprintInput, LinearLayout.LayoutParams(-1, -2).apply { topMargin = activity.dp(8) })
        val indicator = ProgressBar(activity, null, android.R.attr.progressBarStyleHorizontal).apply {
            isIndeterminate = true; visibility = View.GONE
            indeterminateTintList = android.content.res.ColorStateList.valueOf(LunetStyle.foreground)
        }
        progress = indicator
        fun stopScan() {
            scanner?.close(); scanner = null; pendingCamera = null
            if (scanPreview.visibility == View.VISIBLE) {
                scanPreview.visibility = View.GONE
                scanButton.text = HomeUiText.scanQr
                status.text = verifyHint
                status.setTextColor(LunetStyle.secondary)
            }
        }
        fun warn(message: String) { stopScan(); status.text = message; status.setTextColor(LunetStyle.warning) }
        scanButton.setOnClickListener {
            if (scanner != null || pendingCamera != null) { stopScan(); return@setOnClickListener }
            withCamera(cancellation, ::warn) {
                scanButton.text = HomeUiText.stopScan
                scanPreview.visibility = View.VISIBLE
                status.text = HomeUiText.scanHint; status.setTextColor(LunetStyle.foreground)
                scanner = NearbyQrScanner(activity, scanPreview, cancellation, found = { parsed ->
                    stopScan()
                    endpointInput.setText(parsed.endpoints.first())
                    fingerprintInput.setText(parsed.fingerprint)
                    status.setTextColor(LunetStyle.foreground)
                    val host = DiscoveredHost(parsed.name ?: parsed.endpoints.first(), parsed.endpoints.first(), parsed.fingerprint)
                    if (!pair(host, cancellation, status)) status.text = uiText(R.string.stream_closing_previous)
                }, rejected = { message ->
                    status.text = message; status.setTextColor(LunetStyle.warning)
                }, failed = ::warn).also { it.start() }
            }
        }
        val pairButton = LunetStyle.button(activity, uiText(R.string.action_continue)) {
            stopScan() // One pairing source at a time; the camera is not needed while confirming.
            try {
                val input = endpointInput.text.toString().trim()
                val host = if (input.startsWith("lunet:", ignoreCase = true)) {
                    val parsed = NearbyPairingUri.parse(input)
                    endpointInput.setText(parsed.endpoints.first())
                    fingerprintInput.setText(parsed.fingerprint)
                    DiscoveredHost(parsed.name ?: parsed.endpoints.first(), parsed.endpoints.first(), parsed.fingerprint)
                } else {
                    val endpoint = NearbyPairingUri.endpoint(input)
                    val fingerprint = fingerprintInput.text.toString().trim().let {
                        if (it.startsWith("sha256:", true)) it.substring(7) else it
                    }.filterNot { it == ' ' || it == ':' }
                    DiscoveredHost(endpoint, endpoint, NearbyPairingUri.fingerprint(fingerprint))
                }
                status.setTextColor(LunetStyle.foreground)
                if (!pair(host, cancellation, status)) {
                    status.text = uiText(R.string.stream_closing_previous)
                }
            } catch (failure: Exception) {
                status.text = failure.message ?: uiText(R.string.stream_invalid_pairing)
                status.setTextColor(LunetStyle.warning)
            }
        }
        retry = pairButton
        content.addView(LinearLayout(activity).apply {
            gravity = Gravity.END or Gravity.CENTER_VERTICAL
            addView(LunetStyle.compactButton(LunetStyle.button(activity, uiText(R.string.action_cancel), ::close)))
            addView(LunetStyle.compactButton(pairButton, primary = true),
                LinearLayout.LayoutParams(-2, -2).apply { marginStart = dp(8) })
        }, LinearLayout.LayoutParams(-1, -2).apply { topMargin = activity.dp(8) })
        val sheet = LunetSheet(activity, uiText(R.string.stream_pick_host), compact = true).view(indicator).view(content)
        dialog = sheet.show().also { it.setOnDismissListener { cancellation.set(true); stopScan() } }
        submit(cancellation, status, uiText(R.string.stream_read_hosts)) {
            val hosts = store.hosts()
            ui(cancellation) {
                if (hosts.isNotEmpty()) savedDevices.addView(LunetStyle.text(activity, HomeUiText.savedHosts, 14f))
                hosts.forEach { host ->
                    savedDevices.addView(hostRow(host.name, host.endpoint) {
                        if (!submit(cancellation, status, uiText(R.string.stream_choose_host)) {
                            deliver(store.select(host.id), store.hosts(), cancellation)
                        }) status.text = uiText(R.string.stream_closing_previous)
                    })
                }
            }
        }
        worker.execute {
            val found = LinkedHashMap<String, NearbyPairingUri>()
            try {
                NearbyLanDiscovery.probe(cancellation) { parsed ->
                    if (found.put(parsed.fingerprint, parsed) != null) return@probe
                    ui(cancellation) {
                        if (foundDevices.childCount == 0) {
                            foundDevices.addView(LunetStyle.text(activity, HomeUiText.lanHosts, 14f))
                        }
                        foundDevices.addView(hostRow(parsed.name, parsed.endpoints.first()) {
                            stopScan()
                            val host = DiscoveredHost(
                                parsed.name ?: parsed.endpoints.first(),
                                parsed.endpoints.first(),
                                parsed.fingerprint,
                            )
                            endpointInput.setText(parsed.endpoints.first())
                            fingerprintInput.setText(parsed.fingerprint)
                            if (!pair(host, cancellation, status)) {
                                status.text = uiText(R.string.stream_closing_previous)
                            }
                        })
                        discoveryStatus.visibility = View.GONE
                    }
                }
                ui(cancellation) {
                    if (!cancellation.get() && found.isEmpty()) {
                        discoveryStatus.text = HomeUiText.noLanHosts
                    } else if (found.isNotEmpty()) {
                        discoveryStatus.visibility = View.GONE
                    }
                }
            } catch (failure: Exception) {
                ui(cancellation) {
                    if (found.isEmpty()) {
                        discoveryStatus.text = failure.message ?: HomeUiText.noLanHosts
                    }
                }
            }
        }
    }

    private fun hostRow(name: String?, endpoint: String, choose: () -> Unit): Button {
        val label = if (name.isNullOrBlank() || name == endpoint) endpoint else "$name · $endpoint"
        return LunetStyle.glyph(LunetStyle.button(activity, label, choose), R.drawable.ic_display, primary = false).apply {
            gravity = Gravity.START or Gravity.CENTER_VERTICAL
            background = LunetStyle.interactive(activity, Color.TRANSPARENT, 12, borderColor = Color.TRANSPARENT)
            setPadding(dp(8), dp(6), dp(8), dp(6))
        }
    }

    /** Camera access is asked for only when the user taps scan. A denial or a device without a
     * camera only explains itself; LAN results and pasting stay usable in the same sheet. */
    private fun withCamera(cancellation: AtomicBoolean, unavailable: (String) -> Unit, start: () -> Unit) {
        if (!activity.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)) {
            unavailable(HomeUiText.scanNoCamera); return
        }
        if (activity.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) { start(); return }
        val preferences = activity.getSharedPreferences("permissions", Context.MODE_PRIVATE)
        if (preferences.getBoolean("cameraRequested", false) &&
            !activity.shouldShowRequestPermissionRationale(Manifest.permission.CAMERA)) {
            unavailable(HomeUiText.scanCameraBlocked); return
        }
        preferences.edit().putBoolean("cameraRequested", true).apply()
        pendingCamera = {
            when {
                cancellation.get() || activity.isDestroyed -> Unit
                activity.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED -> start()
                else -> unavailable(HomeUiText.scanCameraDenied)
            }
        }
        activity.requestPermissions(arrayOf(Manifest.permission.CAMERA), CAMERA_REQUEST)
    }

    /** MainActivity forwards permission results; only the request made by this sheet is consumed. */
    fun permissionResult(requestCode: Int): Boolean {
        if (requestCode != CAMERA_REQUEST) return false
        val proceed = pendingCamera
        pendingCamera = null
        proceed?.invoke()
        return true
    }

    private fun pair(host: DiscoveredHost, cancellation: AtomicBoolean, status: TextView): Boolean =
        submit(cancellation, status, uiText(R.string.stream_pair)) {
            val saved = store.hosts().firstOrNull { it.id == host.fingerprint }
            if (saved != null) {
                deliver(store.select(saved.id, host.endpoint), store.hosts(), cancellation)
                return@submit
            }
            val identity = store.deviceIdentity()
            ui(cancellation) { status.text = uiText(R.string.stream_contacting, host.name) }
            if (cancellation.get()) return@submit
            val reply = NearbyControl.call(NearbyControl.request("pair", host, identity))
            val requestId = reply.getString("requestId")
            val code = reply.getString("confirmationCode")
            require(code.length == 32 && code.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' }) { uiText(R.string.stream_verification_invalid) }
            ui(cancellation) {
                status.text = uiText(R.string.stream_verification_code, code.chunked(4).joinToString(" "), host.name)
                status.post { status.requestRectangleOnScreen(android.graphics.Rect(0, 0, status.width, status.height)) }
            }
            val deadline = System.nanoTime() + 120_000_000_000L
            var state = reply.getString("status")
            while (state == "pending" && !cancellation.get() && System.nanoTime() < deadline) {
                Thread.sleep(1_000)
                if (cancellation.get()) return@submit
                state = NearbyControl.call(NearbyControl.request("confirm", host, identity)
                    .put("requestId", requestId)).getString("status")
            }
            if (cancellation.get()) return@submit
            check(state == "approved") { if (state == "rejected") uiText(R.string.stream_rejected) else uiText(R.string.stream_timed_out) }
            val bytes = NearbyControl.pairedIdentity(host, identity)
            val grant = try {
                if (cancellation.get()) return@submit
                store.saveGrant(bytes, host.name)
            } finally { bytes.fill(0) }
            val hosts = store.hosts()
            deliver(grant, hosts, cancellation)
        }

    private fun deliver(grant: NearbyGrant, hosts: List<SavedHost>, cancellation: AtomicBoolean) {
        activity.runOnUiThread {
            if (cancellation.get() || activity.isDestroyed) grant.close()
            else { dialog?.dismiss(); accepted(grant, hosts) }
        }
    }

    private fun submit(cancellation: AtomicBoolean, status: TextView, stage: String, operation: () -> Unit): Boolean {
        if (!working.compareAndSet(false, true)) return false
        progress?.visibility = View.VISIBLE; retry?.isEnabled = false
        try {
            worker.execute {
                try { if (!cancellation.get()) operation() }
                catch (failure: Exception) { ui(cancellation) {
                    status.text = uiText(R.string.stream_stage_incomplete, stage, failure.message ?: uiText(R.string.stream_retry_later))
                    status.setTextColor(LunetStyle.warning)
                } }
                finally {
                    working.set(false)
                    ui(cancellation) { progress?.visibility = View.GONE; retry?.isEnabled = true }
                }
            }
        } catch (failure: Exception) { working.set(false); throw failure }
        return true
    }

    private fun ui(cancellation: AtomicBoolean, action: () -> Unit) {
        activity.runOnUiThread { if (!cancellation.get() && !activity.isDestroyed) action() }
    }
    override fun close() {
        cancelled.set(true); pendingCamera = null; scanner?.close(); scanner = null
        dialog?.dismiss(); dialog = null
    }

    private companion object { const val CAMERA_REQUEST = 7402 }
}
