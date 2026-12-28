package com.langame.lunet

import android.hardware.DataSpace
import android.opengl.EGL14
import android.opengl.EGLConfig
import android.opengl.EGLExt
import android.opengl.GLES20
import android.opengl.GLES30
import java.nio.ByteBuffer
import kotlin.math.abs

/** A pbuffer isolates transfer arithmetic from native-window metadata. */
internal fun verifyEnhancementColorOffscreen() {
    val display = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY)
    val version = IntArray(2)
    check(EGL14.eglInitialize(display, version, 0, version, 1))
    var context = EGL14.EGL_NO_CONTEXT
    var surface = EGL14.EGL_NO_SURFACE
    try {
        val configs = arrayOfNulls<EGLConfig>(1); val count = IntArray(1)
        check(EGL14.eglChooseConfig(display, intArrayOf(EGL14.EGL_RENDERABLE_TYPE, EGLExt.EGL_OPENGL_ES3_BIT_KHR,
            EGL14.EGL_SURFACE_TYPE, EGL14.EGL_PBUFFER_BIT, EGL14.EGL_NONE), 0, configs, 0, 1, count, 0) && count[0] == 1)
        val config = checkNotNull(configs[0])
        context = EGL14.eglCreateContext(display, config, EGL14.EGL_NO_CONTEXT,
            intArrayOf(EGL14.EGL_CONTEXT_CLIENT_VERSION, 3, EGL14.EGL_NONE), 0)
        check(context != EGL14.EGL_NO_CONTEXT)
        surface = EGL14.eglCreatePbufferSurface(display, config,
            intArrayOf(EGL14.EGL_WIDTH, 1, EGL14.EGL_HEIGHT, 1, EGL14.EGL_NONE), 0)
        check(surface != EGL14.EGL_NO_SURFACE)
        check(EGL14.eglMakeCurrent(display, surface, surface, context))
        verifyEnhancementColorOnCurrentContext()
    } finally {
        EGL14.eglMakeCurrent(display, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT)
        if (surface != EGL14.EGL_NO_SURFACE) check(EGL14.eglDestroySurface(display, surface))
        if (context != EGL14.EGL_NO_CONTEXT) check(EGL14.eglDestroyContext(display, context))
        check(EGL14.eglTerminate(display)); EGL14.eglReleaseThread()
    }
}

/** Uses the real production transfer shader and a non-encoding framebuffer, with independently
 * tabulated transfer-function values. No CPU production pixels or fake Surface metadata. */
internal fun verifyEnhancementColorOnCurrentContext() {
    for (api in listOf(29, 32)) check(runCatching { requireEnhancementColorApi(api) }.isFailure)
    requireEnhancementColorApi(33)
    check(enhancementTransfer(DataSpace.DATASPACE_SRGB) == VideoEnhancementTransfer.SRGB)
    check(enhancementTransfer(DataSpace.DATASPACE_BT709) == VideoEnhancementTransfer.SMPTE_170M)
    check(enhancementTransfer(DataSpace.DATASPACE_SRGB_LINEAR) == VideoEnhancementTransfer.LINEAR)
    check(enhancementTransfer(0x104) == VideoEnhancementTransfer.SMPTE_170M)
    check(enhancementTransfer(0x201) == VideoEnhancementTransfer.SRGB)
    check(enhancementTransfer(0x200) == VideoEnhancementTransfer.LINEAR)
    for (space in listOf(DataSpace.DATASPACE_UNKNOWN, 0x101, 0x102, 0x103, 0x105, 0x202,
        0x100104, DataSpace.DATASPACE_BT2020_PQ,
        DataSpace.DATASPACE_BT2020_HLG, DataSpace.DATASPACE_DISPLAY_P3)) {
        check(runCatching { enhancementTransfer(space) }.isFailure)
    }
    fun shader(type: Int, source: String): Int {
        val id = GLES20.glCreateShader(type)
        GLES20.glShaderSource(id, source); GLES20.glCompileShader(id)
        val status = IntArray(1); GLES20.glGetShaderiv(id, GLES20.GL_COMPILE_STATUS, status, 0)
        check(status[0] == 1) { GLES20.glGetShaderInfoLog(id) }
        return id
    }
    val vertex = shader(GLES20.GL_VERTEX_SHADER, """#version 300 es
        void main() {
            vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
            gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
        }
    """)
    val fragment = shader(GLES20.GL_FRAGMENT_SHADER, """#version 300 es
        precision highp float;
        uniform vec3 encoded;
        out vec4 result;
    """ + ENHANCEMENT_SRGB_GLSL + """
        void main() { result = vec4(enhancementSrgb(encoded), 1.0); }
    """)
    val program = GLES20.glCreateProgram()
    val texture = IntArray(1); val framebuffer = IntArray(1)
    try {
        GLES20.glAttachShader(program, vertex); GLES20.glAttachShader(program, fragment); GLES20.glLinkProgram(program)
        val status = IntArray(1); GLES20.glGetProgramiv(program, GLES20.GL_LINK_STATUS, status, 0)
        check(status[0] == 1) { GLES20.glGetProgramInfoLog(program) }
        GLES20.glGenTextures(1, texture, 0); GLES20.glBindTexture(GLES20.GL_TEXTURE_2D, texture[0])
        GLES30.glTexStorage2D(GLES20.GL_TEXTURE_2D, 1, GLES30.GL_RGBA8, 1, 1)
        GLES20.glGenFramebuffers(1, framebuffer, 0); GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, framebuffer[0])
        GLES20.glFramebufferTexture2D(GLES20.GL_FRAMEBUFFER, GLES20.GL_COLOR_ATTACHMENT0, GLES20.GL_TEXTURE_2D, texture[0], 0)
        check(GLES20.glCheckFramebufferStatus(GLES20.GL_FRAMEBUFFER) == GLES20.GL_FRAMEBUFFER_COMPLETE)
        GLES30.glGetFramebufferAttachmentParameteriv(GLES20.GL_FRAMEBUFFER, GLES20.GL_COLOR_ATTACHMENT0,
            GLES30.GL_FRAMEBUFFER_ATTACHMENT_COLOR_ENCODING, status, 0)
        check(status[0] == GLES30.GL_LINEAR)
        GLES20.glViewport(0, 0, 1, 1); GLES20.glUseProgram(program)
        GLES20.glUniform3f(GLES20.glGetUniformLocation(program, "encoded"), 0.02f, 0.4f, 1f)
        val expected = listOf(VideoEnhancementTransfer.SRGB to intArrayOf(5, 102, 255),
            VideoEnhancementTransfer.SMPTE_170M to intArrayOf(14, 115, 255),
            VideoEnhancementTransfer.LINEAR to intArrayOf(39, 170, 255))
        val pixels = ByteBuffer.allocateDirect(4)
        for ((transfer, reference) in expected) {
            GLES20.glUniform1i(GLES20.glGetUniformLocation(program, "sourceTransfer"), transfer.shaderValue)
            GLES20.glDrawArrays(GLES20.GL_TRIANGLES, 0, 3)
            pixels.clear(); GLES20.glReadPixels(0, 0, 1, 1, GLES20.GL_RGBA, GLES20.GL_UNSIGNED_BYTE, pixels)
            check(GLES20.glGetError() == GLES20.GL_NO_ERROR)
            for (channel in 0..2) check(abs((pixels.get(channel).toInt() and 255) - reference[channel]) <= 1) {
                "Actual $transfer shader/non-encoding framebuffer differs at channel $channel"
            }
        }
    } finally {
        GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, 0); GLES20.glUseProgram(0)
        GLES20.glDeleteFramebuffers(1, framebuffer, 0); GLES20.glDeleteTextures(1, texture, 0)
        GLES20.glDeleteProgram(program); GLES20.glDeleteShader(vertex); GLES20.glDeleteShader(fragment)
    }
}
