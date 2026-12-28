package com.langame.lunet

import android.app.Activity
import android.graphics.ImageFormat
import android.graphics.Matrix
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.media.ImageReader
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.util.Size
import android.view.Surface
import android.view.TextureView
import java.util.concurrent.Executor
import java.util.concurrent.atomic.AtomicBoolean

/**
 * One camera session for the add-device sheet. Camera, session, reader and decoding live on a
 * private thread; [close] is idempotent and still releases a camera that finishes opening after
 * the sheet closed. A frame result only becomes a [NearbyPairingUri] through the same parser as a
 * pasted pairing string, and [found] runs at most once.
 */
internal class NearbyQrScanner(
    private val activity: Activity,
    private val preview: TextureView,
    private val cancellation: AtomicBoolean,
    private val found: (NearbyPairingUri) -> Unit,
    private val rejected: (String) -> Unit,
    private val failed: (String) -> Unit,
) : AutoCloseable {
    private val thread = HandlerThread("lunet-qr-scan").apply { start() }
    private val handler = Handler(thread.looper)
    private val stopped = AtomicBoolean()
    private val decoder = NearbyQrDecoder()
    // Owned by [thread].
    private var opening = false
    private var device: CameraDevice? = null
    private var session: CameraCaptureSession? = null
    private var reader: ImageReader? = null
    private var previewSurface: Surface? = null
    private var frame = ByteArray(0)
    private var lastRejected: String? = null

    fun start() {
        if (preview.isAvailable) open(requireNotNull(preview.surfaceTexture))
        preview.surfaceTextureListener = object : TextureView.SurfaceTextureListener {
            override fun onSurfaceTextureAvailable(texture: SurfaceTexture, width: Int, height: Int) = open(texture)
            override fun onSurfaceTextureSizeChanged(texture: SurfaceTexture, width: Int, height: Int) {}
            override fun onSurfaceTextureDestroyed(texture: SurfaceTexture): Boolean { close(); return true }
            override fun onSurfaceTextureUpdated(texture: SurfaceTexture) {}
        }
    }

    private fun open(texture: SurfaceTexture) {
        val rotation = displayDegrees()
        handler.post {
            if (stopped.get() || opening || device != null) return@post
            try {
                val manager = activity.getSystemService(CameraManager::class.java)
                val choice = select(manager) ?: return@post fail(HomeUiText.scanNoCamera)
                val size = choice.size
                texture.setDefaultBufferSize(size.width, size.height)
                activity.runOnUiThread { if (!stopped.get()) preview.setTransform(transform(size, choice.sensorDegrees, rotation)) }
                val images = ImageReader.newInstance(size.width, size.height, ImageFormat.YUV_420_888, 2)
                reader = images
                images.setOnImageAvailableListener({ decode(it) }, handler)
                opening = true
                manager.openCamera(choice.id, object : CameraDevice.StateCallback() {
                    override fun onOpened(camera: CameraDevice) {
                        opening = false
                        device = camera
                        if (stopped.get()) release() else configure(camera, texture, images)
                    }
                    override fun onDisconnected(camera: CameraDevice) = ended(camera, HomeUiText.scanCameraFailed)
                    override fun onError(camera: CameraDevice, error: Int) = ended(camera, HomeUiText.scanCameraFailed)
                }, handler)
            } catch (_: SecurityException) {
                opening = false; fail(HomeUiText.scanCameraDenied) // Revoked between check and open.
            } catch (_: Exception) {
                opening = false; fail(HomeUiText.scanCameraFailed)
            }
            if (stopped.get() && !opening) release()
        }
    }

    private fun configure(camera: CameraDevice, texture: SurfaceTexture, images: ImageReader) {
        val surface = Surface(texture).also { previewSurface = it }
        val callback = object : CameraCaptureSession.StateCallback() {
            override fun onConfigured(configured: CameraCaptureSession) {
                if (stopped.get()) { configured.close(); return }
                session = configured
                try {
                    val request = camera.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                        addTarget(surface); addTarget(images.surface)
                        set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
                    }.build()
                    configured.setRepeatingRequest(request, null, handler)
                } catch (_: Exception) { fail(HomeUiText.scanCameraFailed) }
            }
            override fun onConfigureFailed(failedSession: CameraCaptureSession) = fail(HomeUiText.scanCameraFailed)
        }
        try {
            camera.createCaptureSession(SessionConfiguration(SessionConfiguration.SESSION_REGULAR,
                listOf(OutputConfiguration(surface), OutputConfiguration(images.surface)),
                Executor { handler.post(it) }, callback))
        } catch (_: Exception) { fail(HomeUiText.scanCameraFailed) }
    }

    private fun decode(images: ImageReader) {
        val image = try { images.acquireLatestImage() } catch (_: IllegalStateException) { null } ?: return
        val text = try {
            if (stopped.get() || cancellation.get()) null else {
                // YUV_420_888 guarantees a pixel stride of 1 for the Y plane.
                val plane = image.planes[0]
                val buffer = plane.buffer
                val length = buffer.remaining()
                if (frame.size < length) frame = ByteArray(length)
                buffer.get(frame, 0, length)
                if (length < plane.rowStride * (image.height - 1) + image.width) null
                else decoder.decode(frame, plane.rowStride, image.width, image.height)
            }
        } finally { image.close() }
        if (text == null) return
        val parsed = try { NearbyPairingUri.scanned(text) } catch (failure: Exception) {
            // Keep scanning: the user may be pointing at a different code first. Report each payload once.
            if (text != lastRejected) {
                lastRejected = text
                val message = failure.message ?: HomeUiText.scanNotPairing
                ui { rejected(message) }
            }
            return
        }
        close()
        ui { found(parsed) }
    }

    private fun ended(camera: CameraDevice, message: String) {
        opening = false
        if (device == null) device = camera
        if (stopped.get()) release() else fail(message)
    }

    private fun fail(message: String) {
        val first = !stopped.get()
        close()
        if (first) ui { failed(message) }
    }

    override fun close() {
        if (!stopped.compareAndSet(false, true)) return
        handler.post(::release)
    }

    /** Runs on [thread]. Waits for a pending open so its device is closed, never orphaned. */
    private fun release() {
        session?.close(); session = null
        device?.close(); device = null
        reader?.close(); reader = null
        previewSurface?.release(); previewSurface = null
        if (!opening) thread.quitSafely()
    }

    private fun ui(action: () -> Unit) {
        activity.runOnUiThread { if (!cancellation.get() && !activity.isDestroyed) action() }
    }

    private class Choice(val id: String, val size: Size, val sensorDegrees: Int, val back: Boolean)

    /** Prefers a back camera; a front or external one still works for a screen across the desk. */
    private fun select(manager: CameraManager): Choice? {
        val cameras = manager.cameraIdList.mapNotNull { id ->
            val characteristics = manager.getCameraCharacteristics(id)
            val map = characteristics.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP) ?: return@mapNotNull null
            val previewSizes = map.getOutputSizes(SurfaceTexture::class.java)?.toSet().orEmpty()
            val sizes = map.getOutputSizes(ImageFormat.YUV_420_888).orEmpty().filter { it in previewSizes }
            // 720p is enough for a console QR code at arm's length and keeps decode time low.
            val size = sizes.filter { it.width <= 1280 && it.height <= 720 }.maxByOrNull { it.width * it.height }
                ?: sizes.minByOrNull { it.width * it.height } ?: return@mapNotNull null
            Choice(id, size, characteristics.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 0,
                characteristics.get(CameraCharacteristics.LENS_FACING) == CameraCharacteristics.LENS_FACING_BACK)
        }
        return cameras.firstOrNull { it.back } ?: cameras.firstOrNull()
    }

    /** The camera draws upright for the device's natural orientation, stretched to the view.
     * Undo the stretch, rotate to the current display rotation and centre-crop to fill. */
    private fun transform(size: Size, sensorDegrees: Int, displayDegrees: Int): Matrix {
        val width = preview.width.toFloat(); val height = preview.height.toFloat()
        if (width <= 0f || height <= 0f) return Matrix()
        val (naturalWidth, naturalHeight) = if (sensorDegrees % 180 == 90) size.height to size.width else size.width to size.height
        val (shownWidth, shownHeight) = if (displayDegrees % 180 == 90) naturalHeight to naturalWidth else naturalWidth to naturalHeight
        val scale = maxOf(width / shownWidth, height / shownHeight)
        return Matrix().apply {
            setScale(naturalWidth * scale / width, naturalHeight * scale / height, width / 2, height / 2)
            postRotate(-displayDegrees.toFloat(), width / 2, height / 2)
        }
    }

    private fun displayDegrees(): Int {
        val rotation = if (Build.VERSION.SDK_INT >= 30) activity.display?.rotation ?: Surface.ROTATION_0
            else @Suppress("DEPRECATION") activity.windowManager.defaultDisplay.rotation
        return when (rotation) { Surface.ROTATION_90 -> 90; Surface.ROTATION_180 -> 180; Surface.ROTATION_270 -> 270; else -> 0 }
    }
}
