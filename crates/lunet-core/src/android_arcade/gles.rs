//! Local arcade presentation. The board thread owns one private GLES2 context
//! per Android Surface. The only upload is the unrotated, tightly packed board raster.
//! No guest buffer import, external texture extensions or per-frame Java callbacks.

use crate::{android_wine_present::native::Window, arcade::Frame};
use lunet_wl_compositor::android::log;
use std::ffi::{CStr, c_char, c_void};
use std::ptr::{null, null_mut};

type Handle = *mut c_void;

const EGL_NONE: i32 = 0x3038;
const EGL_WIDTH: i32 = 0x3057;
const EGL_HEIGHT: i32 = 0x3056;
const EGL_CONTEXT_CLIENT_VERSION: i32 = 0x3098;
const CONFIG: &[i32] = &[
    0x3033, 0x04, // EGL_SURFACE_TYPE, EGL_WINDOW_BIT
    0x3040, 0x04, // EGL_RENDERABLE_TYPE, EGL_OPENGL_ES2_BIT
    0x3024, 8, 0x3023, 8, 0x3022, 8, 0x3021, 8, // RGBA8
    EGL_NONE,
];

#[link(name = "EGL")]
unsafe extern "C" {
    fn eglGetDisplay(native: Handle) -> Handle;
    fn eglInitialize(d: Handle, major: *mut i32, minor: *mut i32) -> u32;
    fn eglChooseConfig(
        d: Handle,
        attrs: *const i32,
        config: *mut Handle,
        max: i32,
        count: *mut i32,
    ) -> u32;
    fn eglCreateWindowSurface(d: Handle, cfg: Handle, window: Handle, attrs: *const i32) -> Handle;
    fn eglCreateContext(d: Handle, cfg: Handle, shared: Handle, attrs: *const i32) -> Handle;
    fn eglMakeCurrent(d: Handle, draw: Handle, read: Handle, ctx: Handle) -> u32;
    fn eglQuerySurface(d: Handle, surface: Handle, what: i32, result: *mut i32) -> u32;
    fn eglSwapBuffers(d: Handle, surface: Handle) -> u32;
    fn eglGetError() -> i32;
    fn eglDestroySurface(d: Handle, surface: Handle) -> u32;
    fn eglDestroyContext(d: Handle, ctx: Handle) -> u32;
    fn eglTerminate(d: Handle) -> u32;
    fn eglReleaseThread() -> u32;
}

const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_RGBA: u32 = 0x1908;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_FLOAT: u32 = 0x1406;
const GL_TRIANGLE_STRIP: u32 = 5;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_NEAREST: i32 = 0x2600;
const GL_CLAMP_TO_EDGE: i32 = 0x812F;
const GL_COMPILE_STATUS: u32 = 0x8B81;
const GL_LINK_STATUS: u32 = 0x8B82;
const GL_VERTEX_SHADER: u32 = 0x8B31;
const GL_FRAGMENT_SHADER: u32 = 0x8B30;
const GL_RENDERER: u32 = 0x1F01;

#[link(name = "GLESv2")]
unsafe extern "C" {
    fn glGetError() -> u32;
    fn glGetString(name: u32) -> *const c_char;
    fn glCreateShader(kind: u32) -> u32;
    fn glShaderSource(shader: u32, count: i32, text: *const *const c_char, len: *const i32);
    fn glCompileShader(shader: u32);
    fn glGetShaderiv(shader: u32, name: u32, value: *mut i32);
    fn glDeleteShader(shader: u32);
    fn glCreateProgram() -> u32;
    fn glAttachShader(program: u32, shader: u32);
    fn glBindAttribLocation(program: u32, index: u32, name: *const c_char);
    fn glLinkProgram(program: u32);
    fn glGetProgramiv(program: u32, name: u32, value: *mut i32);
    fn glUseProgram(program: u32);
    fn glEnableVertexAttribArray(index: u32);
    fn glVertexAttribPointer(
        index: u32,
        size: i32,
        kind: u32,
        normalized: u8,
        stride: i32,
        ptr: *const c_void,
    );
    fn glGenTextures(n: i32, textures: *mut u32);
    fn glBindTexture(target: u32, texture: u32);
    fn glTexParameteri(target: u32, name: u32, value: i32);
    fn glTexImage2D(
        target: u32,
        level: i32,
        internal: i32,
        w: i32,
        h: i32,
        border: i32,
        format: u32,
        kind: u32,
        data: *const c_void,
    );
    fn glTexSubImage2D(
        target: u32,
        level: i32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        format: u32,
        kind: u32,
        data: *const c_void,
    );
    fn glClearColor(r: f32, g: f32, b: f32, a: f32);
    fn glClear(mask: u32);
    fn glViewport(x: i32, y: i32, w: i32, h: i32);
    fn glDrawArrays(mode: u32, start: i32, count: i32);
}

const VERTEX: &CStr = c"
    attribute vec2 position;
    attribute vec2 uv;
    varying highp vec2 tex;
    void main() {
        gl_Position = vec4(position, 0.0, 1.0);
        tex = uv;
    }";
const FRAGMENT: &CStr = c"
    precision mediump float;
    varying highp vec2 tex;
    uniform sampler2D board;
    void main() {
        gl_FragColor = vec4(texture2D(board, tex).rgb, 1.0);
    }";
static POSITIONS: [[f32; 2]; 4] = [[-1., -1.], [1., -1.], [-1., 1.], [1., 1.]];

fn egl_error(stage: &str) -> String {
    // SAFETY: eglGetError reads the calling thread's last EGL error.
    format!("{stage} EGL 0x{:04x}", unsafe { eglGetError() })
}

// Owns the native reference until after EGL disconnects. Handle pointers keep
// the type !Send and !Sync; the board worker is its sole owner.
pub(super) struct Display {
    _window: Window,
    display: Handle,
    surface: Handle,
    context: Handle,
    raster: (i32, i32),
}

impl Display {
    pub(super) fn new(window: Window) -> Result<Self, String> {
        // SAFETY: EGL_DEFAULT_DISPLAY is null on Android. CONFIG and context
        // attributes are terminated; the window and all out-pointers stay live.
        unsafe {
            let d = eglGetDisplay(null_mut());
            if d.is_null() || eglInitialize(d, null_mut(), null_mut()) == 0 {
                return Err(egl_error("initialize"));
            }
            // From this point Drop unwinds partially initialized handles too.
            let mut state = Self {
                _window: window,
                display: d,
                surface: null_mut(),
                context: null_mut(),
                raster: (0, 0),
            };
            let mut config = null_mut();
            let mut count = 0;
            if eglChooseConfig(d, CONFIG.as_ptr(), &mut config, 1, &mut count) == 0 || count != 1 {
                return Err(egl_error("config"));
            }
            let attrs = [EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE];
            state.context = eglCreateContext(d, config, null_mut(), attrs.as_ptr());
            if state.context.is_null() {
                return Err(egl_error("context"));
            }
            state.surface =
                eglCreateWindowSurface(d, config, state._window.as_native_ptr(), null());
            if state.surface.is_null()
                || eglMakeCurrent(d, state.surface, state.surface, state.context) == 0
            {
                return Err(egl_error("window"));
            }
            state.prepare()?;
            Ok(state)
        }
    }

    fn prepare(&self) -> Result<(), String> {
        // SAFETY: The context is current on this worker. Source and attribute
        // names are NUL terminated. Both vertex arrays have static storage.
        unsafe {
            let program = glCreateProgram();
            for (kind, src) in [(GL_VERTEX_SHADER, VERTEX), (GL_FRAGMENT_SHADER, FRAGMENT)] {
                let shader = glCreateShader(kind);
                glShaderSource(shader, 1, &src.as_ptr(), null());
                glCompileShader(shader);
                let mut ok = 0;
                glGetShaderiv(shader, GL_COMPILE_STATUS, &mut ok);
                if ok == 0 {
                    return Err(format!("shader {kind:#x} compilation failed"));
                }
                glAttachShader(program, shader);
                glDeleteShader(shader);
            }
            glBindAttribLocation(program, 0, c"position".as_ptr());
            glBindAttribLocation(program, 1, c"uv".as_ptr());
            glLinkProgram(program);
            let mut ok = 0;
            glGetProgramiv(program, GL_LINK_STATUS, &mut ok);
            if ok == 0 {
                return Err("arcade program link failed".into());
            }
            glUseProgram(program);
            glEnableVertexAttribArray(0);
            glEnableVertexAttribArray(1);
            glVertexAttribPointer(0, 2, GL_FLOAT, 0, 0, POSITIONS.as_ptr().cast());
            // A fresh context and the freshly linked sampler both use unit 0.
            let mut texture = 0;
            glGenTextures(1, &mut texture);
            glBindTexture(GL_TEXTURE_2D, texture);
            glTexParameteri(GL_TEXTURE_2D, 0x2801, GL_NEAREST); // minification
            glTexParameteri(GL_TEXTURE_2D, 0x2800, GL_NEAREST); // magnification
            glTexParameteri(GL_TEXTURE_2D, 0x2802, GL_CLAMP_TO_EDGE);
            glTexParameteri(GL_TEXTURE_2D, 0x2803, GL_CLAMP_TO_EDGE);
            glClearColor(16. / 255., 16. / 255., 20. / 255., 1.);
            let err = glGetError();
            if err != 0 {
                return Err(format!("setup GL {err:#x}"));
            }
        }
        Ok(())
    }

    pub(super) fn draw(&mut self, frame: &Frame<'_>) -> Result<(), String> {
        let (raster, w, h) = frame.raster();
        let (w, h) = (w as i32, h as i32);
        let (mut width, mut height) = (0, 0);
        // SAFETY: Frame::from_machine checks exactly w*h RGBA bytes, and all
        // rows have four-byte alignment. GLES consumes client data during upload.
        // No other caller can bind a different context on the board thread.
        unsafe {
            if eglQuerySurface(self.display, self.surface, EGL_WIDTH, &mut width) == 0
                || eglQuerySurface(self.display, self.surface, EGL_HEIGHT, &mut height) == 0
                || width <= 0
                || height <= 0
            {
                return Err(egl_error("size"));
            }
            let pixels = raster.as_ptr().cast();
            let allocate = self.raster != (w, h);
            if allocate {
                glTexImage2D(
                    GL_TEXTURE_2D,
                    0,
                    GL_RGBA as i32,
                    w,
                    h,
                    0,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    pixels,
                );
            } else {
                glTexSubImage2D(
                    GL_TEXTURE_2D,
                    0,
                    0,
                    0,
                    w,
                    h,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    pixels,
                );
            }
            let dst = frame.viewport(width as u32, height as u32);
            glClear(GL_COLOR_BUFFER_BIT);
            glViewport(
                dst.x,
                height - dst.y - dst.h as i32,
                dst.w as i32,
                dst.h as i32,
            );
            glVertexAttribPointer(1, 2, GL_FLOAT, 0, 0, frame.tex_coords().as_ptr().cast());
            glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
            let err = glGetError();
            if err != 0 {
                return Err(format!("draw GL {err:#x}"));
            }
            if eglSwapBuffers(self.display, self.surface) == 0 {
                return Err(egl_error("swap"));
            }
            if allocate {
                self.raster = (w, h);
                let driver = glGetString(GL_RENDERER);
                let name = if driver.is_null() {
                    "unknown"
                } else {
                    CStr::from_ptr(driver).to_str().unwrap_or("unknown")
                };
                log::info(&format!(
                    "arcade: GLES renderer={name} upload={w}x{h} surface={width}x{height} viewport={}x{}",
                    dst.w, dst.h
                ));
            }
        }
        Ok(())
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        // SAFETY: This private, non-shared context owns all GL objects. Unbind
        // on its owner thread and destroy only successfully created handles.
        unsafe {
            eglMakeCurrent(self.display, null_mut(), null_mut(), null_mut());
            if !self.surface.is_null() {
                eglDestroySurface(self.display, self.surface);
            }
            if !self.context.is_null() {
                eglDestroyContext(self.display, self.context);
            }
            eglTerminate(self.display);
            eglReleaseThread();
        }
    }
}
