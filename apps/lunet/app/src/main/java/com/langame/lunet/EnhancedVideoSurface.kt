package com.langame.lunet

import android.graphics.SurfaceTexture
import android.hardware.DataSpace
import android.opengl.EGL14
import android.opengl.EGLConfig
import android.opengl.EGLContext
import android.opengl.EGLDisplay
import android.opengl.EGLSurface
import android.opengl.EGLExt
import android.opengl.GLES11Ext
import android.opengl.GLES20
import android.opengl.GLES30
import android.os.Build
import android.os.Handler
import android.view.Surface
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.atomic.AtomicBoolean

/** Owned by the existing video worker. Callbacks only signal availability; all EGL operations,
 * including destruction after the decoder is released, run on that same worker. No frame history,
 * pixel readback or application-side frame queue is retained. HDR never enters this 8-bit path. */
internal class EnhancedVideoSurface private constructor(private val output: Surface,
    private val target: VideoTarget, private val strength: Float, private val fsr1: Boolean = false) : AutoCloseable {
    private val owner = Thread.currentThread()
    private var display: EGLDisplay = EGL14.EGL_NO_DISPLAY
    private var context: EGLContext = EGL14.EGL_NO_CONTEXT
    private var window: EGLSurface = EGL14.EGL_NO_SURFACE
    private var texture = 0
    private var program = 0
    private var image: SurfaceTexture? = null
    private var input: Surface? = null
    private val available = AtomicBoolean()
    private val transform = FloatArray(16)
    private val dimension = IntArray(1)
    private val vertices = ByteBuffer.allocateDirect(8 * 4).order(ByteOrder.nativeOrder())
        .asFloatBuffer().apply { put(floatArrayOf(-1f, -1f, 1f, -1f, -1f, 1f, 1f, 1f)); position(0) }
    private var position = 0
    private var matrix = 0
    private var step = 0
    private var bounds = 0
    private var amount = 0
    private var sourceTransfer = 0
    private var lastTimestamp = Long.MIN_VALUE
    var submittedFrames = 0L
        private set
    val lastSubmittedTimestampNanos: Long? get() = lastTimestamp.takeUnless { it == Long.MIN_VALUE }
    var lastSubmittedDataSpace: Int? = null
        private set
    val decoderSurface: Surface get() = checkNotNull(input)

    private fun initialize(callbacks: Handler) {
        require(!target.hdr) { uiText(R.string.video_hdr_passthrough) }
        requireEnhancementColorApi(Build.VERSION.SDK_INT)
        require(strength.isFinite() && strength in 0f..0.5f)
        display = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY)
        check(display != EGL14.EGL_NO_DISPLAY) { uiText(R.string.video_egl_display_failed) }
        val version = IntArray(2)
        check(EGL14.eglInitialize(display, version, 0, version, 1)) { uiText(R.string.video_egl_init_failed) }
        val configurations = arrayOfNulls<EGLConfig>(1)
        val count = IntArray(1)
        check(EGL14.eglChooseConfig(display, intArrayOf(EGL14.EGL_RED_SIZE, 8,
            EGL14.EGL_GREEN_SIZE, 8, EGL14.EGL_BLUE_SIZE, 8, EGL14.EGL_ALPHA_SIZE, 8,
            EGL14.EGL_RENDERABLE_TYPE, EGLExt.EGL_OPENGL_ES3_BIT_KHR,
            EGL14.EGL_SURFACE_TYPE, EGL14.EGL_WINDOW_BIT, EGL14.EGL_NONE), 0,
            configurations, 0, 1, count, 0) && count[0] > 0) { uiText(R.string.video_gles_sdr_unsupported) }
        val config = checkNotNull(configurations[0])
        context = EGL14.eglCreateContext(display, config, EGL14.EGL_NO_CONTEXT,
            intArrayOf(EGL14.EGL_CONTEXT_CLIENT_VERSION, 3, EGL14.EGL_NONE), 0)
        check(context != EGL14.EGL_NO_CONTEXT) { uiText(R.string.video_gles_context_failed) }
        window = EGL14.eglCreateWindowSurface(display, config, output,
            intArrayOf(EGL14.EGL_NONE), 0)
        check(window != EGL14.EGL_NO_SURFACE) { uiText(R.string.video_surface_connection_failed) }
        check(EGL14.eglMakeCurrent(display, window, window, context)) { uiText(R.string.video_gles_activation_failed) }
        val encoding = IntArray(1)
        GLES30.glGetFramebufferAttachmentParameteriv(GLES20.GL_FRAMEBUFFER, GLES20.GL_BACK,
            GLES30.GL_FRAMEBUFFER_ATTACHMENT_COLOR_ENCODING, encoding, 0)
        checkGl()
        check(encoding[0] == GLES30.GL_LINEAR) { uiText(R.string.video_srgb_unsupported) }
        // EGL creation may reset the window dataspace. The shader writes encoded sRGB into a
        // verified non-encoding attachment; BufferQueue must carry that identity to its consumer.
        check(Build.VERSION.SDK_INT >= 33 &&
            NativeBridge.configureEnhancementOutputSrgb(output) == DataSpace.DATASPACE_SRGB) {
            uiText(R.string.video_srgb_metadata_failed)
        }
        check(EGL14.eglSwapInterval(display, 0)) { uiText(R.string.video_swap_interval_failed) }
        // mediump's minimum precision cannot address adjacent source texels at 4K.
        val precision = IntArray(1)
        GLES20.glGetShaderPrecisionFormat(GLES20.GL_FRAGMENT_SHADER, GLES20.GL_HIGH_FLOAT, IntArray(2), 0, precision, 0)
        check(precision[0] >= 16) { uiText(R.string.video_coordinate_precision_missing) }
        val textures = IntArray(1)
        GLES20.glGenTextures(1, textures, 0); texture = textures[0]
        GLES20.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, texture)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_MIN_FILTER, GLES20.GL_LINEAR)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_MAG_FILTER, GLES20.GL_LINEAR)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_WRAP_S, GLES20.GL_CLAMP_TO_EDGE)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_WRAP_T, GLES20.GL_CLAMP_TO_EDGE)
        program = createProgram()
        position = GLES20.glGetAttribLocation(program, "position")
        matrix = GLES20.glGetUniformLocation(program, "transform")
        step = GLES20.glGetUniformLocation(program, "texel")
        bounds = GLES20.glGetUniformLocation(program, "bounds")
        amount = GLES20.glGetUniformLocation(program, "strength")
        sourceTransfer = GLES20.glGetUniformLocation(program, "sourceTransfer")
        image = SurfaceTexture(texture).also {
            it.setDefaultBufferSize(target.width, target.height)
            it.setOnFrameAvailableListener({ available.set(true) }, callbacks)
            input = Surface(it)
        }
        checkGl()
    }

    /** Returns true only after a real decoded image was submitted to the window. Swap completion
     * is not physical scanout evidence. The timestamp is exactly the explicit monotonic timestamp
     * passed to MediaCodec.releaseOutputBuffer by VideoPresentationClock. */
    fun presentLatest(): Boolean {
        check(Thread.currentThread() === owner)
        if (!available.getAndSet(false)) return false
        check(output.isValid) { uiText(R.string.video_output_destroyed) }
        val source = checkNotNull(image)
        source.updateTexImage()
        // Bind color metadata to the image just latched, never to a newer queued codec format.
        val dataSpace = if (Build.VERSION.SDK_INT >= 33) source.dataSpace
            else error(uiText(R.string.video_color_unavailable))
        val transfer = enhancementTransfer(dataSpace)
        val timestamp = source.timestamp
        if (timestamp == lastTimestamp) return false
        source.getTransformMatrix(transform)
        check(EGL14.eglQuerySurface(display, window, EGL14.EGL_WIDTH, dimension, 0))
        val width = dimension[0]
        check(EGL14.eglQuerySurface(display, window, EGL14.EGL_HEIGHT, dimension, 0))
        val height = dimension[0]
        check(width > 0 && height > 0) { uiText(R.string.video_output_no_area) }
        GLES20.glViewport(0, 0, width, height)
        GLES20.glUseProgram(program)
        GLES20.glUniform1i(sourceTransfer, transfer.shaderValue)
        GLES20.glActiveTexture(GLES20.GL_TEXTURE0)
        GLES20.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, texture)
        GLES20.glUniformMatrix4fv(matrix, 1, false, transform, 0)
        // Codec allocations can include padding (for example 1088 rows for 1080p).
        // Apply the SurfaceTexture crop/flip to neighbor spacing, and never sample padding.
        GLES20.glUniform4f(step, transform[0] / target.width, transform[1] / target.width,
            transform[4] / target.height, transform[5] / target.height)
        GLES20.glUniform4f(bounds,
            transform[12] + minOf(0f, transform[0]) + minOf(0f, transform[4]),
            transform[13] + minOf(0f, transform[1]) + minOf(0f, transform[5]),
            transform[12] + maxOf(0f, transform[0]) + maxOf(0f, transform[4]),
            transform[13] + maxOf(0f, transform[1]) + maxOf(0f, transform[5]))
        GLES20.glUniform1f(amount, strength)
        GLES20.glVertexAttribPointer(position, 2, GLES20.GL_FLOAT, false, 0, vertices)
        GLES20.glEnableVertexAttribArray(position)
        GLES20.glDrawArrays(GLES20.GL_TRIANGLE_STRIP, 0, 4)
        checkGl()
        check(EGLExt.eglPresentationTimeANDROID(display, window, timestamp)) { uiText(R.string.video_timestamp_failed) }
        check(EGL14.eglSwapBuffers(display, window)) { uiText(R.string.video_submit_failed) }
        lastTimestamp = timestamp
        lastSubmittedDataSpace = dataSpace
        submittedFrames++
        return true
    }

    override fun close() {
        check(Thread.currentThread() === owner)
        image?.setOnFrameAvailableListener(null)
        input?.release(); input = null
        image?.release(); image = null
        if (context != EGL14.EGL_NO_CONTEXT && window != EGL14.EGL_NO_SURFACE) {
            EGL14.eglMakeCurrent(display, window, window, context)
            if (program != 0) GLES20.glDeleteProgram(program)
            if (texture != 0) GLES20.glDeleteTextures(1, intArrayOf(texture), 0)
        }
        program = 0; texture = 0
        if (display != EGL14.EGL_NO_DISPLAY) {
            EGL14.eglMakeCurrent(display, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT)
            if (window != EGL14.EGL_NO_SURFACE) check(EGL14.eglDestroySurface(display, window)) { uiText(R.string.video_surface_release_failed) }
            if (context != EGL14.EGL_NO_CONTEXT) check(EGL14.eglDestroyContext(display, context)) { uiText(R.string.video_context_release_failed) }
            check(EGL14.eglTerminate(display)) { uiText(R.string.video_display_release_failed) }
            EGL14.eglReleaseThread()
        }
        display = EGL14.EGL_NO_DISPLAY; window = EGL14.EGL_NO_SURFACE; context = EGL14.EGL_NO_CONTEXT
    }

    private fun createProgram(): Int {
        val vertex = compile(GLES20.GL_VERTEX_SHADER, VERTEX)
        var fragment = 0
        var linked = 0
        try {
            fragment = compile(GLES20.GL_FRAGMENT_SHADER, if (fsr1) FRAGMENT_FSR1 else FRAGMENT)
            linked = GLES20.glCreateProgram()
            GLES20.glAttachShader(linked, vertex); GLES20.glAttachShader(linked, fragment)
            GLES20.glLinkProgram(linked)
            val status = IntArray(1); GLES20.glGetProgramiv(linked, GLES20.GL_LINK_STATUS, status, 0)
            check(status[0] != 0) { uiText(R.string.video_shader_link_failed, GLES20.glGetProgramInfoLog(linked)) }
            return linked
        } catch (failure: Exception) {
            if (linked != 0) GLES20.glDeleteProgram(linked)
            throw failure
        } finally {
            GLES20.glDeleteShader(vertex)
            if (fragment != 0) GLES20.glDeleteShader(fragment)
        }
    }

    private fun compile(type: Int, source: String): Int {
        val shader = GLES20.glCreateShader(type)
        GLES20.glShaderSource(shader, source); GLES20.glCompileShader(shader)
        val status = IntArray(1); GLES20.glGetShaderiv(shader, GLES20.GL_COMPILE_STATUS, status, 0)
        if (status[0] == 0) {
            val reason = GLES20.glGetShaderInfoLog(shader); GLES20.glDeleteShader(shader)
            error(uiText(R.string.video_shader_compile_failed, reason))
        }
        return shader
    }

    private fun checkGl() { check(GLES20.glGetError() == GLES20.GL_NO_ERROR) { uiText(R.string.video_gles_enhancement_failed) } }

    companion object {
        fun create(output: Surface, target: VideoTarget, mode: VideoEnhancement, callbacks: Handler): EnhancedVideoSurface {
            require(mode.enabledFor(target))
            val renderer = EnhancedVideoSurface(output, target, mode.strength, mode.fsr1)
            try { renderer.initialize(callbacks); return renderer }
            catch (failure: Exception) {
                try { renderer.close() } catch (cleanup: Exception) {
                    cleanup.addSuppressed(failure)
                    throw SurfaceOwnershipFailure(uiText(R.string.video_cleanup_failed), cleanup)
                }
                throw failure
            }
        }

        private const val VERTEX = """
            attribute vec2 position;
            uniform mat4 transform;
            varying highp vec2 uv;
            void main() {
                gl_Position = vec4(position, 0.0, 1.0);
                uv = (transform * vec4(position * 0.5 + 0.5, 0.0, 1.0)).xy;
            }
        """
        // Five samples, one pass. Limit overshoot and attenuate high-contrast edges to avoid
        // ringing on pixel art/UI. This is spatial sharpening, not neural detail reconstruction.
        private const val FRAGMENT = """
            #extension GL_OES_EGL_image_external : require
            precision highp float;
            uniform samplerExternalOES image;
            uniform vec4 texel;
            uniform vec4 bounds;
            uniform float strength;
            varying highp vec2 uv;
        """ + ENHANCEMENT_SRGB_GLSL + """
            void main() {
                vec3 c = texture2D(image, uv).rgb;
                vec3 n = texture2D(image, clamp(uv + texel.zw, bounds.xy, bounds.zw)).rgb;
                vec3 s = texture2D(image, clamp(uv - texel.zw, bounds.xy, bounds.zw)).rgb;
                vec3 e = texture2D(image, clamp(uv + texel.xy, bounds.xy, bounds.zw)).rgb;
                vec3 w = texture2D(image, clamp(uv - texel.xy, bounds.xy, bounds.zw)).rgb;
                vec3 lo = min(c, min(min(n, s), min(e, w)));
                vec3 hi = max(c, max(max(n, s), max(e, w)));
                float contrast = max(max(hi.r - lo.r, hi.g - lo.g), hi.b - lo.b);
                vec3 detail = clamp(c - (n + s + e + w) * 0.25, vec3(-0.08), vec3(0.08));
                vec3 sharpened = clamp(c + detail * strength * (1.0 - contrast), 0.0, 1.0);
                gl_FragColor = vec4(enhancementSrgb(sharpened), 1.0);
            }
        """

        // Clean-room single-pass EASU 12-tap direction-adaptive spatial upscaler + contrast-clamped RCAS.
        private const val FRAGMENT_FSR1 = """
            #extension GL_OES_EGL_image_external : require
            precision highp float;
            uniform samplerExternalOES image;
            uniform vec4 texel;
            uniform vec4 bounds;
            uniform float strength;
            varying highp vec2 uv;
        """ + ENHANCEMENT_SRGB_GLSL + """
            float fsrLuma(vec3 rgb) {
                return rgb.r * 0.299 + rgb.g * 0.587 + rgb.b * 0.114;
            }
            vec3 fsrTap(vec2 coord) {
                return texture2D(image, clamp(coord, bounds.xy, bounds.zw)).rgb;
            }
            void main() {
                vec2 dx = texel.xy;
                vec2 dy = texel.zw;
                vec3 c = fsrTap(uv);
                vec3 n = fsrTap(uv + dy);
                vec3 s = fsrTap(uv - dy);
                vec3 e = fsrTap(uv + dx);
                vec3 w = fsrTap(uv - dx);
                vec3 ne = fsrTap(uv + dx + dy);
                vec3 nw = fsrTap(uv - dx + dy);
                vec3 se = fsrTap(uv + dx - dy);
                vec3 sw = fsrTap(uv - dx - dy);
                vec3 n2 = fsrTap(uv + dy * 2.0);
                vec3 s2 = fsrTap(uv - dy * 2.0);
                vec3 e2 = fsrTap(uv + dx * 2.0);
                vec3 w2 = fsrTap(uv - dx * 2.0);

                float lc = fsrLuma(c);
                float ln = fsrLuma(n);
                float ls = fsrLuma(s);
                float le = fsrLuma(e);
                float lw = fsrLuma(w);

                // Edge orientation vector + anisotropy weight from cross gradients.
                float gx = le - lw;
                float gy = ln - ls;
                float gradSq = gx * gx + gy * gy;
                vec2 dir = gradSq > 1e-5 ? normalize(vec2(-gy, gx)) : vec2(1.0, 0.0);
                float dirFactor = clamp(sqrt(gradSq) * 2.5, 0.0, 1.0);

                // Align 1D directional samples along contour tangent vs orthogonal normal.
                vec2 dNorm = abs(dx) + abs(dy);
                vec2 safeStep = vec2(max(dNorm.x, 1e-5), max(dNorm.y, 1e-5));
                vec2 tang = dir * safeStep;
                vec3 tPos = fsrTap(uv + tang);
                vec3 tNeg = fsrTap(uv - tang);

                vec3 wideAxis = (n2 + s2 + e2 + w2) * 0.25;
                vec3 diagAvg = (ne + nw + se + sw) * 0.25;
                vec3 crossAvg = (n + s + e + w) * 0.25;
                vec3 edgeSmooth = mix((tPos + tNeg) * 0.5, crossAvg, 0.35);
                vec3 easu = mix(c * 0.55 + crossAvg * 0.30 + diagAvg * 0.15,
                                c * 0.50 + edgeSmooth * 0.50,
                                dirFactor * 0.65);

                vec3 lo = min(c, min(min(n, s), min(e, w)));
                vec3 hi = max(c, max(max(n, s), max(e, w)));
                easu = clamp(easu, lo, hi);

                float ringGuard = 1.0 - clamp(max(max(hi.r - lo.r, hi.g - lo.g), hi.b - lo.b), 0.0, 1.0);
                vec3 rcasDetail = clamp(easu - (crossAvg * 0.75 + wideAxis * 0.25), vec3(-0.09), vec3(0.09));
                vec3 finalRgb = clamp(easu + rcasDetail * strength * (0.45 + 0.55 * ringGuard), lo, hi);
                gl_FragColor = vec4(enhancementSrgb(finalRgb), 1.0);
            }
        """
    }
}
