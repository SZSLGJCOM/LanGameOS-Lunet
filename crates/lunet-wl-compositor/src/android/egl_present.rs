//! EGL presentation for linear guest dma-bufs and Android hardware buffers.
//! Direct imports avoid a pixel copy. For allocated buffers, the GPU path
//! requires a matching size and a working import or GLES staging upload.
//! CPU conversion also supports downscaling and remains available on errors.

use std::ffi::{CStr, c_char, c_void};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::ptr;
use std::time::Instant;

use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::backend::allocator::{Buffer as _, Modifier};

use super::ahb::AhbFns;
use crate::ahb_blit::{RetainedAhb, ahb_gpu_blit_probe_from_env, prefer_cpu};
use crate::present_cpu_stats::CpuStageSample;
use crate::server::{FrameRead, PresentPathTag};

type EGLint = i32;
type EGLBoolean = u32;
type EGLDisplay = *mut c_void;
type EGLConfig = *mut c_void;
type EGLSurface = *mut c_void;
type EGLContext = *mut c_void;
type EGLImage = *mut c_void;
type EGLSync = *mut c_void;
type EGLClientBuffer = *mut c_void;
type GLuint = u32;
type GLint = i32;
type GLenum = u32;
type GLbitfield = u32;

const EGL_DEFAULT_DISPLAY: EGLDisplay = ptr::null_mut();
const EGL_OPENGL_ES_API: EGLint = 0x30A0;
const EGL_SURFACE_TYPE: EGLint = 0x3033;
const EGL_WINDOW_BIT: EGLint = 0x0004;
const EGL_RENDERABLE_TYPE: EGLint = 0x3040;
const EGL_OPENGL_ES2_BIT: EGLint = 0x0004;
const EGL_RED_SIZE: EGLint = 0x3024;
const EGL_GREEN_SIZE: EGLint = 0x3023;
const EGL_BLUE_SIZE: EGLint = 0x3022;
const EGL_ALPHA_SIZE: EGLint = 0x3021;
const EGL_NONE: EGLint = 0x3038;
const EGL_CONTEXT_CLIENT_VERSION: EGLint = 0x3098;
const EGL_EXTENSIONS: EGLint = 0x3055;
const EGL_LINUX_DMA_BUF_EXT: EGLint = 0x3270;
const EGL_NATIVE_BUFFER_ANDROID: EGLint = 0x3140;
const EGL_WIDTH: EGLint = 0x3057;
const EGL_HEIGHT: EGLint = 0x3056;
const EGL_LINUX_DRM_FOURCC_EXT: EGLint = 0x3271;
const EGL_DMA_BUF_PLANE0_FD_EXT: EGLint = 0x3272;
const EGL_DMA_BUF_PLANE0_OFFSET_EXT: EGLint = 0x3273;
const EGL_DMA_BUF_PLANE0_PITCH_EXT: EGLint = 0x3274;
const EGL_TRUE: EGLBoolean = 1;
const EGL_SYNC_NATIVE_FENCE_ANDROID: GLenum = 0x3144;
const GL_COLOR_BUFFER_BIT: GLbitfield = 0x0000_4000;
const GL_TEXTURE_EXTERNAL_OES: GLenum = 0x8D65;
const GL_TRIANGLES: GLenum = 0x0004;
const GL_FLOAT: GLenum = 0x1406;
const GL_VERTEX_SHADER: GLenum = 0x8B31;
const GL_FRAGMENT_SHADER: GLenum = 0x8B30;
const GL_COMPILE_STATUS: GLenum = 0x8B81;
const GL_LINK_STATUS: GLenum = 0x8B82;
const GL_TEXTURE_2D: GLenum = 0x0DE1;
const GL_RGBA: GLenum = 0x1908;
const GL_BGRA_EXT: GLenum = 0x80E1;
const GL_UNSIGNED_BYTE: GLenum = 0x1401;
const GL_LINEAR: GLenum = 0x2601;
const GL_CLAMP_TO_EDGE: GLenum = 0x812F;
const GL_TEXTURE_MIN_FILTER: GLenum = 0x2801;
const GL_TEXTURE_MAG_FILTER: GLenum = 0x2800;
const GL_TEXTURE_WRAP_S: GLenum = 0x2802;
const GL_TEXTURE_WRAP_T: GLenum = 0x2803;
const GL_UNPACK_ALIGNMENT: GLenum = 0x0CF5;
const GL_FRAMEBUFFER: GLenum = 0x8D40;
const GL_COLOR_ATTACHMENT0: GLenum = 0x8CE0;
const GL_FRAMEBUFFER_COMPLETE: GLenum = 0x8CD5;
const GL_NO_ERROR: GLenum = 0;
const GL_TEXTURE0: GLenum = 0x84C0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EglImportMode {
    /// Allocate an AHB, copy the frame and import it through EGL_NATIVE_BUFFER_ANDROID.
    AhbAllocCpu,
    DmaBufExt,
}

impl EglImportMode {
    pub fn why(self) -> &'static str {
        match self {
            Self::AhbAllocCpu => "ahb-alloc-cpu",
            Self::DmaBufExt => "dmabuf-egl",
        }
    }
}

#[derive(Clone, Copy)]
enum ImageSource {
    DmaBuf,
    ImportedAhb,
    AllocatedAhb(usize),
}

impl ImageSource {
    fn size(self, guest: (u32, u32), allocated: (u32, u32)) -> (u32, u32) {
        match self {
            Self::AllocatedAhb(_) => allocated,
            Self::DmaBuf | Self::ImportedAhb => guest,
        }
    }

    fn why(self, cpu: Option<&CpuStageSample>, pool: bool) -> &'static str {
        match self {
            Self::DmaBuf => EglImportMode::DmaBufExt.why(),
            Self::ImportedAhb => "ahb-import-cfh",
            // Staging also maps and copies the guest pixels before the GL upload.
            Self::AllocatedAhb(_) if cpu.is_some() => EglImportMode::AhbAllocCpu.why(),
            Self::AllocatedAhb(0) if pool => "ahb-pool-share-fd",
            Self::AllocatedAhb(_) => "ahb-alloc-gpu",
        }
    }
}

/// A frame-local handle. The display outlives all imports on its presenter thread.
struct FrameImage {
    handle: EGLImage,
    display: EGLDisplay,
    destroy: unsafe extern "C" fn(EGLDisplay, EGLImage) -> EGLBoolean,
    source: ImageSource,
}

impl Drop for FrameImage {
    fn drop(&mut self) {
        unsafe { (self.destroy)(self.display, self.handle) };
    }
}

#[derive(Clone, Copy)]
struct NativeFenceFns {
    create: unsafe extern "C" fn(EGLDisplay, GLenum, *const EGLint) -> EGLSync,
    destroy: unsafe extern "C" fn(EGLDisplay, EGLSync) -> EGLBoolean,
    duplicate: unsafe extern "C" fn(EGLDisplay, EGLSync) -> EGLint,
    flush: unsafe extern "C" fn(),
}

impl NativeFenceFns {
    unsafe fn load(
        extensions: &str,
        get_proc: unsafe extern "C" fn(*const c_char) -> *mut c_void,
        egl: *mut c_void,
        gles: *mut c_void,
    ) -> Option<Self> {
        let supports = |name: &str| extensions.split_ascii_whitespace().any(|ext| ext == name);
        if !supports("EGL_ANDROID_native_fence_sync") || !supports("EGL_KHR_fence_sync") {
            return None;
        }
        unsafe {
            let create = resolve_opt(get_proc, egl, c"eglCreateSyncKHR")?;
            let destroy = resolve_opt(get_proc, egl, c"eglDestroySyncKHR")?;
            let duplicate = resolve_opt(get_proc, egl, c"eglDupNativeFenceFDANDROID")?;
            Some(Self {
                create: std::mem::transmute(create),
                destroy: std::mem::transmute(destroy),
                duplicate: std::mem::transmute(duplicate),
                flush: sym(gles, c"glFlush").ok()?,
            })
        }
    }
}

/// Only CPU access or release to another producer requires a wait. Consecutive
/// draws on this same GL context stay ordered without waiting on the host.
#[derive(Default)]
enum GpuAccess {
    #[default]
    Idle,
    Submitted,
    Fence(OwnedFd),
}

impl GpuAccess {
    /// Insert the fence before posting. A successful swap already flushes GL.
    /// A failed draw, failed swap or offscreen blit still needs an explicit flush.
    unsafe fn after_draw(
        api: Option<NativeFenceFns>,
        display: EGLDisplay,
        post: impl FnOnce() -> bool,
    ) -> (bool, Self) {
        let Some(api) = api else {
            return (post(), Self::Submitted);
        };
        let sync = unsafe { (api.create)(display, EGL_SYNC_NATIVE_FENCE_ANDROID, ptr::null()) };
        let posted = post();
        if sync.is_null() {
            return (posted, Self::Submitted);
        }
        let fd = unsafe {
            if !posted {
                (api.flush)();
            }
            let fd = (api.duplicate)(display, sync);
            (api.destroy)(display, sync);
            fd
        };
        if fd < 0 {
            return (posted, Self::Submitted);
        }
        // EGL transfers a new descriptor independent of the destroyed sync.
        (posted, Self::Fence(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    unsafe fn into_fence(self, finish: unsafe extern "C" fn()) -> Option<OwnedFd> {
        match self {
            Self::Idle => None,
            Self::Fence(fd) => Some(fd),
            Self::Submitted => {
                // Missing native sync or failed export. Wait on the render thread.
                unsafe { finish() };
                None
            }
        }
    }

    unsafe fn release_guest(self, read: &FrameRead, finish: unsafe extern "C" fn()) {
        if let Some(fence) = unsafe { self.into_fence(finish) } {
            read.release_after(fence);
        }
    }
}

#[derive(Default)]
struct AhbSlot {
    buffer: Option<RetainedAhb>,
    access: GpuAccess,
}

#[derive(Clone, Copy)]
struct Fns {
    fences: Option<NativeFenceFns>,
    make_current: unsafe extern "C" fn(EGLDisplay, EGLSurface, EGLSurface, EGLContext) -> EGLBoolean,
    swap_buffers: unsafe extern "C" fn(EGLDisplay, EGLSurface) -> EGLBoolean,
    query_surface: unsafe extern "C" fn(EGLDisplay, EGLSurface, EGLint, *mut EGLint) -> EGLBoolean,
    destroy_surface: unsafe extern "C" fn(EGLDisplay, EGLSurface) -> EGLBoolean,
    destroy_context: unsafe extern "C" fn(EGLDisplay, EGLContext) -> EGLBoolean,
    terminate: unsafe extern "C" fn(EGLDisplay) -> EGLBoolean,
    clear_color: unsafe extern "C" fn(f32, f32, f32, f32),
    clear: unsafe extern "C" fn(GLbitfield),
    viewport: unsafe extern "C" fn(GLint, GLint, GLint, GLint),
    gen_textures: unsafe extern "C" fn(GLint, *mut GLuint),
    delete_textures: unsafe extern "C" fn(GLint, *const GLuint),
    bind_texture: unsafe extern "C" fn(GLenum, GLuint),
    create_shader: unsafe extern "C" fn(GLenum) -> GLuint,
    shader_source: unsafe extern "C" fn(GLuint, GLint, *const *const c_char, *const GLint),
    compile_shader: unsafe extern "C" fn(GLuint),
    get_shaderiv: unsafe extern "C" fn(GLuint, GLenum, *mut GLint),
    create_program: unsafe extern "C" fn() -> GLuint,
    attach_shader: unsafe extern "C" fn(GLuint, GLuint),
    link_program: unsafe extern "C" fn(GLuint),
    get_programiv: unsafe extern "C" fn(GLuint, GLenum, *mut GLint),
    use_program: unsafe extern "C" fn(GLuint),
    get_attrib_location: unsafe extern "C" fn(GLuint, *const c_char) -> GLint,
    enable_vertex_attrib_array: unsafe extern "C" fn(GLuint),
    vertex_attrib_pointer: unsafe extern "C" fn(GLuint, GLint, GLenum, u8, GLint, *const c_void),
    draw_arrays: unsafe extern "C" fn(GLenum, GLint, GLint),
    delete_shader: unsafe extern "C" fn(GLuint),
    delete_program: unsafe extern "C" fn(GLuint),
    create_image_khr: unsafe extern "C" fn(EGLDisplay, EGLContext, EGLint, *mut c_void, *const EGLint) -> EGLImage,
    destroy_image_khr: unsafe extern "C" fn(EGLDisplay, EGLImage) -> EGLBoolean,
    image_target_texture: unsafe extern "C" fn(GLenum, EGLImage),
    get_native_client_buffer: Option<unsafe extern "C" fn(*const c_void) -> EGLClientBuffer>,
    gen_framebuffers: unsafe extern "C" fn(GLint, *mut GLuint),
    delete_framebuffers: unsafe extern "C" fn(GLint, *const GLuint),
    bind_framebuffer: unsafe extern "C" fn(GLenum, GLuint),
    framebuffer_texture2d: unsafe extern "C" fn(GLenum, GLenum, GLenum, GLuint, GLint),
    check_framebuffer_status: unsafe extern "C" fn(GLenum) -> GLenum,
    tex_image_2d: unsafe extern "C" fn(GLenum, GLint, GLint, GLint, GLint, GLint, GLenum, GLenum, *const c_void),
    tex_sub_image_2d: unsafe extern "C" fn(GLenum, GLint, GLint, GLint, GLint, GLint, GLenum, GLenum, *const c_void),
    tex_parameteri: unsafe extern "C" fn(GLenum, GLenum, GLint),
    pixel_storei: unsafe extern "C" fn(GLenum, GLint),
    get_uniform_location: unsafe extern "C" fn(GLuint, *const c_char) -> GLint,
    uniform1i: unsafe extern "C" fn(GLint, GLint),
    uniform1f: unsafe extern "C" fn(GLint, f32),
    uniform2f: unsafe extern "C" fn(GLint, f32, f32),
    active_texture: unsafe extern "C" fn(GLenum),
    finish: unsafe extern "C" fn(),
    get_error: unsafe extern "C" fn() -> GLenum,
    get_string: unsafe extern "C" fn(GLenum) -> *const c_char,
}

pub struct EglGpuPresenter {
    fns: Fns,
    display: EGLDisplay,
    surface: EGLSurface,
    context: EGLContext,
    external: ImageProgram,
    shm: ImageProgram,
    staging_program: Option<ImageProgram>,
    texture: GLuint,
    /// Triple-buffered `wl_shm` upload textures so Mali/Adreno TBDR pipelines do not stall or
    /// ghost full-frame buffers when `glTexSubImage2D` runs on consecutive frames.
    shm_texs: [GLuint; 3],
    shm_ring: crate::shm_damage::DirtyBandRing<3>,
    shm_tex_idx: usize,
    shm_upload_frames: u64,
    shm_uploaded_rows: u64,
    shm_total_rows: u64,
    fbo: GLuint,
    fbo_tex: GLuint,
    staging_tex: GLuint,
    staging_pixels: Vec<u8>,
    staging_size: (GLint, GLint),
    width: i32,
    height: i32,
    mode: EglImportMode,
    has_dmabuf_ext: bool,
    has_bgra_ext: bool,
    ahb: Option<AhbFns>,
    cached_ahb: [AhbSlot; 2],
    cached_size: (u32, u32),
    ahb_ping: usize,
    ahb_double_buffer: bool,
    sticky_cpu_blit: bool,
    last_why: &'static str,
    /// Last successful blit duration for the present-fps meter (0 if no blit).
    last_blit_us: u64,
    /// Monotonic origin for present-fps `now_ms` (presenter lifetime).
    present_clock: Instant,
    fps_meter: crate::present_fps::PresentFpsMeter,
    /// CPU blit micros reference (calibrated once before GPU probe).
    cpu_blit_us_ref: u64,
    /// Consecutive GPU frames slower than CPU ref (+10%); sticky after threshold.
    gpu_worse_streak: u8,
    /// AHB scale in (0, 1]. The default is full resolution.
    present_scale: f32,
    ahb_import: bool,
    imported_ahb: Option<RetainedAhb>,
    /// Only slot zero is probed for export, once per allocation.
    ahb_pool: bool,
    frame_probe: crate::frame_probe::FrameProbeTracker,
}

unsafe impl Send for EglGpuPresenter {}

/// Partial EGL setup cleaned on failure before `EglGpuPresenter` is fully built.
struct EglBuild {
    destroy_surface: unsafe extern "C" fn(EGLDisplay, EGLSurface) -> EGLBoolean,
    destroy_context: unsafe extern "C" fn(EGLDisplay, EGLContext) -> EGLBoolean,
    terminate: unsafe extern "C" fn(EGLDisplay) -> EGLBoolean,
    make_current: unsafe extern "C" fn(EGLDisplay, EGLSurface, EGLSurface, EGLContext) -> EGLBoolean,
    display: EGLDisplay,
    surface: EGLSurface,
    context: EGLContext,
}

impl Drop for EglBuild {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.make_current)(self.display, ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
            if !self.surface.is_null() {
                (self.destroy_surface)(self.display, self.surface);
            }
            if !self.context.is_null() {
                (self.destroy_context)(self.display, self.context);
            }
            if !self.display.is_null() {
                (self.terminate)(self.display);
            }
        }
    }
}


fn ahb_double_buffer_from_env() -> bool {
    match std::env::var("LUNET_AHB_DOUBLE_BUFFER") {
        Ok(v) => {
            let t = v.trim();
            t == "1" || t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("yes")
        }
        Err(_) => false,
    }
}

fn present_scale_from_env() -> f32 {
    match std::env::var("LUNET_PRESENT_SCALE") {
        Ok(v) => {
            let t = v.trim();
            match t.parse::<f32>() {
                Ok(s) if (s - 1.0).abs() < 0.001 => 1.0,
                Ok(s) if (s - 0.5).abs() < 0.01 => 0.5,
                Ok(s) if (s - 0.75).abs() < 0.01 => 0.75,
                Ok(s) if s > 0.24 && s < 1.0 => s,
                _ => 1.0,
            }
        }
        Err(_) => 1.0,
    }
}

fn scaled_ahb_dims(src_w: u32, src_h: u32, scale: f32) -> (u32, u32) {
    if scale >= 0.999 {
        return (src_w.max(1), src_h.max(1));
    }
    let mut w = ((src_w as f32) * scale).round() as u32;
    let mut h = ((src_h as f32) * scale).round() as u32;
    w = w.max(1);
    h = h.max(1);
    // Prefer even edges for sampling stability.
    if w > 1 && (w % 2) == 1 {
        w -= 1;
    }
    if h > 1 && (h % 2) == 1 {
        h -= 1;
    }
    (w.max(1), h.max(1))
}


impl EglGpuPresenter {
    pub unsafe fn try_new(window: *mut c_void) -> Result<Self, String> {
        if window.is_null() {
            return Err("null ANativeWindow".into());
        }
        unsafe {
            let lib_egl = dlopen(c"libEGL.so");
            let lib_gles = dlopen(c"libGLESv2.so");
            if lib_egl.is_null() || lib_gles.is_null() {
                return Err("dlopen EGL/GLESv2 failed".into());
            }
            let get_display: unsafe extern "C" fn(EGLDisplay) -> EGLDisplay = sym(lib_egl, c"eglGetDisplay")?;
            let initialize: unsafe extern "C" fn(EGLDisplay, *mut EGLint, *mut EGLint) -> EGLBoolean =
                sym(lib_egl, c"eglInitialize")?;
            let bind_api: unsafe extern "C" fn(EGLint) -> EGLBoolean = sym(lib_egl, c"eglBindAPI")?;
            let choose_config: unsafe extern "C" fn(EGLDisplay, *const EGLint, *mut EGLConfig, EGLint, *mut EGLint) -> EGLBoolean =
                sym(lib_egl, c"eglChooseConfig")?;
            let create_window_surface: unsafe extern "C" fn(EGLDisplay, EGLConfig, *mut c_void, *const EGLint) -> EGLSurface =
                sym(lib_egl, c"eglCreateWindowSurface")?;
            let get_error: unsafe extern "C" fn() -> EGLint = sym(lib_egl, c"eglGetError")?;
            let create_context: unsafe extern "C" fn(EGLDisplay, EGLConfig, EGLContext, *const EGLint) -> EGLContext =
                sym(lib_egl, c"eglCreateContext")?;
            let make_current: unsafe extern "C" fn(EGLDisplay, EGLSurface, EGLSurface, EGLContext) -> EGLBoolean =
                sym(lib_egl, c"eglMakeCurrent")?;
            let swap_buffers: unsafe extern "C" fn(EGLDisplay, EGLSurface) -> EGLBoolean =
                sym(lib_egl, c"eglSwapBuffers")?;
            let query_surface: unsafe extern "C" fn(EGLDisplay, EGLSurface, EGLint, *mut EGLint) -> EGLBoolean =
                sym(lib_egl, c"eglQuerySurface")?;
            let destroy_surface: unsafe extern "C" fn(EGLDisplay, EGLSurface) -> EGLBoolean =
                sym(lib_egl, c"eglDestroySurface")?;
            let destroy_context: unsafe extern "C" fn(EGLDisplay, EGLContext) -> EGLBoolean =
                sym(lib_egl, c"eglDestroyContext")?;
            let terminate: unsafe extern "C" fn(EGLDisplay) -> EGLBoolean = sym(lib_egl, c"eglTerminate")?;
            let query_string: unsafe extern "C" fn(EGLDisplay, EGLint) -> *const c_char =
                sym(lib_egl, c"eglQueryString")?;
            let get_proc_address: unsafe extern "C" fn(*const c_char) -> *mut c_void =
                sym(lib_egl, c"eglGetProcAddress")?;

            let display = get_display(EGL_DEFAULT_DISPLAY);
            if display.is_null() {
                return Err("eglGetDisplay failed".into());
            }
            let mut major = 0;
            let mut minor = 0;
            if initialize(display, &mut major, &mut minor) != EGL_TRUE {
                return Err("eglInitialize failed".into());
            }
            // Own display early so later failures terminate it.
            let mut build = EglBuild {
                destroy_surface,
                destroy_context,
                terminate,
                make_current,
                display,
                surface: ptr::null_mut(),
                context: ptr::null_mut(),
            };
            let exts = query_string(display, EGL_EXTENSIONS);
            if exts.is_null() {
                return Err("no EGL extensions".into());
            }
            let ext_str = CStr::from_ptr(exts).to_string_lossy();
            let ahb_fns = AhbFns::load();
            let get_native = resolve_opt(get_proc_address, lib_egl, c"eglGetNativeClientBufferANDROID");
            let has_dmabuf = ext_str
                .split_ascii_whitespace()
                .any(|ext| ext == "EGL_EXT_image_dma_buf_import");
            let mode = if ahb_fns.is_some() && get_native.is_some() {
                EglImportMode::AhbAllocCpu
            } else if has_dmabuf {
                EglImportMode::DmaBufExt
            } else {
                return Err(format!(
                    "no AHB/EGL_NATIVE_BUFFER_ANDROID and no EGL_EXT_image_dma_buf_import (exts truncated: {})",
                    &ext_str.chars().take(160).collect::<String>()
                ));
            };
            // Without direct dma-buf import, GPU staging is opt-in.
            let force_gpu_blit =
                ahb_gpu_blit_probe_from_env(std::env::var_os("LUNET_AHB_GPU_BLIT").as_deref());
            let sticky_cpu_init = mode == EglImportMode::AhbAllocCpu && !has_dmabuf && !force_gpu_blit;
            let present_scale = present_scale_from_env();
            let ahb_double_buffer = ahb_double_buffer_from_env();
            let ahb_pool = super::ahb::ahb_pool_enabled();
            let ahb_import = super::ahb::ahb_import_enabled();
            if mode == EglImportMode::AhbAllocCpu {
                if sticky_cpu_init {
                    super::log::info(
                        "lunet-present: EGL mode=ahb-alloc-cpu dmabuf-ext=false staging=false",
                    );
                } else if has_dmabuf {
                    super::log::info(
                        "lunet-present: EGL mode=ahb-alloc dmabuf-ext=true blit=adaptive",
                    );
                } else {
                    super::log::info(
                        "lunet-present: EGL mode=ahb-alloc dmabuf-ext=false staging=true",
                    );
                }
                if (present_scale - 1.0).abs() > 0.001 {
                    super::log::info(&format!(
                        "lunet-present: LUNET_PRESENT_SCALE={present_scale}"
                    ));
                }
                if super::ahb::copy_reduce_enabled() {
                    super::log::info("lunet-present: LUNET_COPY_REDUCE=1");
                }
                if ahb_double_buffer {
                    super::log::info("lunet-present: LUNET_AHB_DOUBLE_BUFFER=1");
                }
                if ahb_pool {
                    super::log::info("lunet-present: LUNET_AHB_POOL=1");
                    if super::ahb::ahb_pool_force_fail() {
                        super::log::info("lunet-present: LUNET_AHB_POOL_FORCE_FAIL=1");
                    }
                    if ahb_import {
                        super::log::warn(
                            "lunet-present: AHB pool enabled, skipping the direct import probe",
                        );
                    }
                } else if ahb_import {
                    super::log::info("lunet-present: LUNET_AHB_IMPORT=1");
                }
            }

            let create_image_khr = resolve(get_proc_address, lib_egl, c"eglCreateImageKHR")?;
            let destroy_image_khr = resolve(get_proc_address, lib_egl, c"eglDestroyImageKHR")?;
            let image_target_texture = resolve(get_proc_address, lib_gles, c"glEGLImageTargetTexture2DOES")?;

            if bind_api(EGL_OPENGL_ES_API) != EGL_TRUE {
                return Err("eglBindAPI failed".into());
            }
            let attribs = [
                EGL_SURFACE_TYPE, EGL_WINDOW_BIT,
                EGL_RENDERABLE_TYPE, EGL_OPENGL_ES2_BIT,
                EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_ALPHA_SIZE, 8,
                EGL_NONE,
            ];
            let mut config: EGLConfig = ptr::null_mut();
            let mut num = 0;
            if choose_config(display, attribs.as_ptr(), &mut config, 1, &mut num) != EGL_TRUE || num < 1 {
                return Err("eglChooseConfig failed".into());
            }
            let surface = create_window_surface(display, config, window, ptr::null());
            if surface.is_null() {
                let err = get_error();
                return Err(format!("eglCreateWindowSurface failed eglGetError=0x{err:x}"));
            }
            build.surface = surface;
            let ctx_attribs = [EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE];
            let context = create_context(display, config, ptr::null_mut(), ctx_attribs.as_ptr());
            if context.is_null() {
                return Err("eglCreateContext failed".into());
            }
            build.context = context;
            if make_current(display, surface, surface, context) != EGL_TRUE {
                return Err("eglMakeCurrent failed".into());
            }

            let fns = Fns {
                fences: NativeFenceFns::load(&ext_str, get_proc_address, lib_egl, lib_gles),
                make_current,
                swap_buffers,
                query_surface,
                destroy_surface,
                destroy_context,
                terminate,
                clear_color: sym(lib_gles, c"glClearColor")?,
                clear: sym(lib_gles, c"glClear")?,
                viewport: sym(lib_gles, c"glViewport")?,
                gen_textures: sym(lib_gles, c"glGenTextures")?,
                delete_textures: sym(lib_gles, c"glDeleteTextures")?,
                bind_texture: sym(lib_gles, c"glBindTexture")?,
                create_shader: sym(lib_gles, c"glCreateShader")?,
                shader_source: sym(lib_gles, c"glShaderSource")?,
                compile_shader: sym(lib_gles, c"glCompileShader")?,
                get_shaderiv: sym(lib_gles, c"glGetShaderiv")?,
                create_program: sym(lib_gles, c"glCreateProgram")?,
                attach_shader: sym(lib_gles, c"glAttachShader")?,
                link_program: sym(lib_gles, c"glLinkProgram")?,
                get_programiv: sym(lib_gles, c"glGetProgramiv")?,
                use_program: sym(lib_gles, c"glUseProgram")?,
                get_attrib_location: sym(lib_gles, c"glGetAttribLocation")?,
                enable_vertex_attrib_array: sym(lib_gles, c"glEnableVertexAttribArray")?,
                vertex_attrib_pointer: sym(lib_gles, c"glVertexAttribPointer")?,
                draw_arrays: sym(lib_gles, c"glDrawArrays")?,
                delete_shader: sym(lib_gles, c"glDeleteShader")?,
                delete_program: sym(lib_gles, c"glDeleteProgram")?,
                create_image_khr: std::mem::transmute(create_image_khr),
                destroy_image_khr: std::mem::transmute(destroy_image_khr),
                image_target_texture: std::mem::transmute(image_target_texture),
                get_native_client_buffer: get_native.map(|p| std::mem::transmute(p)),
                gen_framebuffers: sym(lib_gles, c"glGenFramebuffers")?,
                delete_framebuffers: sym(lib_gles, c"glDeleteFramebuffers")?,
                bind_framebuffer: sym(lib_gles, c"glBindFramebuffer")?,
                framebuffer_texture2d: sym(lib_gles, c"glFramebufferTexture2D")?,
                check_framebuffer_status: sym(lib_gles, c"glCheckFramebufferStatus")?,
                tex_image_2d: sym(lib_gles, c"glTexImage2D")?,
                tex_sub_image_2d: sym(lib_gles, c"glTexSubImage2D")?,
                tex_parameteri: sym(lib_gles, c"glTexParameteri")?,
                pixel_storei: sym(lib_gles, c"glPixelStorei")?,
                get_uniform_location: sym(lib_gles, c"glGetUniformLocation")?,
                uniform1i: sym(lib_gles, c"glUniform1i")?,
                uniform1f: sym(lib_gles, c"glUniform1f")?,
                uniform2f: sym(lib_gles, c"glUniform2f")?,
                active_texture: sym(lib_gles, c"glActiveTexture")?,
                finish: sym(lib_gles, c"glFinish")?,
                get_error: sym(lib_gles, c"glGetError")?,
                get_string: sym(lib_gles, c"glGetString")?,
            };
            let gl_exts = {
                let p = (fns.get_string)(0x1F03);
                if p.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(p).to_string_lossy().into_owned()
                }
            };
            let has_bgra_ext = gl_exts.contains("GL_EXT_texture_format_BGRA8888")
                || gl_exts.contains("GL_APPLE_texture_format_BGRA8888");
            let external = ImageProgram::link(
                &fns,
                "external",
                concat!("#define EXTERNAL_TEXTURE\n", include_str!("present.glsl")),
            )?;
            let shm = ImageProgram::link(&fns, "shm", include_str!("present.glsl"))?;
            let staging_program = if !has_dmabuf && !sticky_cpu_init {
                Some(ImageProgram::link(&fns, "staging", BLIT_FRAGMENT)?)
            } else {
                None
            };
            let (upscale_mode, sharpen_strength) = crate::session_effects::current_filter();
            let mut texture = 0;
            let mut fbo_tex = 0;
            let mut staging_tex = 0;
            let mut shm_texs = [0u32; 3];
            let mut fbo = 0;
            (fns.gen_textures)(1, &mut texture);
            (fns.gen_textures)(1, &mut fbo_tex);
            (fns.gen_textures)(1, &mut staging_tex);
            (fns.gen_textures)(shm_texs.len() as GLint, shm_texs.as_mut_ptr());
            (fns.gen_framebuffers)(1, &mut fbo);
            super::log::info(&format!(
                "lunet-present: GLES GPU-blit ready fbo={fbo} bgra_ext={has_bgra_ext} dmabuf_ext={has_dmabuf} shm_gpu=1 shm_ring=3 upscale={} cas_sharpen={sharpen_strength:.2}",
                upscale_mode.label()
            ));

            let display = build.display;
            let surface = build.surface;
            let context = build.context;
            std::mem::forget(build);
            Ok(Self {
                fns,
                display,
                surface,
                context,
                external,
                shm,
                staging_program,
                texture,
                shm_texs,
                shm_ring: crate::shm_damage::DirtyBandRing::new(),
                shm_tex_idx: 0,
                shm_upload_frames: 0,
                shm_uploaded_rows: 0,
                shm_total_rows: 0,
                fbo,
                fbo_tex,
                staging_tex,
                staging_pixels: Vec::new(),
                staging_size: (0, 0),
                width: 1,
                height: 1,
                mode,
                has_dmabuf_ext: has_dmabuf,
                has_bgra_ext,
                ahb: if mode == EglImportMode::AhbAllocCpu { ahb_fns } else { None },
                cached_ahb: Default::default(),
                cached_size: (0, 0),
                ahb_ping: 0,
                ahb_double_buffer,
                sticky_cpu_blit: sticky_cpu_init,
                last_why: mode.why(),
                last_blit_us: 0,
                present_clock: Instant::now(),
                fps_meter: crate::present_fps::PresentFpsMeter::new(),
                cpu_blit_us_ref: 0,
                gpu_worse_streak: 0,
                present_scale,
                ahb_import: ahb_import && !ahb_pool,
                imported_ahb: None,
                ahb_pool,
                frame_probe: crate::frame_probe::FrameProbeTracker::default(),
            })
        }
    }

    pub fn import_mode(&self) -> EglImportMode {
        self.mode
    }

    pub fn why(&self) -> &'static str {
        self.last_why
    }

    pub fn window_size(&self) -> (u32, u32) {
        (self.width.max(0) as u32, self.height.max(0) as u32)
    }

    /// Query before importing an image so an unavailable surface needs no image cleanup.
    unsafe fn update_window_size(&mut self) -> Result<(), String> {
        let (mut w, mut h) = (0, 0);
        unsafe {
            if (self.fns.query_surface)(self.display, self.surface, EGL_WIDTH, &mut w) != EGL_TRUE
                || (self.fns.query_surface)(self.display, self.surface, EGL_HEIGHT, &mut h) != EGL_TRUE
                || w <= 0
                || h <= 0
            {
                return Err(format!("eglQuerySurface invalid size {w}x{h}"));
            }
        }
        self.width = w;
        self.height = h;
        Ok(())
    }

    unsafe fn set_present_viewport(&self, src: (u32, u32)) -> lunet_pc_runtime::compositor::DstRect {
        let rect = crate::guest_output::present_rect(src, self.window_size());
        // GLES starts at the bottom left. Keep negative origins for centered fill crops.
        let gl_y = self.height - (rect.y + rect.h as GLint);
        unsafe { (self.fns.viewport)(rect.x, gl_y, rect.w as GLint, rect.h as GLint) };
        rect
    }

    /// GPU-accelerated `wl_shm` present: uploads raw top-down 32bpp pixels (`RGBA`/`BGRA`/`RGBX`/`BGRX`)
    /// directly via `glTexSubImage2D` (dirty row-band only when Wayland damage is partial) and
    /// performs channel swizzle, opaque alpha enforcement, session scaling and bilinear upscale
    /// on the GPU (Mali & Adreno).
    ///
    /// # Safety
    /// Must be called on the present thread owning this EGL context while the underlying
    /// `ANativeWindow` is still live.
    pub unsafe fn present_shm(
        &mut self,
        pixels: &[u8],
        src_w: u32,
        src_h: u32,
        swizzle: crate::server::PixelSwizzle,
        dirty_y: Option<crate::shm_damage::RowBand>,
    ) -> Result<(u32, u32), String> {
        let Some(row_bytes) = (src_w as usize).checked_mul(4) else {
            return Err("shm row size overflow".into());
        };
        let Some(expected_bytes) = row_bytes.checked_mul(src_h as usize) else {
            return Err("shm frame size overflow".into());
        };
        if src_w == 0 || src_h == 0 || pixels.len() < expected_bytes {
            return Err(format!(
                "invalid shm frame {}x{} bytes={} need={expected_bytes}",
                src_w,
                src_h,
                pixels.len()
            ));
        }
        unsafe {
            if (self.fns.make_current)(self.display, self.surface, self.surface, self.context)
                != EGL_TRUE
            {
                return Err("eglMakeCurrent failed".into());
            }
            self.update_window_size()?;
            let slot = self.shm_tex_idx;
            self.shm_tex_idx = (slot + 1) % self.shm_texs.len();
            let tex = self.shm_texs[slot];
            self.shm_ring.record_frame(src_w, src_h, dirty_y);
            (self.fns.bind_framebuffer)(GL_FRAMEBUFFER, 0);
            (self.fns.active_texture)(GL_TEXTURE0);
            (self.fns.bind_texture)(GL_TEXTURE_2D, tex);
            (self.fns.pixel_storei)(GL_UNPACK_ALIGNMENT, 4);
            let uploaded_rows: u32 = match self.shm_ring.prepare_slot(slot, src_w, src_h) {
                crate::shm_damage::SlotUpload::FullAlloc => {
                    (self.fns.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR as GLint);
                    (self.fns.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR as GLint);
                    (self.fns.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE as GLint);
                    (self.fns.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE as GLint);
                    (self.fns.tex_image_2d)(
                        GL_TEXTURE_2D,
                        0,
                        GL_RGBA as GLint,
                        src_w as GLint,
                        src_h as GLint,
                        0,
                        GL_RGBA,
                        GL_UNSIGNED_BYTE,
                        pixels.as_ptr().cast(),
                    );
                    src_h
                }
                crate::shm_damage::SlotUpload::SubRows(band) => {
                    let byte_off = (band.y0 as usize).saturating_mul(row_bytes);
                    let rows = band.height();
                    (self.fns.tex_sub_image_2d)(
                        GL_TEXTURE_2D,
                        0,
                        0,
                        band.y0 as GLint,
                        src_w as GLint,
                        rows as GLint,
                        GL_RGBA,
                        GL_UNSIGNED_BYTE,
                        pixels[byte_off..].as_ptr().cast(),
                    );
                    rows
                }
                crate::shm_damage::SlotUpload::Skip => 0,
            };
            self.shm_upload_frames = self.shm_upload_frames.saturating_add(1);
            if self.shm_upload_frames == 10 || self.shm_upload_frames % 60 == 0 {
                let bgr = matches!(
                    swizzle,
                    crate::server::PixelSwizzle::Bgra | crate::server::PixelSwizzle::Bgrx
                );
                if let Some(sample) =
                    crate::frame_probe::sample_32bpp_grid(pixels, src_w, src_h, bgr)
                    && let Some(alert) = self.frame_probe.observe(sample)
                {
                    super::log::warn(&format!(
                        "lunet-present: frame-probe-alert kind={} consecutive={} avg_luma={} hash={:#018x}",
                        alert.kind.label(),
                        alert.consecutive,
                        alert.sample.avg_luma,
                        alert.sample.sample_hash,
                    ));
                }
            }
            self.shm_uploaded_rows = self.shm_uploaded_rows.saturating_add(u64::from(uploaded_rows));
            self.shm_total_rows = self.shm_total_rows.saturating_add(u64::from(src_h));
            if self.shm_upload_frames == 1 || self.shm_upload_frames % 120 == 0 {
                let pct = self
                    .shm_uploaded_rows
                    .saturating_mul(100)
                    .checked_div(self.shm_total_rows)
                    .unwrap_or(100);
                super::log::info(&format!(
                    "lunet-present: shm-upload-stats n={} last_rows={uploaded_rows}/{src_h} avg_row_pct={pct}% dirty_in={dirty_y:?}",
                    self.shm_upload_frames,
                ));
            }
            (self.fns.clear_color)(0.0, 0.0, 0.0, 1.0);
            (self.fns.clear)(GL_COLOR_BUFFER_BIT);
            let dst_rect = self.set_present_viewport((src_w, src_h));
            self.shm
                .present(&self.fns, (src_w, src_h), dst_rect, swizzle as GLint, false);
            if (self.fns.swap_buffers)(self.display, self.surface) != EGL_TRUE {
                return Err("eglSwapBuffers failed (shm)".into());
            }
            Ok(self.window_size())
        }
    }

    /// # Safety
    /// The presenter thread owns this EGL context and its native window must be live.
    /// The read token must belong to this dma-buf commit.
    pub unsafe fn present_dmabuf(
        &mut self,
        dmabuf: &Dmabuf,
        read: &FrameRead,
    ) -> Result<(u32, u32), String> {
        let present_t0 = std::time::Instant::now();
        let result = unsafe { self.present_dmabuf_try(dmabuf, read) };
        match result {
            Ok(cpu_sample) => {
                let (w, h) = self.window_size();
                let wall_us = u64::try_from(present_t0.elapsed().as_micros()).unwrap_or(u64::MAX);
                let copy = if cpu_sample.is_some() { "cpu" } else { "gpu" };
                let sample = cpu_sample.unwrap_or_else(|| CpuStageSample {
                    path: if self.last_blit_us > 0 {
                        "egl-gpu-blit"
                    } else {
                        self.why()
                    },
                    width: w,
                    height: h,
                    gpu_blit_us: self.last_blit_us,
                    ..Default::default()
                });
                crate::present_cpu_stats::record_success(sample.finish_egl(wall_us));
                let now_ms = self.present_clock.elapsed().as_millis() as u64;
                if let Some(snap) = self.fps_meter.record_success(now_ms, self.last_blit_us, w, h) {
                    let why = self.why();
                    let transport = match why {
                        "ahb-import-cfh" => "ahb-import",
                        "ahb-pool-share-fd" => "ahb-pool",
                        "dmabuf-egl" => "dmabuf-egl",
                        _ => "ahb-alloc",
                    };
                    super::log::info(&format!(
                        "lunet-present: compositor n={} dt_ms={} fps={:.2} fail={} backend=egl transport={} copy={} why={} {}x{} blit_us_avg={} blit_us_max={}",
                        snap.n,
                        snap.dt_ms,
                        snap.fps,
                        snap.fails,
                        transport,
                        copy,
                        why,
                        snap.w,
                        snap.h,
                        snap.blit_us_avg,
                        snap.blit_us_max
                    ));
                }
                Ok((w, h))
            }
            Err(e) => {
                self.fps_meter.record_failure();
                Err(e)
            }
        }
    }

    unsafe fn present_dmabuf_try(
        &mut self,
        dmabuf: &Dmabuf,
        read: &FrameRead,
    ) -> Result<Option<CpuStageSample>, String> {
        self.last_blit_us = 0;
        if dmabuf.format().modifier != Modifier::Linear {
            return Err("non-LINEAR modifier".into());
        }
        let guest_size = (dmabuf.width(), dmabuf.height());
        unsafe {
            if (self.fns.make_current)(self.display, self.surface, self.surface, self.context)
                != EGL_TRUE
            {
                return Err("eglMakeCurrent failed".into());
            }
            self.update_window_size()?;
            let (image, cpu_sample) = match self.mode {
                EglImportMode::AhbAllocCpu => {
                    match self.create_image_ahb_alloc_blit(dmabuf, read) {
                        Ok(blit) => blit,
                        Err(e) if self.has_dmabuf_ext => {
                            super::log::warn(&format!(
                                "lunet-present: AHB allocate+blit failed ({e}); fallback dmabuf-egl"
                            ));
                            self.last_blit_us = 0;
                            (self.create_image_dmabuf(dmabuf)?, None)
                        }
                        Err(e) => return Err(e),
                    }
                }
                EglImportMode::DmaBufExt => (self.create_image_dmabuf(dmabuf)?, None),
            };
            (self.fns.clear_color)(0.063, 0.063, 0.078, 1.0);
            (self.fns.clear)(GL_COLOR_BUFFER_BIT);
            let dst_rect = self.set_present_viewport(guest_size);
            (self.fns.bind_texture)(GL_TEXTURE_EXTERNAL_OES, self.texture);
            (self.fns.image_target_texture)(GL_TEXTURE_EXTERNAL_OES, image.handle);
            self.check_gl("binding present texture")?;
            let source = image.source.size(guest_size, self.cached_size);
            self.external
                .present(&self.fns, source, dst_rect, 0, dmabuf.y_inverted());
            let draw = self.check_gl("presenting EGLImage");
            let (posted, access) = GpuAccess::after_draw(self.fns.fences, self.display, || {
                draw.is_ok() && (self.fns.swap_buffers)(self.display, self.surface) == EGL_TRUE
            });
            match image.source {
                ImageSource::DmaBuf | ImageSource::ImportedAhb => {
                    access.release_guest(read, self.fns.finish);
                }
                ImageSource::AllocatedAhb(slot) => self.cached_ahb[slot].access = access,
            }
            draw?;
            if !posted {
                return Err("eglSwapBuffers failed".into());
            }
            // A per-frame layout mismatch must not disable later direct AHB imports.
            if matches!(image.source, ImageSource::DmaBuf)
                && self.mode == EglImportMode::AhbAllocCpu
                && !self.ahb_import
            {
                self.mode = EglImportMode::DmaBufExt;
                self.cached_ahb = Default::default();
                self.staging_pixels = Vec::new();
            }
            self.last_why = image.source.why(cpu_sample.as_ref(), self.ahb_pool);
            Ok(cpu_sample)
        }
    }

    unsafe fn check_gl(&self, stage: &str) -> Result<(), String> {
        let err = unsafe { (self.fns.get_error)() };
        if err != GL_NO_ERROR {
            return Err(format!("GL error {stage} 0x{err:x}"));
        }
        Ok(())
    }

    unsafe fn create_image_dmabuf(&self, dmabuf: &Dmabuf) -> Result<FrameImage, String> {
        let fourcc_u =
            crate::server::fourcc_raw(dmabuf.format().code).ok_or("unsupported fourcc")?;
        let width = dmabuf.width() as EGLint;
        let height = dmabuf.height() as EGLint;
        let stride = dmabuf.strides().next().ok_or("no stride")? as EGLint;
        let offset = dmabuf.offsets().next().unwrap_or(0) as EGLint;
        let fd = dmabuf.handles().next().ok_or("no fd")?.as_raw_fd();
        let attrs = [
            EGL_WIDTH, width,
            EGL_HEIGHT, height,
            EGL_LINUX_DRM_FOURCC_EXT, fourcc_u as EGLint,
            EGL_DMA_BUF_PLANE0_FD_EXT, fd,
            EGL_DMA_BUF_PLANE0_OFFSET_EXT, offset,
            EGL_DMA_BUF_PLANE0_PITCH_EXT, stride,
            EGL_NONE,
        ];
        unsafe {
            self.create_frame_image(
                ImageSource::DmaBuf,
                EGL_LINUX_DMA_BUF_EXT,
                ptr::null_mut(),
                attrs.as_ptr(),
            )
            .map_err(String::from)
        }
    }

    unsafe fn create_image_ahb(
        &self,
        buf: *mut super::ahb::AHardwareBuffer,
        source: ImageSource,
    ) -> Result<FrameImage, &'static str> {
        let get_native = self
            .fns
            .get_native_client_buffer
            .ok_or("eglGetNativeClientBufferANDROID missing")?;
        let client = unsafe { get_native(buf) };
        if client.is_null() {
            return Err("eglGetNativeClientBufferANDROID returned null");
        }
        unsafe { self.create_frame_image(source, EGL_NATIVE_BUFFER_ANDROID, client, ptr::null()) }
    }

    unsafe fn create_frame_image(
        &self,
        source: ImageSource,
        target: EGLint,
        client: EGLClientBuffer,
        attrs: *const EGLint,
    ) -> Result<FrameImage, &'static str> {
        let handle = unsafe {
            (self.fns.create_image_khr)(self.display, ptr::null_mut(), target, client, attrs)
        };
        if handle.is_null() {
            return Err(match source {
                ImageSource::DmaBuf => "eglCreateImageKHR dma-buf failed",
                _ => "eglCreateImageKHR EGL_NATIVE_BUFFER_ANDROID failed",
            });
        }
        Ok(FrameImage {
            handle,
            display: self.display,
            destroy: self.fns.destroy_image_khr,
            source,
        })
    }

    unsafe fn create_image_ahb_alloc_blit(
        &mut self,
        dmabuf: &Dmabuf,
        read: &FrameRead,
    ) -> Result<(FrameImage, Option<CpuStageSample>), String> {
        let ahb = self.ahb.ok_or("AHB fns missing")?;
        if self.ahb_import {
            match unsafe { self.try_import_ahb_image(dmabuf) } {
                Ok(image) => return Ok((image, None)),
                // Layout is a per-buffer property. A later buffer may still import.
                Err("ahb-import-shape-mismatch") => {}
                Err(reason) => {
                    self.ahb_import = false;
                    super::log::warn(&format!(
                        "lunet-present: AHB import disabled, using allocation why_probe={reason}"
                    ));
                }
            }
            self.imported_ahb = None;
        }

        let src_w = dmabuf.width();
        let src_h = dmabuf.height();
        let (mut width, mut height) = scaled_ahb_dims(src_w, src_h, self.present_scale);
        if self.cached_ahb[0].buffer.is_none() || self.cached_size != (width, height) {
            self.cached_ahb = Default::default();
            self.ahb_ping = 0;
            self.cpu_blit_us_ref = 0;
            self.gpu_worse_streak = 0;
            let buf0 = match unsafe { ahb.allocate_frame(width, height) } {
                Ok((b, _)) => b,
                Err(e) if (self.present_scale - 1.0).abs() > 0.001 => {
                    super::log::warn(&format!(
                        "lunet-present: scaled AHB allocate {width}x{height} failed ({e}); fallback scale=1.0"
                    ));
                    self.present_scale = 1.0;
                    width = src_w;
                    height = src_h;
                    unsafe { ahb.allocate_frame(src_w, src_h)?.0 }
                }
                Err(e) => return Err(e),
            };
            self.cached_ahb[0].buffer = Some(unsafe { ahb.take_owned(buf0) });
            self.cached_size = (width, height);
            if self.ahb_pool {
                match unsafe { ahb.export_plane(buf0) } {
                    Ok(meta) => super::log::info(&format!(
                        "lunet-present: AHB pool exportable plane={}",
                        meta.plane_idx
                    )),
                    Err(e) => {
                        self.ahb_pool = false;
                        super::log::warn(&format!(
                            "lunet-present: AHB pool export disabled why_probe={}",
                            e.probe_tag()
                        ));
                    }
                }
            }
            if self.ahb_double_buffer {
                match unsafe { ahb.allocate_frame(width, height) } {
                    Ok((b1, _)) => {
                        self.cached_ahb[1].buffer = Some(unsafe { ahb.take_owned(b1) });
                    }
                    Err(e) => {
                        super::log::warn(&format!(
                            "lunet-present: AHB double-buffer slot1 allocate failed ({e}); sticky single-buffer"
                        ));
                        self.ahb_double_buffer = false;
                    }
                }
            }
        }

        let slot = self.ahb_ping;
        if self.ahb_double_buffer {
            self.ahb_ping ^= 1;
        }
        let buf = self.cached_ahb[slot]
            .buffer
            .as_ref()
            .ok_or("cached AHB missing")?
            .as_ptr();
        let source = ImageSource::AllocatedAhb(slot);

        // Measure a CPU baseline before trying the 1:1 GPU blit.
        let scaled = (width, height) != (src_w, src_h);
        if !self.sticky_cpu_blit && !scaled && self.cpu_blit_us_ref > 0 {
            let t0 = Instant::now();
            // A failed blit can have queued writes before returning to the CPU path.
            // A posted window draw replaces this marker with its later read fence.
            self.cached_ahb[slot].access = GpuAccess::Submitted;
            match unsafe { self.blit_dmabuf_gpu_into_ahb(buf, source, dmabuf, read) } {
                Ok(frame) => {
                    let gpu_us = u64::try_from(t0.elapsed().as_micros()).unwrap_or(u64::MAX).max(1);
                    self.last_blit_us = gpu_us;
                    if prefer_cpu(&mut self.gpu_worse_streak, gpu_us, self.cpu_blit_us_ref) {
                        self.sticky_cpu_blit = true;
                        self.staging_pixels = Vec::new();
                        super::log::warn(&format!(
                            "lunet-present: GPU blit submission slower than CPU (submit_us={gpu_us} cpu_ref={}); sticky ahb-alloc-cpu",
                            self.cpu_blit_us_ref
                        ));
                    }
                    return Ok(frame);
                }
                Err(e) => {
                    self.sticky_cpu_blit = true;
                    self.staging_pixels = Vec::new();
                    super::log::warn(&format!(
                        "lunet-present: GPU blit into AHB failed ({e}); sticky ahb-alloc-cpu"
                    ));
                }
            }
        }

        let t0 = Instant::now();
        let access = std::mem::take(&mut self.cached_ahb[slot].access);
        let fence = unsafe { access.into_fence(self.fns.finish) };
        let sample = unsafe { ahb.blit_dmabuf_cpu(buf, dmabuf, fence) }.inspect_err(|_| {
            // A failed lock consumed the fd but did not grant exclusive access.
            self.cached_ahb = Default::default();
        })?;
        self.last_blit_us = u64::try_from(t0.elapsed().as_micros()).unwrap_or(u64::MAX);
        if !scaled && !self.sticky_cpu_blit && self.cpu_blit_us_ref == 0 {
            self.cpu_blit_us_ref = self.last_blit_us.max(1);
        }
        Ok((unsafe { self.create_image_ahb(buf, source) }?, Some(sample)))
    }

    unsafe fn try_import_ahb_image(&mut self, dmabuf: &Dmabuf) -> Result<FrameImage, &'static str> {
        let ahb = self.ahb.ok_or("ahb-import-no-fns")?;
        let buf = unsafe { ahb.import_from_handle_probe(dmabuf) }.map_err(|e| e.probe_tag())?;
        let owner = unsafe { ahb.take_owned(buf) };
        let image = unsafe { self.create_image_ahb(owner.as_ptr(), ImageSource::ImportedAhb) }
            .map_err(|_| "ahb-import-egl-fail")?;
        self.imported_ahb = Some(owner);
        Ok(image)
    }

    unsafe fn blit_dmabuf_gpu_into_ahb(
        &mut self,
        buf: *mut super::ahb::AHardwareBuffer,
        source: ImageSource,
        dmabuf: &Dmabuf,
        read: &FrameRead,
    ) -> Result<(FrameImage, Option<CpuStageSample>), String> {
        let width = dmabuf.width() as GLint;
        let height = dmabuf.height() as GLint;
        if width <= 0 || height <= 0 {
            return Err("empty dmabuf".into());
        }
        // Keep the FBO target for the window draw. Both draws use this context.
        let ahb_image = unsafe { self.create_image_ahb(buf, source) }?;
        let mut src_image = None;
        let result = (|| unsafe {
            let mut staging_sample = None;
            (self.fns.bind_texture)(GL_TEXTURE_2D, self.fbo_tex);
            (self.fns.image_target_texture)(GL_TEXTURE_2D, ahb_image.handle);
            self.check_gl("binding AHB framebuffer texture")?;
            (self.fns.bind_framebuffer)(GL_FRAMEBUFFER, self.fbo);
            (self.fns.framebuffer_texture2d)(
                GL_FRAMEBUFFER,
                GL_COLOR_ATTACHMENT0,
                GL_TEXTURE_2D,
                self.fbo_tex,
                0,
            );
            let status = (self.fns.check_framebuffer_status)(GL_FRAMEBUFFER);
            if status != GL_FRAMEBUFFER_COMPLETE {
                return Err(format!("AHB FBO incomplete status=0x{status:x}"));
            }
            (self.fns.viewport)(0, 0, width, height);

            if self.has_dmabuf_ext {
                let image = self.create_image_dmabuf(dmabuf)?;
                (self.fns.active_texture)(GL_TEXTURE0);
                (self.fns.bind_texture)(GL_TEXTURE_EXTERNAL_OES, self.staging_tex);
                (self.fns.image_target_texture)(GL_TEXTURE_EXTERNAL_OES, image.handle);
                self.check_gl("binding dma-buf source")?;
                src_image = Some(image);
                // Apply filtering only once, on the final draw to the window.
                (self.fns.use_program)(self.external.id);
                (self.fns.uniform1i)(self.external.upscale_mode, 0);
                (self.fns.uniform1f)(self.external.sharpen, 0.0);
                self.external.draw(&self.fns, false);
                // This draw finishes reading the guest. The later window draw reads
                // the allocated slot and must track a separate completion.
                let (_, access) = GpuAccess::after_draw(self.fns.fences, self.display, || false);
                access.release_guest(read, self.fns.finish);
            } else {
                let staging = self.staging_program.as_ref().ok_or("staging not enabled")?;
                let mut sample = AhbFns::pack_dmabuf_bgra(dmabuf, &mut self.staging_pixels)?;
                sample.path = "egl-cpu-staging";
                let format = if self.has_bgra_ext {
                    GL_BGRA_EXT
                } else {
                    let t0 = Instant::now();
                    for px in self.staging_pixels.chunks_exact_mut(4) {
                        px.swap(0, 2);
                    }
                    sample.pixel_copy_us = sample.pixel_copy_us.saturating_add(
                        u64::try_from(t0.elapsed().as_micros()).unwrap_or(u64::MAX),
                    );
                    GL_RGBA
                };
                staging_sample = Some((sample, Instant::now()));
                (self.fns.pixel_storei)(GL_UNPACK_ALIGNMENT, 1);
                (self.fns.active_texture)(GL_TEXTURE0);
                (self.fns.bind_texture)(GL_TEXTURE_2D, self.staging_tex);
                let pixels = self.staging_pixels.as_ptr().cast();
                if self.staging_size == (width, height) {
                    (self.fns.tex_sub_image_2d)(
                        GL_TEXTURE_2D,
                        0,
                        0,
                        0,
                        width,
                        height,
                        format,
                        GL_UNSIGNED_BYTE,
                        pixels,
                    );
                } else {
                    (self.fns.tex_parameteri)(
                        GL_TEXTURE_2D,
                        GL_TEXTURE_MIN_FILTER,
                        GL_LINEAR as GLint,
                    );
                    (self.fns.tex_parameteri)(
                        GL_TEXTURE_2D,
                        GL_TEXTURE_MAG_FILTER,
                        GL_LINEAR as GLint,
                    );
                    (self.fns.tex_parameteri)(
                        GL_TEXTURE_2D,
                        GL_TEXTURE_WRAP_S,
                        GL_CLAMP_TO_EDGE as GLint,
                    );
                    (self.fns.tex_parameteri)(
                        GL_TEXTURE_2D,
                        GL_TEXTURE_WRAP_T,
                        GL_CLAMP_TO_EDGE as GLint,
                    );
                    (self.fns.tex_image_2d)(
                        GL_TEXTURE_2D,
                        0,
                        format as GLint,
                        width,
                        height,
                        0,
                        format,
                        GL_UNSIGNED_BYTE,
                        pixels,
                    );
                    self.staging_size = (width, height);
                }
                self.check_gl("uploading staging texture")?;
                (self.fns.use_program)(staging.id);
                staging.draw(&self.fns, false);
            }

            self.check_gl("blitting into AHB")?;
            let cpu = staging_sample.map(|(mut sample, start)| {
                sample.gpu_blit_us = u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX);
                sample
            });
            Ok((ahb_image, cpu))
        })();

        unsafe {
            (self.fns.bind_framebuffer)(GL_FRAMEBUFFER, 0);
            (self.fns.bind_texture)(GL_TEXTURE_2D, 0);
            (self.fns.bind_texture)(GL_TEXTURE_EXTERNAL_OES, 0);
        }
        drop(src_image);
        result
    }
}

impl Drop for EglGpuPresenter {
    fn drop(&mut self) {
        unsafe {
            if (self.fns.make_current)(self.display, self.surface, self.surface, self.context)
                == EGL_TRUE
            {
                (self.fns.bind_framebuffer)(GL_FRAMEBUFFER, 0);
                if self.fbo != 0 {
                    (self.fns.delete_framebuffers)(1, &self.fbo);
                }
                let texs = [
                    self.texture,
                    self.fbo_tex,
                    self.staging_tex,
                    self.shm_texs[0],
                    self.shm_texs[1],
                    self.shm_texs[2],
                ];
                (self.fns.delete_textures)(texs.len() as GLint, texs.as_ptr());
                (self.fns.delete_program)(self.external.id);
                (self.fns.delete_program)(self.shm.id);
                if let Some(staging) = &self.staging_program {
                    (self.fns.delete_program)(staging.id);
                }
            }
            let _ = (self.fns.make_current)(
                self.display,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            (self.fns.destroy_surface)(self.display, self.surface);
            (self.fns.destroy_context)(self.display, self.context);
            (self.fns.terminate)(self.display);
        }
    }
}

pub fn path_tag() -> PresentPathTag {
    PresentPathTag::B1Gpu
}

unsafe fn dlopen(name: &CStr) -> *mut c_void {
    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: i32) -> *mut c_void;
    }
    unsafe { dlopen(name.as_ptr(), 1) }
}

unsafe fn dlsym(lib: *mut c_void, name: &CStr) -> *mut c_void {
    unsafe extern "C" {
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }
    unsafe { dlsym(lib, name.as_ptr()) }
}

unsafe fn sym<T>(lib: *mut c_void, name: &CStr) -> Result<T, String> {
    let p = unsafe { dlsym(lib, name) };
    if p.is_null() {
        Err(format!("missing symbol {}", name.to_string_lossy()))
    } else {
        Ok(unsafe { std::mem::transmute_copy(&p) })
    }
}

unsafe fn resolve(
    get_proc_address: unsafe extern "C" fn(*const c_char) -> *mut c_void,
    lib: *mut c_void,
    name: &CStr,
) -> Result<*mut c_void, String> {
    let mut p = unsafe { get_proc_address(name.as_ptr()) };
    if p.is_null() {
        p = unsafe { dlsym(lib, name) };
    }
    if p.is_null() {
        Err(format!("missing {}", name.to_string_lossy()))
    } else {
        Ok(p)
    }
}

unsafe fn resolve_opt(
    get_proc_address: unsafe extern "C" fn(*const c_char) -> *mut c_void,
    lib: *mut c_void,
    name: &CStr,
) -> Option<*mut c_void> {
    unsafe { resolve(get_proc_address, lib, name).ok() }
}

const VERTEX: &str = "
attribute vec2 aPos;
uniform float uYScale;
varying vec2 vUv;
void main() {
    vUv = vec2(aPos.x * 0.5 + 0.5, 0.5 + aPos.y * uYScale);
    gl_Position = vec4(aPos, 0.0, 1.0);
}";
const BLIT_FRAGMENT: &str = "precision mediump float;\nuniform sampler2D uTex;\nvarying vec2 vUv;\nvoid main(){ gl_FragColor = texture2D(uTex, vUv); }";

struct ImageProgram {
    id: GLuint,
    position: GLint,
    y_scale: GLint,
    swizzle: GLint,
    upscale_mode: GLint,
    sharpen: GLint,
    texel_size: GLint,
    src_size: GLint,
}

impl ImageProgram {
    // All programs belong to the presenter's current ES context. Texture unit
    // zero is fixed for their lifetime, including offscreen AHB copies.
    unsafe fn link(gl: &Fns, label: &str, fragment: &str) -> Result<Self, String> {
        unsafe {
            let id = (gl.create_program)();
            for (kind, stage, source) in [
                (GL_VERTEX_SHADER, "vertex", VERTEX),
                (GL_FRAGMENT_SHADER, "fragment", fragment),
            ] {
                let shader = (gl.create_shader)(kind);
                let text = source.as_ptr().cast();
                let len = source.len() as GLint;
                (gl.shader_source)(shader, 1, &text, &len);
                (gl.compile_shader)(shader);
                let mut ok = 0;
                (gl.get_shaderiv)(shader, GL_COMPILE_STATUS, &mut ok);
                if ok == 0 {
                    (gl.delete_shader)(shader);
                    (gl.delete_program)(id);
                    return Err(format!("{label} {stage} shader compile failed"));
                }
                (gl.attach_shader)(id, shader);
                // Attached shaders remain live until the program is deleted.
                (gl.delete_shader)(shader);
            }
            (gl.link_program)(id);
            let mut ok = 0;
            (gl.get_programiv)(id, GL_LINK_STATUS, &mut ok);
            if ok == 0 {
                (gl.delete_program)(id);
                return Err(format!("{label} program link failed"));
            }
            (gl.use_program)(id);
            let uniform = |name: &CStr| (gl.get_uniform_location)(id, name.as_ptr());
            (gl.uniform1i)(uniform(c"uTex"), 0);
            (gl.use_program)(0);
            Ok(Self {
                id,
                position: (gl.get_attrib_location)(id, c"aPos".as_ptr()),
                y_scale: uniform(c"uYScale"),
                swizzle: uniform(c"uSwizzle"),
                upscale_mode: uniform(c"uUpscaleMode"),
                sharpen: uniform(c"uSharpen"),
                texel_size: uniform(c"uTexelSize"),
                src_size: uniform(c"uSrcSize"),
            })
        }
    }

    unsafe fn present(
        &self,
        gl: &Fns,
        (width, height): (u32, u32),
        dst: lunet_pc_runtime::compositor::DstRect,
        swizzle: GLint,
        y_inverted: bool,
    ) {
        let (upscale, sharpen) = crate::session_effects::current_filter();
        let (mode, strength, dx, dy) = crate::cas_sharpen::effective_upscale_uniforms(
            upscale,
            sharpen,
            width,
            height,
            dst.w,
            dst.h,
        );
        unsafe {
            (gl.use_program)(self.id);
            if self.swizzle >= 0 {
                (gl.uniform1i)(self.swizzle, swizzle);
            }
            (gl.uniform1i)(self.upscale_mode, mode);
            (gl.uniform1f)(self.sharpen, strength);
            (gl.uniform2f)(self.texel_size, dx, dy);
            (gl.uniform2f)(self.src_size, width.max(1) as f32, height.max(1) as f32);
            // Guest rows start at the top unless Y_INVERT is set. Only the
            // final draw changes origin. Offscreen copies preserve row order.
            self.draw(gl, !y_inverted);
        }
    }

    unsafe fn draw(&self, gl: &Fns, flip_y: bool) {
        static QUAD: [f32; 12] = [
            -1.0, -1.0, 1.0, -1.0, -1.0, 1.0, -1.0, 1.0, 1.0, -1.0, 1.0, 1.0,
        ];
        // This ES 2 context uses client-side vertex arrays for the entire pass.
        unsafe {
            (gl.uniform1f)(self.y_scale, if flip_y { -0.5 } else { 0.5 });
            if self.position >= 0 {
                let pos = self.position as GLuint;
                (gl.enable_vertex_attrib_array)(pos);
                (gl.vertex_attrib_pointer)(pos, 2, GL_FLOAT, 0, 0, QUAD.as_ptr().cast());
            }
            (gl.draw_arrays)(GL_TRIANGLES, 0, 6);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::os::fd::IntoRawFd;
    use std::os::unix::net::UnixStream;

    thread_local! {
        static CALLS: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    }

    fn record(call: &'static str) {
        CALLS.with_borrow_mut(|calls| calls.push(call));
    }

    unsafe extern "C" fn create(
        display: EGLDisplay,
        kind: GLenum,
        attrs: *const EGLint,
    ) -> EGLSync {
        record("create");
        if kind == EGL_SYNC_NATIVE_FENCE_ANDROID && attrs.is_null() {
            display
        } else {
            ptr::null_mut()
        }
    }

    unsafe extern "C" fn duplicate(_: EGLDisplay, sync: EGLSync) -> EGLint {
        record("dup");
        // A non-null fake sync is the caller's descriptor slot.
        let fd = unsafe { &mut *sync.cast::<Option<OwnedFd>>() };
        fd.take().map_or(-1, IntoRawFd::into_raw_fd)
    }

    unsafe extern "C" fn destroy(_: EGLDisplay, _: EGLSync) -> EGLBoolean {
        record("destroy");
        EGL_TRUE
    }

    unsafe extern "C" fn flush() {
        record("flush");
    }

    unsafe extern "C" fn finish() {
        record("finish");
    }

    const FENCES: NativeFenceFns = NativeFenceFns {
        create,
        destroy,
        duplicate,
        flush,
    };

    #[test]
    fn successful_swap_flushes_implicitly_and_failed_swap_still_exports() {
        for swap_ok in [true, false] {
            let (fd, _peer) = UnixStream::pair().unwrap();
            let original = fd.as_raw_fd();
            let mut exported = Some(OwnedFd::from(fd));
            let display = ptr::from_mut(&mut exported).cast();
            let (posted, access) = unsafe {
                GpuAccess::after_draw(Some(FENCES), display, || {
                    record("swap");
                    swap_ok
                })
            };
            assert_eq!(posted, swap_ok);
            assert!(exported.is_none());
            let fd = unsafe { access.into_fence(finish) }.unwrap();
            assert_eq!(fd.as_raw_fd(), original);
            let calls = CALLS.take();
            if swap_ok {
                assert_eq!(calls, ["create", "swap", "dup", "destroy"]);
            } else {
                assert_eq!(calls, ["create", "swap", "flush", "dup", "destroy"]);
            }
        }
    }

    #[test]
    fn missing_sync_and_failed_exports_wait_only_when_reusing_the_buffer() {
        let mut no_fd: Option<OwnedFd> = None;
        let failed_dup: EGLDisplay = ptr::from_mut(&mut no_fd).cast();
        for (api, display, expected) in [
            (None, ptr::null_mut(), &["swap"][..]),
            (Some(FENCES), ptr::null_mut(), &["create", "swap"][..]),
            (
                Some(FENCES),
                failed_dup,
                &["create", "swap", "dup", "destroy"][..],
            ),
        ] {
            let (posted, access) = unsafe {
                GpuAccess::after_draw(api, display, || {
                    record("swap");
                    true
                })
            };
            assert!(posted);
            assert_eq!(CALLS.take(), expected);
            assert!(unsafe { access.into_fence(finish) }.is_none());
            assert_eq!(CALLS.take(), ["finish"]);
        }
        assert!(unsafe { GpuAccess::Idle.into_fence(finish) }.is_none());
        assert!(CALLS.take().is_empty());
    }

    #[test]
    fn direct_import_after_scaled_copy_uses_the_guest_extent() {
        let guest = (1920, 1080);
        let cached = scaled_ahb_dims(guest.0, guest.1, 0.5);
        assert_eq!(ImageSource::AllocatedAhb(0).size(guest, cached), (960, 540));
        for source in [ImageSource::ImportedAhb, ImageSource::DmaBuf] {
            assert_eq!(source.size(guest, cached), guest);
        }
    }

    #[test]
    fn cpu_uploads_stay_cpu_copies_even_when_the_target_is_exportable() {
        let staging = CpuStageSample {
            gpu_blit_us: 10,
            pixel_copy_us: 20,
            ..Default::default()
        };
        let first = ImageSource::AllocatedAhb(0);
        let second = ImageSource::AllocatedAhb(1);
        assert_eq!(first.why(Some(&staging), true), "ahb-alloc-cpu");
        assert_eq!(second.why(Some(&staging), false), "ahb-alloc-cpu");
        assert_eq!(first.why(None, true), "ahb-pool-share-fd");
        assert_eq!(second.why(None, true), "ahb-alloc-gpu");
    }
}
