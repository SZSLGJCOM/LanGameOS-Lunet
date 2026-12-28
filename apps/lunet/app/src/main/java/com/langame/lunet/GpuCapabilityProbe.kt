package com.langame.lunet

import android.opengl.EGL14
import android.opengl.GLES20
import android.util.Log

/** Result of [GpuCapabilityProbe.runAndLog]; raw explain stays in logcat, not in product copy. */
internal data class GpuProbeResult(
    val route: Int,
    val routeFailed: Boolean,
    val supportCode: Int,
)

/** Use Vulkan identity first and ask OpenGL ES only if Vulkan is unavailable. */
internal object GpuCapabilityProbe {
    private const val TAG = "GpuCapabilityProbe"

    fun bindNativeLibraryDir(context: android.content.Context) {
        runCatching { NativeBridge.setNativeLibraryDir(context.applicationInfo.nativeLibraryDir) }
            .onFailure { Log.w(TAG, "Native library path unavailable", it) }
        runCatching { NativeBridge.setComponentStoreDir(java.io.File(context.filesDir, "components").absolutePath) }
            .onFailure { Log.w(TAG, "Component store path unavailable", it) }
    }
    const val ROUTE_LOCAL = 0
    const val ROUTE_STREAM = 1
    const val ROUTE_NEEDS_COMPONENTS = 2
    const val ROUTE_NONE = 3

    private fun snapshot(
        context: android.content.Context,
        streamAvailable: Boolean,
        localReady: Boolean,
        preference: Int,
        devTier: String?,
    ): GpuProbeResult {
        bindNativeLibraryDir(context)
        // The first home screen check runs before LinuxSessionActivity.
        runCatching { GuestRuntimeFiles.ensureGuestDxvkSarekBundle(context) }
            .onFailure { Log.w(TAG, "Sarek asset unavailable", it) }
        fun sample(renderer: String?) =
            NativeBridge.gpuRouteSnapshot(renderer, streamAvailable, localReady, preference, devTier)
        val first = sample(null)
        val result = if (devTier == null && first[2] == 0) gpuName?.let(::sample) ?: first else first
        return GpuProbeResult(result[0], routeFailed = false, supportCode = result[1])
    }

    /** Log the selected route and support level from a single probe. */
    fun runAndLog(
        context: android.content.Context,
        streamAvailable: Boolean,
        localReady: Boolean,
        preference: Int = 0,
        devTier: String? = null,
    ): GpuProbeResult {
        val result = runCatching {
            snapshot(context, streamAvailable, localReady, preference, devTier)
        }.getOrElse {
            Log.w(TAG, "GPU probe failed", it)
            GpuProbeResult(ROUTE_NONE, routeFailed = true, supportCode = 0)
        }
        val route = result.route
        val routeName = when (route) {
            ROUTE_LOCAL -> "ROUTE_LOCAL"
            ROUTE_STREAM -> "ROUTE_STREAM"
            ROUTE_NEEDS_COMPONENTS -> "ROUTE_NEEDS_COMPONENTS"
            else -> "ROUTE_NONE"
        }
        // 1=Tested, 2=Untested, 0=Unsupported — never label Unsupported as NotTested.
        val support = when (result.supportCode) {
            1 -> "LocalSupport::Tested"
            2 -> "LocalSupport::Untested"
            else -> "LocalSupport::Unsupported"
        }
        val explain = runCatching { NativeBridge.gpuProbeExplain() }.getOrDefault("")
        Log.i(TAG, "App Probe $routeName code=$route $support")
        if (explain.isNotEmpty()) Log.i(TAG, "App Probe detail $explain")
        return result
    }

    /** Display name of this device's GPU (GL_RENDERER, e.g. "Mali-G710 MC10"); blocking, worker thread only. */
    val gpuName: String? by lazy { runCatching { glRenderer() }.getOrNull()?.trim()?.takeIf { it.isNotEmpty() } }

    /** GL_RENDERER from a 1x1 pbuffer context; only consulted when Vulkan is unavailable. */
    private fun glRenderer(): String? {
        val display = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY)
        if (display == EGL14.EGL_NO_DISPLAY || !EGL14.eglInitialize(display, null, 0, null, 0)) return null
        try {
            val configs = arrayOfNulls<android.opengl.EGLConfig>(1)
            val count = IntArray(1)
            val attributes = intArrayOf(EGL14.EGL_RENDERABLE_TYPE, EGL14.EGL_OPENGL_ES2_BIT,
                EGL14.EGL_SURFACE_TYPE, EGL14.EGL_PBUFFER_BIT, EGL14.EGL_NONE)
            if (!EGL14.eglChooseConfig(display, attributes, 0, configs, 0, 1, count, 0) || count[0] == 0) return null
            val config = configs[0]
            val context = EGL14.eglCreateContext(display, config, EGL14.EGL_NO_CONTEXT,
                intArrayOf(EGL14.EGL_CONTEXT_CLIENT_VERSION, 2, EGL14.EGL_NONE), 0)
            if (context == EGL14.EGL_NO_CONTEXT) return null
            val pbuffer = EGL14.eglCreatePbufferSurface(display, config,
                intArrayOf(EGL14.EGL_WIDTH, 1, EGL14.EGL_HEIGHT, 1, EGL14.EGL_NONE), 0)
            try {
                if (pbuffer == EGL14.EGL_NO_SURFACE || !EGL14.eglMakeCurrent(display, pbuffer, pbuffer, context)) return null
                return GLES20.glGetString(GLES20.GL_RENDERER)
            } finally {
                EGL14.eglMakeCurrent(display, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT)
                if (pbuffer != EGL14.EGL_NO_SURFACE) EGL14.eglDestroySurface(display, pbuffer)
                EGL14.eglDestroyContext(display, context)
            }
        } finally {
            EGL14.eglTerminate(display)
        }
    }
}
