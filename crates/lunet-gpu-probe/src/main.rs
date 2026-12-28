//! `lunet-gpu-probe egl|glx`: create one GL context the way a guest program would (EGL on the
//! platform `EGL_PLATFORM` selects, or GLX on `DISPLAY` with a pbuffer), print one report line
//! (renderer, classified backend, clear-colour readback) and exit 0 only when the context is on a
//! GPU path and the readback is correct, 1 when it rendered in software or failed.
//!
//! `lunet-gpu-probe glxbench [frames] [width] [height]`: map a double-buffered GLX window on
//! `DISPLAY`, clear and swap `frames` times and report the achieved frame rate, i.e. the cost of
//! the whole present path (GL driver → X server → compositor), not shader throughput.
//!
//! `lunet-gpu-probe glxpresent [frames] [width] [height]`: the session gate. Same window loop,
//! then the last frames clear to the probe colour and the pixel is read back from the X server
//! (`XGetImage`), so `result=ok` means a GPU context *and* frames that reached the server; a
//! driver that renders but never presents (Zink on an Xwayland without DRI3) fails here.
//!
//! It only dlopens the rootfs' own libEGL/libGL/libX11; it is never part of the app process.

fn main() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let fields = match std::env::args().nth(1).as_deref() {
            Some("egl") => linux::egl(),
            Some("glx") => linux::glx(),
            Some("glxbench") => {
                let arg = |i: usize, default: u32| {
                    std::env::args()
                        .nth(i)
                        .and_then(|a| a.parse().ok())
                        .unwrap_or(default)
                };
                linux::glx_bench(arg(2, 600), arg(3, 1280), arg(4, 800), false)
            }
            Some("glxpresent") => {
                let arg = |i: usize, default: u32| {
                    std::env::args()
                        .nth(i)
                        .and_then(|a| a.parse().ok())
                        .unwrap_or(default)
                };
                linux::glx_bench(arg(2, 30), arg(3, 64), arg(4, 64), true)
            }
            Some("vkcollect") => {
                let icd_arg = std::env::args().nth(2);
                let out_arg = std::env::args().nth(3);
                linux::vk_collect(icd_arg.as_deref(), out_arg.as_deref())
            }
            _ => {
                eprintln!(
                    "usage: lunet-gpu-probe egl|glx|glxbench|glxpresent|vkcollect [args...]"
                );
                std::process::exit(2);
            }
        };
        let ok = fields.iter().any(|(k, v)| *k == "result" && v == "ok");
        println!("{}", lunet_gpu_probe::report_line(&fields));
        std::process::exit(if ok { 0 } else { 1 });
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        eprintln!("lunet-gpu-probe: guest-only binary (aarch64 glibc Linux)");
        std::process::exit(2);
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod linux {
    use lunet_gpu_probe::{
        CLEAR_RGBA, GlBackend, classify_renderer, decode_true_color, present_ok, read_pixel,
        readback_ok,
    };
    use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_ulong, c_void};
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicI32, Ordering};

    pub type Fields = Vec<(&'static str, String)>;

    const RTLD_LAZY: c_int = 1;
    const RTLD_NOW: c_int = 2;

    unsafe extern "C" {
        fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
        fn dlerror() -> *const c_char;
    }

    fn dl_error() -> String {
        // SAFETY: dlerror returns NULL or a NUL-terminated thread-local string.
        let e = unsafe { dlerror() };
        if e.is_null() {
            "unknown".into()
        } else {
            // SAFETY: non-null dlerror result is a valid C string until the next dl* call.
            unsafe { CStr::from_ptr(e) }.to_string_lossy().into_owned()
        }
    }

    /// A library opened for the rest of the process (never dlclosed: driver threads may outlive
    /// the probe's own use of it).
    struct Lib(*mut c_void);

    impl Lib {
        fn open(name: &str) -> Result<Self, String> {
            Self::open_flags(name, RTLD_NOW)
        }

        fn open_lazy(name: &str) -> Result<Self, String> {
            Self::open_flags(name, RTLD_LAZY)
        }

        fn open_flags(name: &str, flags: c_int) -> Result<Self, String> {
            let c = CString::new(name).map_err(|e| e.to_string())?;
            // SAFETY: NUL-terminated name; caller selects RTLD_NOW or RTLD_LAZY.
            let h = unsafe { dlopen(c.as_ptr(), flags) };
            if h.is_null() {
                Err(format!("dlopen {name}: {}", dl_error()))
            } else {
                Ok(Self(h))
            }
        }

        fn raw(&self, name: &str) -> *mut c_void {
            let Ok(c) = CString::new(name) else {
                return null_mut();
            };
            // SAFETY: valid handle from dlopen and NUL-terminated symbol name.
            unsafe { dlsym(self.0, c.as_ptr()) }
        }

        /// # Safety
        /// `T` must be the `unsafe extern "C" fn` type of the C symbol `name`.
        unsafe fn sym<T: Copy>(&self, name: &str) -> Result<T, String> {
            // SAFETY: forwarded to the caller's contract on `T`.
            unsafe { cast(self.raw(name), name) }
        }
    }

    /// # Safety
    /// `T` must be the `unsafe extern "C" fn` type of the function `p` points to.
    unsafe fn cast<T: Copy>(p: *mut c_void, name: &str) -> Result<T, String> {
        if p.is_null() {
            return Err(format!("missing symbol {name}"));
        }
        assert_eq!(size_of::<T>(), size_of::<*mut c_void>());
        // SAFETY: same size, and the caller guarantees the function type.
        Ok(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&p) })
    }

    type GetString = unsafe extern "C" fn(c_uint) -> *const u8;
    type ClearColor = unsafe extern "C" fn(f32, f32, f32, f32);
    type Clear = unsafe extern "C" fn(c_uint);
    type Finish = unsafe extern "C" fn();
    type ReadPixels = unsafe extern "C" fn(c_int, c_int, c_int, c_int, c_uint, c_uint, *mut c_void);
    type GlGetError = unsafe extern "C" fn() -> c_uint;

    struct Gl {
        get_string: GetString,
        clear_color: ClearColor,
        clear: Clear,
        finish: Finish,
        read_pixels: ReadPixels,
        get_error: GlGetError,
    }

    impl Gl {
        fn load(lookup: impl Fn(&str) -> *mut c_void) -> Result<Self, String> {
            // SAFETY: each type matches the GLES2/GL 1.0 prototype of the named entry point.
            unsafe {
                Ok(Self {
                    get_string: cast(lookup("glGetString"), "glGetString")?,
                    clear_color: cast(lookup("glClearColor"), "glClearColor")?,
                    clear: cast(lookup("glClear"), "glClear")?,
                    finish: cast(lookup("glFinish"), "glFinish")?,
                    read_pixels: cast(lookup("glReadPixels"), "glReadPixels")?,
                    get_error: cast(lookup("glGetError"), "glGetError")?,
                })
            }
        }

        /// Renderer strings, then clear + finish + 1-pixel readback on the current context.
        /// Returns the report's `result`.
        fn draw_and_read(&self, out: &mut Fields) -> String {
            let string = |name: c_uint| {
                // SAFETY: a context is current; glGetString returns NULL or a static C string.
                let p = unsafe { (self.get_string)(name) };
                if p.is_null() {
                    String::new()
                } else {
                    // SAFETY: non-null glGetString result is NUL-terminated.
                    unsafe { CStr::from_ptr(p.cast()) }
                        .to_string_lossy()
                        .into_owned()
                }
            };
            let renderer = string(0x1F01);
            out.push(("vendor", string(0x1F00)));
            out.push(("renderer", renderer.clone()));
            out.push(("version", string(0x1F02)));
            let backend = classify_renderer(&renderer);
            out.push(("backend", backend.name().into()));
            if let GlBackend::Zink {
                device: Some(device),
            } = &backend
            {
                out.push(("vk_device", device.clone()));
            }
            let [r, g, b, a] = CLEAR_RGBA;
            let mut px = [0u8; 4];
            // SAFETY: current context; GL_COLOR_BUFFER_BIT clear, then a 1x1 GL_RGBA /
            // GL_UNSIGNED_BYTE read into a 4-byte buffer.
            let err = unsafe {
                (self.clear_color)(r, g, b, a);
                (self.clear)(0x4000);
                (self.finish)();
                (self.read_pixels)(0, 0, 1, 1, 0x1908, 0x1401, px.as_mut_ptr().cast());
                (self.get_error)()
            };
            let read_ok = err == 0 && readback_ok(px);
            out.push((
                "readback",
                format!("{},{},{},{}", px[0], px[1], px[2], px[3]),
            ));
            out.push(("gl_error", format!("{err:#x}")));
            out.push(("readback_ok", read_ok.to_string()));
            match (read_ok, backend.is_gpu()) {
                (false, _) => "fail".into(),
                (true, false) => "software".into(),
                (true, true) => "ok".into(),
            }
        }
    }

    fn finish(mut out: Fields, run: Result<String, String>) -> Fields {
        match run {
            Ok(result) => out.push(("result", result)),
            Err(error) => {
                out.push(("error", error));
                out.push(("result", "fail".into()));
            }
        }
        out
    }

    pub fn egl() -> Fields {
        let mut out: Fields = vec![
            ("api", "egl".into()),
            (
                "egl_platform",
                std::env::var("EGL_PLATFORM").unwrap_or_default(),
            ),
        ];
        let run = egl_context(&mut out);
        finish(out, run)
    }

    fn egl_context(out: &mut Fields) -> Result<String, String> {
        type GetDisplay = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
        type Initialize = unsafe extern "C" fn(*mut c_void, *mut c_int, *mut c_int) -> c_uint;
        type BindApi = unsafe extern "C" fn(c_uint) -> c_uint;
        type ChooseConfig = unsafe extern "C" fn(
            *mut c_void,
            *const c_int,
            *mut *mut c_void,
            c_int,
            *mut c_int,
        ) -> c_uint;
        type CreatePbuffer =
            unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_int) -> *mut c_void;
        type CreateContext = unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            *mut c_void,
            *const c_int,
        ) -> *mut c_void;
        type MakeCurrent =
            unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void) -> c_uint;
        type QueryString = unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char;
        type EglGetError = unsafe extern "C" fn() -> c_int;
        type GetProcAddress = unsafe extern "C" fn(*const c_char) -> *mut c_void;
        type Terminate = unsafe extern "C" fn(*mut c_void) -> c_uint;

        let lib = Lib::open("libEGL.so.1")?;
        // SAFETY: every symbol is cast to its EGL 1.4 prototype; all pointers passed below are
        // either EGL handles returned by this library or NONE-terminated attribute arrays.
        unsafe {
            let get_display: GetDisplay = lib.sym("eglGetDisplay")?;
            let initialize: Initialize = lib.sym("eglInitialize")?;
            let bind_api: BindApi = lib.sym("eglBindAPI")?;
            let choose: ChooseConfig = lib.sym("eglChooseConfig")?;
            let create_pbuffer: CreatePbuffer = lib.sym("eglCreatePbufferSurface")?;
            let create_context: CreateContext = lib.sym("eglCreateContext")?;
            let make_current: MakeCurrent = lib.sym("eglMakeCurrent")?;
            let query_string: QueryString = lib.sym("eglQueryString")?;
            let get_error: EglGetError = lib.sym("eglGetError")?;
            let get_proc: GetProcAddress = lib.sym("eglGetProcAddress")?;
            let terminate: Terminate = lib.sym("eglTerminate")?;

            let dpy = get_display(null_mut());
            if dpy.is_null() {
                return Err("eglGetDisplay: EGL_NO_DISPLAY".into());
            }
            let (mut major, mut minor) = (0, 0);
            if initialize(dpy, &mut major, &mut minor) == 0 {
                return Err(format!("eglInitialize: {:#x}", get_error()));
            }
            let query = |name: c_int| {
                let p = query_string(dpy, name);
                if p.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(p).to_string_lossy().into_owned()
                }
            };
            out.push(("egl_vendor", query(0x3053)));
            out.push(("egl_version", query(0x3054)));
            bind_api(0x30A0); // EGL_OPENGL_ES_API
            // SURFACE_TYPE=PBUFFER, RENDERABLE_TYPE=ES2, RGB8.
            let attrs = [
                0x3033, 0x1, 0x3040, 0x4, 0x3024, 8, 0x3023, 8, 0x3022, 8, 0x3038,
            ];
            let (mut config, mut count) = (null_mut(), 0);
            if choose(dpy, attrs.as_ptr(), &mut config, 1, &mut count) == 0 || count < 1 {
                return Err(format!(
                    "eglChooseConfig: no ES2 pbuffer config ({:#x})",
                    get_error()
                ));
            }
            let surface = create_pbuffer(dpy, config, [0x3057, 16, 0x3056, 16, 0x3038].as_ptr());
            if surface.is_null() {
                return Err(format!("eglCreatePbufferSurface: {:#x}", get_error()));
            }
            let context = create_context(dpy, config, null_mut(), [0x3098, 2, 0x3038].as_ptr());
            if context.is_null() {
                return Err(format!("eglCreateContext: {:#x}", get_error()));
            }
            if make_current(dpy, surface, surface, context) == 0 {
                return Err(format!("eglMakeCurrent: {:#x}", get_error()));
            }
            let gl = Gl::load(|name| match CString::new(name) {
                Ok(c) => get_proc(c.as_ptr()),
                Err(_) => null_mut(),
            })?;
            let result = gl.draw_and_read(out);
            make_current(dpy, null_mut(), null_mut(), null_mut());
            terminate(dpy);
            Ok(result)
        }
    }

    /// Last Xlib error code seen by [`on_x_error`] (0 = none).
    static X_ERROR: AtomicI32 = AtomicI32::new(0);

    /// Xlib's default handler exits the process; record the error so the report still prints.
    /// `XErrorEvent.error_code` is the byte after `type`, `display`, `resourceid` and `serial`
    /// (offset 32 on LP64).
    unsafe extern "C" fn on_x_error(_dpy: *mut c_void, event: *mut c_void) -> c_int {
        // SAFETY: Xlib passes a valid XErrorEvent; offset 32 is `error_code` on LP64.
        let code = unsafe { *event.cast::<u8>().add(32) };
        X_ERROR.store(i32::from(code), Ordering::Relaxed);
        0
    }

    pub fn glx() -> Fields {
        let mut out: Fields = vec![
            ("api", "glx".into()),
            ("display", std::env::var("DISPLAY").unwrap_or_default()),
        ];
        let run = glx_context(&mut out);
        let x_error = X_ERROR.load(Ordering::Relaxed);
        if x_error != 0 {
            out.push(("x_error", x_error.to_string()));
        }
        finish(out, run)
    }

    fn glx_context(out: &mut Fields) -> Result<String, String> {
        type OpenDisplay = unsafe extern "C" fn(*const c_char) -> *mut c_void;
        type DefaultScreen = unsafe extern "C" fn(*mut c_void) -> c_int;
        type SetErrorHandler = unsafe extern "C" fn(
            Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int>,
        ) -> *mut c_void;
        type Sync = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
        type CloseDisplay = unsafe extern "C" fn(*mut c_void) -> c_int;
        type XFree = unsafe extern "C" fn(*mut c_void) -> c_int;
        type ChooseFbConfig =
            unsafe extern "C" fn(*mut c_void, c_int, *const c_int, *mut c_int) -> *mut *mut c_void;
        type CreatePbuffer =
            unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_int) -> c_ulong;
        type CreateNewContext = unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            c_int,
            *mut c_void,
            c_int,
        ) -> *mut c_void;
        type MakeContextCurrent =
            unsafe extern "C" fn(*mut c_void, c_ulong, c_ulong, *mut c_void) -> c_int;
        type IsDirect = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;
        type ClientString = unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char;
        type DestroyContext = unsafe extern "C" fn(*mut c_void, *mut c_void);
        type DestroyPbuffer = unsafe extern "C" fn(*mut c_void, c_ulong);

        let x11 = Lib::open("libX11.so.6")?;
        let gl = Lib::open("libGL.so.1")?;
        // SAFETY: every symbol is cast to its Xlib / GLX 1.3 prototype; handles come from these
        // libraries and attribute lists are None-terminated.
        unsafe {
            let open_display: OpenDisplay = x11.sym("XOpenDisplay")?;
            let default_screen: DefaultScreen = x11.sym("XDefaultScreen")?;
            let set_error_handler: SetErrorHandler = x11.sym("XSetErrorHandler")?;
            let sync: Sync = x11.sym("XSync")?;
            let close_display: CloseDisplay = x11.sym("XCloseDisplay")?;
            let x_free: XFree = x11.sym("XFree")?;
            let choose: ChooseFbConfig = gl.sym("glXChooseFBConfig")?;
            let create_pbuffer: CreatePbuffer = gl.sym("glXCreatePbuffer")?;
            let create_context: CreateNewContext = gl.sym("glXCreateNewContext")?;
            let make_current: MakeContextCurrent = gl.sym("glXMakeContextCurrent")?;
            let is_direct: IsDirect = gl.sym("glXIsDirect")?;
            let client_string: ClientString = gl.sym("glXGetClientString")?;
            let destroy_context: DestroyContext = gl.sym("glXDestroyContext")?;
            let destroy_pbuffer: DestroyPbuffer = gl.sym("glXDestroyPbuffer")?;

            set_error_handler(Some(on_x_error));
            let dpy = open_display(null());
            if dpy.is_null() {
                return Err("XOpenDisplay failed".into());
            }
            let vendor = client_string(dpy, 1); // GLX_VENDOR
            if !vendor.is_null() {
                out.push((
                    "glx_client_vendor",
                    CStr::from_ptr(vendor).to_string_lossy().into_owned(),
                ));
            }
            // DRAWABLE_TYPE=PBUFFER, RENDER_TYPE=RGBA, RGB8.
            let attrs = [0x8010, 0x4, 0x8011, 0x1, 8, 8, 9, 8, 10, 8, 0];
            let mut count = 0;
            let configs = choose(dpy, default_screen(dpy), attrs.as_ptr(), &mut count);
            if configs.is_null() || count < 1 {
                close_display(dpy);
                return Err("glXChooseFBConfig: no RGBA8 pbuffer config".into());
            }
            let config = *configs;
            let pbuffer = create_pbuffer(dpy, config, [0x8041, 16, 0x8040, 16, 0].as_ptr());
            sync(dpy, 0);
            if pbuffer == 0 || X_ERROR.load(Ordering::Relaxed) != 0 {
                x_free(configs.cast());
                close_display(dpy);
                return Err("glXCreatePbuffer failed".into());
            }
            let context = create_context(dpy, config, 0x8014, null_mut(), 1); // GLX_RGBA_TYPE, direct
            if context.is_null() {
                destroy_pbuffer(dpy, pbuffer);
                x_free(configs.cast());
                close_display(dpy);
                return Err("glXCreateNewContext failed".into());
            }
            if make_current(dpy, pbuffer, pbuffer, context) == 0 {
                destroy_context(dpy, context);
                destroy_pbuffer(dpy, pbuffer);
                x_free(configs.cast());
                close_display(dpy);
                return Err("glXMakeContextCurrent failed".into());
            }
            out.push(("glx_direct", (is_direct(dpy, context) != 0).to_string()));
            let funcs = Gl::load(|name| gl.raw(name))?;
            let result = funcs.draw_and_read(out);
            make_current(dpy, 0, 0, null_mut());
            destroy_context(dpy, context);
            destroy_pbuffer(dpy, pbuffer);
            x_free(configs.cast());
            close_display(dpy);
            Ok(result)
        }
    }

    pub fn glx_bench(frames: u32, width: u32, height: u32, verify_present: bool) -> Fields {
        let mut out: Fields = vec![
            (
                "api",
                if verify_present {
                    "glxpresent"
                } else {
                    "glxbench"
                }
                .into(),
            ),
            ("display", std::env::var("DISPLAY").unwrap_or_default()),
            ("size", format!("{width}x{height}")),
        ];
        let run = glx_window_bench(
            &mut out,
            frames.max(1),
            width.max(1),
            height.max(1),
            verify_present,
        );
        let x_error = X_ERROR.load(Ordering::Relaxed);
        if x_error != 0 {
            out.push(("x_error", x_error.to_string()));
        }
        finish(out, run)
    }

    fn glx_window_bench(
        out: &mut Fields,
        frames: u32,
        width: u32,
        height: u32,
        verify_present: bool,
    ) -> Result<String, String> {
        type OpenDisplay = unsafe extern "C" fn(*const c_char) -> *mut c_void;
        type DefaultScreen = unsafe extern "C" fn(*mut c_void) -> c_int;
        type RootWindow = unsafe extern "C" fn(*mut c_void, c_int) -> c_ulong;
        type DefaultVisual = unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_void;
        type VisualId = unsafe extern "C" fn(*mut c_void) -> c_ulong;
        type SetErrorHandler = unsafe extern "C" fn(
            Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int>,
        ) -> *mut c_void;
        type CreateSimpleWindow = unsafe extern "C" fn(
            *mut c_void,
            c_ulong,
            c_int,
            c_int,
            c_uint,
            c_uint,
            c_uint,
            c_ulong,
            c_ulong,
        ) -> c_ulong;
        type MapWindow = unsafe extern "C" fn(*mut c_void, c_ulong) -> c_int;
        type StoreName = unsafe extern "C" fn(*mut c_void, c_ulong, *const c_char) -> c_int;
        type Sync = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
        type DestroyWindow = unsafe extern "C" fn(*mut c_void, c_ulong) -> c_int;
        type CloseDisplay = unsafe extern "C" fn(*mut c_void) -> c_int;
        type XFree = unsafe extern "C" fn(*mut c_void) -> c_int;
        type ChooseFbConfig =
            unsafe extern "C" fn(*mut c_void, c_int, *const c_int, *mut c_int) -> *mut *mut c_void;
        type FbConfigAttrib =
            unsafe extern "C" fn(*mut c_void, *mut c_void, c_int, *mut c_int) -> c_int;
        type CreateNewContext = unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            c_int,
            *mut c_void,
            c_int,
        ) -> *mut c_void;
        type MakeCurrent = unsafe extern "C" fn(*mut c_void, c_ulong, *mut c_void) -> c_int;
        type SwapBuffers = unsafe extern "C" fn(*mut c_void, c_ulong);
        type DestroyContext = unsafe extern "C" fn(*mut c_void, *mut c_void);
        type GetImage = unsafe extern "C" fn(
            *mut c_void,
            c_ulong,
            c_int,
            c_int,
            c_uint,
            c_uint,
            c_ulong,
            c_int,
        ) -> *mut c_void;

        let x11 = Lib::open("libX11.so.6")?;
        let gl = Lib::open("libGL.so.1")?;
        // SAFETY: as in `glx_context`: Xlib / GLX 1.3 prototypes, handles from these libraries,
        // None-terminated attribute lists.
        unsafe {
            let open_display: OpenDisplay = x11.sym("XOpenDisplay")?;
            let default_screen: DefaultScreen = x11.sym("XDefaultScreen")?;
            let root_window: RootWindow = x11.sym("XRootWindow")?;
            let default_visual: DefaultVisual = x11.sym("XDefaultVisual")?;
            let visual_id: VisualId = x11.sym("XVisualIDFromVisual")?;
            let set_error_handler: SetErrorHandler = x11.sym("XSetErrorHandler")?;
            let create_window: CreateSimpleWindow = x11.sym("XCreateSimpleWindow")?;
            let map_window: MapWindow = x11.sym("XMapWindow")?;
            let store_name: StoreName = x11.sym("XStoreName")?;
            let sync: Sync = x11.sym("XSync")?;
            let destroy_window: DestroyWindow = x11.sym("XDestroyWindow")?;
            let close_display: CloseDisplay = x11.sym("XCloseDisplay")?;
            let x_free: XFree = x11.sym("XFree")?;
            let get_image: GetImage = x11.sym("XGetImage")?;
            let choose: ChooseFbConfig = gl.sym("glXChooseFBConfig")?;
            let config_attrib: FbConfigAttrib = gl.sym("glXGetFBConfigAttrib")?;
            let create_context: CreateNewContext = gl.sym("glXCreateNewContext")?;
            let make_current: MakeCurrent = gl.sym("glXMakeCurrent")?;
            let swap: SwapBuffers = gl.sym("glXSwapBuffers")?;
            let destroy_context: DestroyContext = gl.sym("glXDestroyContext")?;

            set_error_handler(Some(on_x_error));
            let dpy = open_display(null());
            if dpy.is_null() {
                return Err("XOpenDisplay failed".into());
            }
            let screen = default_screen(dpy);
            // A config whose visual is the root's default, so XCreateSimpleWindow's window
            // (default visual) is a valid GLX drawable for it.
            let want = visual_id(default_visual(dpy, screen));
            // DRAWABLE_TYPE=WINDOW, RENDER_TYPE=RGBA, DOUBLEBUFFER, RGB8.
            let attrs = [0x8010, 0x1, 0x8011, 0x1, 5, 1, 8, 8, 9, 8, 10, 8, 0];
            let mut count = 0;
            let configs = choose(dpy, screen, attrs.as_ptr(), &mut count);
            if configs.is_null() || count < 1 {
                close_display(dpy);
                return Err("glXChooseFBConfig: no double-buffered RGBA8 window config".into());
            }
            let list = std::slice::from_raw_parts(configs, count as usize);
            let config = list.iter().copied().find(|&c| {
                let mut id = 0;
                config_attrib(dpy, c, 0x800B, &mut id) == 0 && id as c_ulong == want // GLX_VISUAL_ID
            });
            let Some(config) = config else {
                x_free(configs.cast());
                close_display(dpy);
                return Err(format!(
                    "no GLX window config on the default visual {want:#x}"
                ));
            };
            let window = create_window(dpy, root_window(dpy, screen), 0, 0, width, height, 0, 0, 0);
            if let Ok(title) = CString::new("lunet-gpu-probe") {
                store_name(dpy, window, title.as_ptr());
            }
            map_window(dpy, window);
            sync(dpy, 0);
            let context = create_context(dpy, config, 0x8014, null_mut(), 1);
            if context.is_null() || make_current(dpy, window, context) == 0 {
                destroy_window(dpy, window);
                x_free(configs.cast());
                close_display(dpy);
                return Err("glXCreateNewContext/glXMakeCurrent on a window failed".into());
            }
            let funcs = Gl::load(|name| gl.raw(name))?;
            let result = funcs.draw_and_read(out);
            let start = std::time::Instant::now();
            for i in 0..frames {
                let t = (i % 120) as f32 / 120.0;
                (funcs.clear_color)(t, 0.5, 1.0 - t, 1.0);
                (funcs.clear)(0x4000);
                swap(dpy, window);
            }
            (funcs.finish)();
            let seconds = start.elapsed().as_secs_f64();
            out.push(("frames", frames.to_string()));
            out.push(("seconds", format!("{seconds:.3}")));
            out.push((
                "fps",
                format!("{:.2}", f64::from(frames) / seconds.max(1e-9)),
            ));
            let result = if verify_present {
                let [r, g, b, a] = CLEAR_RGBA;
                for _ in 0..2 {
                    (funcs.clear_color)(r, g, b, a);
                    (funcs.clear)(0x4000);
                    swap(dpy, window);
                }
                (funcs.finish)();
                let (x, y) = ((width / 2) as c_int, (height / 2) as c_int);
                // Software presents may land a little after the swap returns; poll briefly.
                let mut seen = None;
                for _ in 0..20 {
                    sync(dpy, 0);
                    seen = server_pixel(get_image(dpy, window, x, y, 1, 1, !0, 2), x_free); // ZPixmap
                    if seen.is_some_and(present_ok) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                let ok = seen.is_some_and(present_ok);
                out.push((
                    "present",
                    seen.map_or_else(|| "none".into(), |[r, g, b]| format!("{r},{g},{b}")),
                ));
                out.push(("present_ok", ok.to_string()));
                if ok { result } else { "fail".into() }
            } else {
                result
            };
            make_current(dpy, 0, null_mut());
            destroy_context(dpy, context);
            destroy_window(dpy, window);
            x_free(configs.cast());
            close_display(dpy);
            Ok(result)
        }
    }

    /// RGB of the 1x1 `XImage` `image` (NULL when XGetImage failed); frees the image.
    ///
    /// # Safety
    /// `image` is NULL or an `XImage*` from XGetImage, laid out as Xlib's LP64 `struct _XImage`:
    /// `data` at 16, `byte_order` at 24, `bits_per_pixel` at 48, channel masks at 56/64/72.
    unsafe fn server_pixel(
        image: *mut c_void,
        x_free: unsafe extern "C" fn(*mut c_void) -> c_int,
    ) -> Option<[u8; 3]> {
        if image.is_null() {
            return None;
        }
        // SAFETY: field offsets of the LP64 XImage, read from a live image.
        unsafe {
            let base = image.cast::<u8>();
            let data = *base.add(16).cast::<*mut u8>();
            let msb_first = *base.add(24).cast::<c_int>() == 1;
            let bpp = *base.add(48).cast::<c_int>();
            let masks = [56usize, 64, 72].map(|o| *base.add(o).cast::<c_ulong>() as u64);
            let rgb = if data.is_null() || !matches!(bpp, 16 | 24 | 32) {
                None
            } else {
                let bytes = std::slice::from_raw_parts(data, (bpp / 8) as usize);
                decode_true_color(read_pixel(bytes, msb_first), masks)
            };
            // XDestroyImage is a macro; the 1x1 image's data and struct are plain Xlib allocations.
            if !data.is_null() {
                x_free(data.cast());
            }
            x_free(image);
            rgb
        }
    }

    // ------------------------------------------------------------------------------------------
    // Live guest Vulkan ICD capability + submit/readback collector (`lunet-gpu-probe vkcollect`)
    // ------------------------------------------------------------------------------------------
    // Clean-room, zero-dependency Vulkan C ABI matching Khronos Vulkan 1.4 LP64 headers.

    const VK_SUCCESS: i32 = 0;
    const VK_STRUCTURE_TYPE_APPLICATION_INFO: u32 = 0;
    const VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO: u32 = 1;
    const VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO: u32 = 2;
    const VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO: u32 = 3;
    const VK_STRUCTURE_TYPE_SUBMIT_INFO: u32 = 4;
    const VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO: u32 = 5;
    const VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO: u32 = 12;
    const VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO: u32 = 39;
    const VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO: u32 = 40;
    const VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO: u32 = 42;
    const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_1_FEATURES: u32 = 49;
    const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES: u32 = 51;
    const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES: u32 = 53;
    const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2: u32 = 1_000_059_000;
    const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_TRANSFORM_FEEDBACK_FEATURES_EXT: u32 = 1_000_028_000;
    const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DEPTH_CLIP_ENABLE_FEATURES_EXT: u32 = 1_000_102_000;
    const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ROBUSTNESS_2_FEATURES_EXT: u32 = 1_000_286_000;
    const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MAINTENANCE_5_FEATURES_KHR: u32 = 1_000_470_000;
    const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MAINTENANCE_6_FEATURES_KHR: u32 = 1_000_545_000;

    const VK_QUEUE_GRAPHICS_BIT: u32 = 0x1;
    const VK_QUEUE_TRANSFER_BIT: u32 = 0x4;
    const VK_BUFFER_USAGE_TRANSFER_DST_BIT: u32 = 0x2;
    const VK_SHARING_MODE_EXCLUSIVE: u32 = 0;
    const VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT: u32 = 0x2;
    const VK_MEMORY_PROPERTY_HOST_COHERENT_BIT: u32 = 0x4;
    const VK_COMMAND_POOL_CREATE_TRANSIENT_BIT: u32 = 0x1;
    const VK_COMMAND_BUFFER_LEVEL_PRIMARY: u32 = 0;
    const VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT: u32 = 0x1;

    const VK_FILL_PATTERN: u32 = 0xA5A5_A5A5;
    const VK_FILL_BYTES: u64 = 256;

    const fn vk_make_api_version(variant: u32, major: u32, minor: u32, patch: u32) -> u32 {
        (variant << 29) | (major << 22) | (minor << 12) | patch
    }

    #[repr(C)]
    struct VkApplicationInfo {
        s_type: u32,
        p_next: *const c_void,
        p_application_name: *const c_char,
        application_version: u32,
        p_engine_name: *const c_char,
        engine_version: u32,
        api_version: u32,
    }

    #[repr(C)]
    struct VkInstanceCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        p_application_info: *const VkApplicationInfo,
        enabled_layer_count: u32,
        pp_enabled_layer_names: *const *const c_char,
        enabled_extension_count: u32,
        pp_enabled_extension_names: *const *const c_char,
    }

    #[repr(C)]
    struct VkDeviceQueueCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        queue_family_index: u32,
        queue_count: u32,
        p_queue_priorities: *const f32,
    }

    #[repr(C)]
    struct VkDeviceCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        queue_create_info_count: u32,
        p_queue_create_infos: *const VkDeviceQueueCreateInfo,
        enabled_layer_count: u32,
        pp_enabled_layer_names: *const *const c_char,
        enabled_extension_count: u32,
        pp_enabled_extension_names: *const *const c_char,
        p_enabled_features: *const c_void,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct VkExtensionProperties {
        extension_name: [c_char; 256],
        spec_version: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct VkExtent3D {
        width: u32,
        height: u32,
        depth: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct VkQueueFamilyProperties {
        queue_flags: u32,
        queue_count: u32,
        timestamp_valid_bits: u32,
        min_image_transfer_granularity: VkExtent3D,
    }

    #[repr(C)]
    struct VkPhysicalDeviceLimitsPrefix {
        max_image_dimension_1d: u32,
        max_image_dimension_2d: u32,
        max_image_dimension_3d: u32,
        max_image_dimension_cube: u32,
        max_image_array_layers: u32,
        max_texel_buffer_elements: u32,
        max_uniform_buffer_range: u32,
        max_storage_buffer_range: u32,
        max_push_constants_size: u32,
        max_memory_allocation_count: u32,
        max_sampler_allocation_count: u32,
        buffer_image_granularity: u64,
        _rest: [u8; 640],
    }

    #[repr(C)]
    struct VkPhysicalDevicePropertiesBuf {
        api_version: u32,
        driver_version: u32,
        vendor_id: u32,
        device_id: u32,
        device_type: u32,
        device_name: [c_char; 256],
        pipeline_cache_uuid: [u8; 16],
        limits: VkPhysicalDeviceLimitsPrefix,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct VkMemoryType {
        property_flags: u32,
        heap_index: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct VkMemoryHeap {
        size: u64,
        flags: u32,
    }

    #[repr(C)]
    struct VkPhysicalDeviceMemoryProperties {
        memory_type_count: u32,
        memory_types: [VkMemoryType; 32],
        memory_heap_count: u32,
        memory_heaps: [VkMemoryHeap; 16],
    }

    #[repr(C)]
    struct VkBufferCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        size: u64,
        usage: u32,
        sharing_mode: u32,
        queue_family_index_count: u32,
        p_queue_family_indices: *const u32,
    }

    #[repr(C)]
    struct VkMemoryRequirements {
        size: u64,
        alignment: u64,
        memory_type_bits: u32,
    }

    #[repr(C)]
    struct VkMemoryAllocateInfo {
        s_type: u32,
        p_next: *const c_void,
        allocation_size: u64,
        memory_type_index: u32,
    }

    #[repr(C)]
    struct VkCommandPoolCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        queue_family_index: u32,
    }

    #[repr(C)]
    struct VkCommandBufferAllocateInfo {
        s_type: u32,
        p_next: *const c_void,
        command_pool: u64,
        level: u32,
        command_buffer_count: u32,
    }

    #[repr(C)]
    struct VkCommandBufferBeginInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        p_inheritance_info: *const c_void,
    }

    #[repr(C)]
    struct VkSubmitInfo {
        s_type: u32,
        p_next: *const c_void,
        wait_semaphore_count: u32,
        p_wait_semaphores: *const u64,
        p_wait_dst_stage_mask: *const u32,
        command_buffer_count: u32,
        p_command_buffers: *const *mut c_void,
        signal_semaphore_count: u32,
        p_signal_semaphores: *const u64,
    }

    #[repr(C)]
    struct VkPhysicalDeviceFeatures {
        robust_buffer_access: u32,
        full_draw_index_uint32: u32,
        image_cube_array: u32,
        independent_blend: u32,
        geometry_shader: u32,
        tessellation_shader: u32,
        sample_rate_shading: u32,
        dual_src_blend: u32,
        logic_op: u32,
        multi_draw_indirect: u32,
        draw_indirect_first_instance: u32,
        depth_clamp: u32,
        depth_bias_clamp: u32,
        fill_mode_non_solid: u32,
        depth_bounds: u32,
        wide_lines: u32,
        large_points: u32,
        alpha_to_one: u32,
        multi_viewport: u32,
        sampler_anisotropy: u32,
        texture_compression_etc2: u32,
        texture_compression_astc_ldr: u32,
        texture_compression_bc: u32,
        occlusion_query_precise: u32,
        pipeline_statistics_query: u32,
        vertex_pipeline_stores_and_atomics: u32,
        fragment_stores_and_atomics: u32,
        shader_tessellation_and_geometry_point_size: u32,
        shader_image_gather_extended: u32,
        shader_storage_image_extended_formats: u32,
        shader_storage_image_multisample: u32,
        shader_storage_image_read_without_format: u32,
        shader_storage_image_write_without_format: u32,
        shader_uniform_buffer_array_dynamic_indexing: u32,
        shader_sampled_image_array_dynamic_indexing: u32,
        shader_storage_buffer_array_dynamic_indexing: u32,
        shader_storage_image_array_dynamic_indexing: u32,
        shader_clip_distance: u32,
        shader_cull_distance: u32,
        shader_float64: u32,
        shader_int64: u32,
        shader_int16: u32,
        shader_resource_residency: u32,
        shader_resource_min_lod: u32,
        sparse_binding: u32,
        sparse_residency_buffer: u32,
        sparse_residency_image_2d: u32,
        sparse_residency_image_3d: u32,
        sparse_residency_2_samples: u32,
        sparse_residency_4_samples: u32,
        sparse_residency_8_samples: u32,
        sparse_residency_16_samples: u32,
        sparse_residency_aliased: u32,
        variable_multisample_rate: u32,
        inherited_queries: u32,
    }

    #[repr(C)]
    struct VkPhysicalDeviceFeatures2 {
        s_type: u32,
        p_next: *mut c_void,
        features: VkPhysicalDeviceFeatures,
    }

    #[repr(C)]
    struct VkPhysicalDeviceVulkan11Features {
        s_type: u32,
        p_next: *mut c_void,
        storage_buffer_16bit_access: u32,
        uniform_and_storage_buffer_16bit_access: u32,
        storage_push_constant_16: u32,
        storage_input_output_16: u32,
        multiview: u32,
        multiview_geometry_shader: u32,
        multiview_tessellation_shader: u32,
        variable_pointers_storage_buffer: u32,
        variable_pointers: u32,
        protected_memory: u32,
        sampler_ycbcr_conversion: u32,
        shader_draw_parameters: u32,
    }

    #[repr(C)]
    struct VkPhysicalDeviceVulkan12Features {
        s_type: u32,
        p_next: *mut c_void,
        sampler_mirror_clamp_to_edge: u32,
        draw_indirect_count: u32,
        storage_buffer_8bit_access: u32,
        uniform_and_storage_buffer_8bit_access: u32,
        storage_push_constant_8: u32,
        shader_buffer_int64_atomics: u32,
        shader_shared_int64_atomics: u32,
        shader_float16: u32,
        shader_int8: u32,
        descriptor_indexing: u32,
        shader_input_attachment_array_dynamic_indexing: u32,
        shader_uniform_texel_buffer_array_dynamic_indexing: u32,
        shader_storage_texel_buffer_array_dynamic_indexing: u32,
        shader_uniform_buffer_array_non_uniform_indexing: u32,
        shader_sampled_image_array_non_uniform_indexing: u32,
        shader_storage_buffer_array_non_uniform_indexing: u32,
        shader_storage_image_array_non_uniform_indexing: u32,
        shader_input_attachment_array_non_uniform_indexing: u32,
        shader_uniform_texel_buffer_array_non_uniform_indexing: u32,
        shader_storage_texel_buffer_array_non_uniform_indexing: u32,
        descriptor_binding_uniform_buffer_update_after_bind: u32,
        descriptor_binding_sampled_image_update_after_bind: u32,
        descriptor_binding_storage_image_update_after_bind: u32,
        descriptor_binding_storage_buffer_update_after_bind: u32,
        descriptor_binding_uniform_texel_buffer_update_after_bind: u32,
        descriptor_binding_storage_texel_buffer_update_after_bind: u32,
        descriptor_binding_update_unused_while_pending: u32,
        descriptor_binding_partially_bound: u32,
        descriptor_binding_variable_descriptor_count: u32,
        runtime_descriptor_array: u32,
        sampler_filter_minmax: u32,
        scalar_block_layout: u32,
        imageless_framebuffer: u32,
        uniform_buffer_standard_layout: u32,
        shader_subgroup_extended_types: u32,
        separate_depth_stencil_layouts: u32,
        host_query_reset: u32,
        timeline_semaphore: u32,
        buffer_device_address: u32,
        buffer_device_address_capture_replay: u32,
        buffer_device_address_multi_device: u32,
        vulkan_memory_model: u32,
        vulkan_memory_model_device_scope: u32,
        vulkan_memory_model_availability_visibility_chains: u32,
        shader_output_viewport_index: u32,
        shader_output_layer: u32,
        subgroup_broadcast_dynamic_id: u32,
    }

    #[repr(C)]
    struct VkPhysicalDeviceVulkan13Features {
        s_type: u32,
        p_next: *mut c_void,
        robust_image_access: u32,
        inline_uniform_block: u32,
        descriptor_binding_inline_uniform_block_update_after_bind: u32,
        pipeline_creation_cache_control: u32,
        private_data: u32,
        shader_demote_to_helper_invocation: u32,
        shader_terminate_invocation: u32,
        subgroup_size_control: u32,
        compute_full_subgroups: u32,
        synchronization2: u32,
        texture_compression_astc_hdr: u32,
        shader_zero_initialize_workgroup_memory: u32,
        dynamic_rendering: u32,
        shader_integer_dot_product: u32,
        maintenance4: u32,
    }

    #[repr(C)]
    struct VkPhysicalDeviceDepthClipEnableFeaturesEXT {
        s_type: u32,
        p_next: *mut c_void,
        depth_clip_enable: u32,
    }

    #[repr(C)]
    struct VkPhysicalDeviceRobustness2FeaturesEXT {
        s_type: u32,
        p_next: *mut c_void,
        robust_buffer_access2: u32,
        robust_image_access2: u32,
        null_descriptor: u32,
    }

    #[repr(C)]
    struct VkPhysicalDeviceTransformFeedbackFeaturesEXT {
        s_type: u32,
        p_next: *mut c_void,
        transform_feedback: u32,
        geometry_streams: u32,
    }

    #[repr(C)]
    struct VkPhysicalDeviceMaintenance5FeaturesKHR {
        s_type: u32,
        p_next: *mut c_void,
        maintenance5: u32,
    }

    #[repr(C)]
    struct VkPhysicalDeviceMaintenance6FeaturesKHR {
        s_type: u32,
        p_next: *mut c_void,
        maintenance6: u32,
    }

    type PfnGetInstanceProcAddr =
        unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;
    type PfnGetDeviceProcAddr =
        unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;

    unsafe fn vk_iproc<T: Copy>(
        gipa: PfnGetInstanceProcAddr,
        inst: *mut c_void,
        name: &str,
    ) -> Result<T, String> {
        let c = CString::new(name).map_err(|e| e.to_string())?;
        // SAFETY: valid Vulkan instance (or NULL for global commands) and NUL-terminated name.
        let p = unsafe { gipa(inst, c.as_ptr()) };
        unsafe { cast(p, name) }
    }

    unsafe fn vk_dproc<T: Copy>(
        gdpa: Option<PfnGetDeviceProcAddr>,
        gipa: PfnGetInstanceProcAddr,
        inst: *mut c_void,
        dev: *mut c_void,
        name: &str,
    ) -> Result<T, String> {
        let c = CString::new(name).map_err(|e| e.to_string())?;
        let mut p = if let Some(f) = gdpa {
            // SAFETY: valid Vulkan device and NUL-terminated name.
            unsafe { f(dev, c.as_ptr()) }
        } else {
            null_mut()
        };
        if p.is_null() {
            // SAFETY: fallback to instance lookup for ICDs exposing device symbols there.
            p = unsafe { gipa(inst, c.as_ptr()) };
        }
        unsafe { cast(p, name) }
    }

    pub fn vk_collect(icd_arg: Option<&str>, out_arg: Option<&str>) -> Fields {
        let mut out = vec![("api", "vkcollect".into())];
        match vk_collect_inner(icd_arg, out_arg, &mut out) {
            Ok(true) => out.push(("result", "ok".into())),
            Ok(false) => out.push(("result", "fail".into())),
            Err(e) => {
                out.push(("error", e));
                out.push(("result", "fail".into()));
            }
        }
        out
    }

    fn vk_collect_inner(
        icd_arg: Option<&str>,
        out_arg: Option<&str>,
        out: &mut Fields,
    ) -> Result<bool, String> {
        use lunet_gpu_probe::vk_collect::{
            GuestVulkanCaps, format_live_guest_report, resolve_icd_so_path, sha256_file_hex,
        };
        let env_icd = std::env::var("VK_ICD_FILENAMES")
            .ok()
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var("VK_DRIVER_FILES").ok().filter(|v| !v.is_empty()));
        let raw_spec = icd_arg
            .map(str::to_owned)
            .or(env_icd)
            .ok_or_else(|| "no ICD path (pass arg or set VK_ICD_FILENAMES)".to_owned())?;
        let first_path = raw_spec.split(':').next().unwrap_or(&raw_spec);
        let icd_so = resolve_icd_so_path(std::path::Path::new(first_path))?;
        let icd_sha256 = sha256_file_hex(&icd_so)?;
        out.push(("icd_so", icd_so.to_string_lossy().into_owned()));
        out.push(("icd_sha256", icd_sha256.clone()));

        let lib = Lib::open_lazy(&icd_so.to_string_lossy())?;
        // SAFETY: Khronos Vulkan ICD entry points.
        let gipa: PfnGetInstanceProcAddr = unsafe {
            lib.sym("vk_icdGetInstanceProcAddr")
                .or_else(|_| lib.sym("vkGetInstanceProcAddr"))?
        };

        type EnumInstVer = unsafe extern "C" fn(*mut u32) -> i32;
        type CreateInst =
            unsafe extern "C" fn(*const VkInstanceCreateInfo, *const c_void, *mut *mut c_void) -> i32;
        type DestroyInst = unsafe extern "C" fn(*mut c_void, *const c_void);
        type EnumPdevs = unsafe extern "C" fn(*mut c_void, *mut u32, *mut *mut c_void) -> i32;
        type GetProps = unsafe extern "C" fn(*mut c_void, *mut VkPhysicalDevicePropertiesBuf);
        type EnumDevExts = unsafe extern "C" fn(
            *mut c_void,
            *const c_char,
            *mut u32,
            *mut VkExtensionProperties,
        ) -> i32;
        type GetFeats = unsafe extern "C" fn(*mut c_void, *mut VkPhysicalDeviceFeatures);
        type GetFeats2 = unsafe extern "C" fn(*mut c_void, *mut VkPhysicalDeviceFeatures2);
        type GetQueueFams =
            unsafe extern "C" fn(*mut c_void, *mut u32, *mut VkQueueFamilyProperties);
        type GetMemProps =
            unsafe extern "C" fn(*mut c_void, *mut VkPhysicalDeviceMemoryProperties);
        type CreateDev = unsafe extern "C" fn(
            *mut c_void,
            *const VkDeviceCreateInfo,
            *const c_void,
            *mut *mut c_void,
        ) -> i32;

        // SAFETY: Vulkan C calls with valid descriptors and non-aliasing buffers.
        let (caps, smoke_passed) = unsafe {
            let mut inst_ver = vk_make_api_version(0, 1, 1, 0);
            if let Ok(enum_ver) = vk_iproc::<EnumInstVer>(gipa, null_mut(), "vkEnumerateInstanceVersion") {
                let mut v = 0u32;
                if enum_ver(&mut v) == VK_SUCCESS && v > inst_ver {
                    inst_ver = v;
                }
            }
            let req_api = if inst_ver >= vk_make_api_version(0, 1, 4, 0) {
                vk_make_api_version(0, 1, 4, 0)
            } else if inst_ver >= vk_make_api_version(0, 1, 3, 0) {
                vk_make_api_version(0, 1, 3, 0)
            } else {
                vk_make_api_version(0, 1, 1, 0)
            };
            let create_inst: CreateInst = vk_iproc(gipa, null_mut(), "vkCreateInstance")?;
            let app = VkApplicationInfo {
                s_type: VK_STRUCTURE_TYPE_APPLICATION_INFO,
                p_next: null(),
                p_application_name: null(),
                application_version: 0,
                p_engine_name: null(),
                engine_version: 0,
                api_version: req_api,
            };
            let ici = VkInstanceCreateInfo {
                s_type: VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
                p_next: null(),
                flags: 0,
                p_application_info: &app,
                enabled_layer_count: 0,
                pp_enabled_layer_names: null(),
                enabled_extension_count: 0,
                pp_enabled_extension_names: null(),
            };
            let mut inst: *mut c_void = null_mut();
            let rc = create_inst(&ici, null(), &mut inst);
            if rc != VK_SUCCESS || inst.is_null() {
                return Err(format!("vkCreateInstance failed rc={rc}"));
            }
            let destroy_inst: DestroyInst = vk_iproc(gipa, inst, "vkDestroyInstance")?;
            let enum_pdevs: EnumPdevs = vk_iproc(gipa, inst, "vkEnumeratePhysicalDevices")?;
            let mut pdev_count = 0u32;
            if enum_pdevs(inst, &mut pdev_count, null_mut()) != VK_SUCCESS || pdev_count == 0 {
                destroy_inst(inst, null());
                return Err("vkEnumeratePhysicalDevices found 0 devices".into());
            }
            let mut pdevs = vec![null_mut(); pdev_count as usize];
            if enum_pdevs(inst, &mut pdev_count, pdevs.as_mut_ptr()) != VK_SUCCESS {
                destroy_inst(inst, null());
                return Err("vkEnumeratePhysicalDevices failed".into());
            }
            let pdev = pdevs[0];

            let get_props: GetProps = vk_iproc(gipa, inst, "vkGetPhysicalDeviceProperties")?;
            let mut props: VkPhysicalDevicePropertiesBuf = std::mem::zeroed();
            get_props(pdev, &mut props);
            let api_major = (props.api_version >> 22) & 0x7F;
            let api_minor = (props.api_version >> 12) & 0x3FF;
            let device_name = CStr::from_ptr(props.device_name.as_ptr())
                .to_string_lossy()
                .into_owned();
            let max_push = props.limits.max_push_constants_size;

            let enum_exts: EnumDevExts =
                vk_iproc(gipa, inst, "vkEnumerateDeviceExtensionProperties")?;
            let mut ext_count = 0u32;
            let _ = enum_exts(pdev, null(), &mut ext_count, null_mut());
            let mut ext_buf = vec![std::mem::zeroed::<VkExtensionProperties>(); ext_count as usize];
            if ext_count > 0 {
                let _ = enum_exts(pdev, null(), &mut ext_count, ext_buf.as_mut_ptr());
            }
            let mut extensions: Vec<String> = ext_buf
                .iter()
                .filter_map(|e| {
                    CStr::from_ptr(e.extension_name.as_ptr())
                        .to_str()
                        .ok()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                })
                .collect();
            extensions.sort();
            extensions.dedup();
            let has_ext = |name: &str| extensions.iter().any(|e| e == name);

            let has_vk12 = (api_major, api_minor) >= (1, 2);
            let has_vk13 = (api_major, api_minor) >= (1, 3);
            let has_dc = has_ext("VK_EXT_depth_clip_enable");
            let has_rb2 = has_ext("VK_EXT_robustness2") || has_ext("VK_KHR_robustness2");
            let has_xfb = has_ext("VK_EXT_transform_feedback");
            let has_m5 = has_ext("VK_KHR_maintenance5");
            let has_m6 = has_ext("VK_KHR_maintenance6");

            let mut f11: VkPhysicalDeviceVulkan11Features = std::mem::zeroed();
            f11.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_1_FEATURES;
            let mut f12: VkPhysicalDeviceVulkan12Features = std::mem::zeroed();
            f12.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES;
            let mut f13: VkPhysicalDeviceVulkan13Features = std::mem::zeroed();
            f13.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES;
            let mut f_dc: VkPhysicalDeviceDepthClipEnableFeaturesEXT = std::mem::zeroed();
            f_dc.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DEPTH_CLIP_ENABLE_FEATURES_EXT;
            let mut f_rb2: VkPhysicalDeviceRobustness2FeaturesEXT = std::mem::zeroed();
            f_rb2.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ROBUSTNESS_2_FEATURES_EXT;
            let mut f_xfb: VkPhysicalDeviceTransformFeedbackFeaturesEXT = std::mem::zeroed();
            f_xfb.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_TRANSFORM_FEEDBACK_FEATURES_EXT;
            let mut f_m5: VkPhysicalDeviceMaintenance5FeaturesKHR = std::mem::zeroed();
            f_m5.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MAINTENANCE_5_FEATURES_KHR;
            let mut f_m6: VkPhysicalDeviceMaintenance6FeaturesKHR = std::mem::zeroed();
            f_m6.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MAINTENANCE_6_FEATURES_KHR;

            let mut f2: VkPhysicalDeviceFeatures2 = std::mem::zeroed();
            f2.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2;
            let mut head: *mut c_void = null_mut();
            if has_m6 {
                f_m6.p_next = head;
                head = (&mut f_m6 as *mut VkPhysicalDeviceMaintenance6FeaturesKHR).cast();
            }
            if has_m5 {
                f_m5.p_next = head;
                head = (&mut f_m5 as *mut VkPhysicalDeviceMaintenance5FeaturesKHR).cast();
            }
            if has_xfb {
                f_xfb.p_next = head;
                head = (&mut f_xfb as *mut VkPhysicalDeviceTransformFeedbackFeaturesEXT).cast();
            }
            if has_rb2 {
                f_rb2.p_next = head;
                head = (&mut f_rb2 as *mut VkPhysicalDeviceRobustness2FeaturesEXT).cast();
            }
            if has_dc {
                f_dc.p_next = head;
                head = (&mut f_dc as *mut VkPhysicalDeviceDepthClipEnableFeaturesEXT).cast();
            }
            if has_vk13 {
                f13.p_next = head;
                head = (&mut f13 as *mut VkPhysicalDeviceVulkan13Features).cast();
            }
            if has_vk12 {
                f12.p_next = head;
                head = (&mut f12 as *mut VkPhysicalDeviceVulkan12Features).cast();
                f11.p_next = head;
                head = (&mut f11 as *mut VkPhysicalDeviceVulkan11Features).cast();
            }
            f2.p_next = head;

            let core = if (api_major, api_minor) >= (1, 1) {
                if let Ok(get_f2) = vk_iproc::<GetFeats2>(gipa, inst, "vkGetPhysicalDeviceFeatures2")
                    .or_else(|_| vk_iproc::<GetFeats2>(gipa, inst, "vkGetPhysicalDeviceFeatures2KHR"))
                {
                    get_f2(pdev, &mut f2);
                    f2.features
                } else {
                    let get_f: GetFeats = vk_iproc(gipa, inst, "vkGetPhysicalDeviceFeatures")?;
                    let mut c: VkPhysicalDeviceFeatures = std::mem::zeroed();
                    get_f(pdev, &mut c);
                    c
                }
            } else {
                let get_f: GetFeats = vk_iproc(gipa, inst, "vkGetPhysicalDeviceFeatures")?;
                let mut c: VkPhysicalDeviceFeatures = std::mem::zeroed();
                get_f(pdev, &mut c);
                c
            };

            let b = |v: u32| v != 0;
            let entries: &[(&str, bool)] = &[
                ("core.depthBiasClamp", b(core.depth_bias_clamp)),
                ("core.depthBounds", b(core.depth_bounds)),
                ("core.depthClamp", b(core.depth_clamp)),
                ("core.dualSrcBlend", b(core.dual_src_blend)),
                ("core.fillModeNonSolid", b(core.fill_mode_non_solid)),
                ("core.fragmentStoresAndAtomics", b(core.fragment_stores_and_atomics)),
                ("core.fullDrawIndexUint32", b(core.full_draw_index_uint32)),
                ("core.geometryShader", b(core.geometry_shader)),
                ("core.imageCubeArray", b(core.image_cube_array)),
                ("core.independentBlend", b(core.independent_blend)),
                ("core.logicOp", b(core.logic_op)),
                ("core.multiDrawIndirect", b(core.multi_draw_indirect)),
                ("core.multiViewport", b(core.multi_viewport)),
                ("core.occlusionQueryPrecise", b(core.occlusion_query_precise)),
                ("core.pipelineStatisticsQuery", b(core.pipeline_statistics_query)),
                ("core.robustBufferAccess", b(core.robust_buffer_access)),
                ("core.sampleRateShading", b(core.sample_rate_shading)),
                ("core.samplerAnisotropy", b(core.sampler_anisotropy)),
                ("core.shaderClipDistance", b(core.shader_clip_distance)),
                ("core.shaderCullDistance", b(core.shader_cull_distance)),
                ("core.shaderImageGatherExtended", b(core.shader_image_gather_extended)),
                ("core.shaderInt16", b(core.shader_int16)),
                ("core.shaderInt64", b(core.shader_int64)),
                (
                    "core.shaderSampledImageArrayDynamicIndexing",
                    b(core.shader_sampled_image_array_dynamic_indexing),
                ),
                ("core.sparseBinding", b(core.sparse_binding)),
                ("core.sparseResidencyBuffer", b(core.sparse_residency_buffer)),
                ("core.sparseResidencyImage2D", b(core.sparse_residency_image_2d)),
                ("core.tessellationShader", b(core.tessellation_shader)),
                ("core.textureCompressionBC", b(core.texture_compression_bc)),
                ("core.wideLines", b(core.wide_lines)),
                ("vk11.shaderDrawParameters", has_vk12 && b(f11.shader_draw_parameters)),
                ("vk11.storageBuffer16BitAccess", has_vk12 && b(f11.storage_buffer_16bit_access)),
                ("vk12.bufferDeviceAddress", has_vk12 && b(f12.buffer_device_address)),
                ("vk12.descriptorIndexing", has_vk12 && b(f12.descriptor_indexing)),
                ("vk12.storageBuffer8BitAccess", has_vk12 && b(f12.storage_buffer_8bit_access)),
                (
                    "vk12.descriptorBindingSampledImageUpdateAfterBind",
                    has_vk12 && b(f12.descriptor_binding_sampled_image_update_after_bind),
                ),
                (
                    "vk12.descriptorBindingUpdateUnusedWhilePending",
                    has_vk12 && b(f12.descriptor_binding_update_unused_while_pending),
                ),
                (
                    "vk12.descriptorBindingPartiallyBound",
                    has_vk12 && b(f12.descriptor_binding_partially_bound),
                ),
                ("vk12.drawIndirectCount", has_vk12 && b(f12.draw_indirect_count)),
                ("vk12.hostQueryReset", has_vk12 && b(f12.host_query_reset)),
                ("vk12.runtimeDescriptorArray", has_vk12 && b(f12.runtime_descriptor_array)),
                ("vk12.samplerMirrorClampToEdge", has_vk12 && b(f12.sampler_mirror_clamp_to_edge)),
                ("vk12.scalarBlockLayout", has_vk12 && b(f12.scalar_block_layout)),
                ("vk12.shaderFloat16", has_vk12 && b(f12.shader_float16)),
                ("vk12.shaderInt8", has_vk12 && b(f12.shader_int8)),
                ("vk12.timelineSemaphore", has_vk12 && b(f12.timeline_semaphore)),
                (
                    "vk12.uniformBufferStandardLayout",
                    has_vk12 && b(f12.uniform_buffer_standard_layout),
                ),
                ("vk12.vulkanMemoryModel", has_vk12 && b(f12.vulkan_memory_model)),
                ("vk13.inlineUniformBlock", has_vk13 && b(f13.inline_uniform_block)),
                ("vk13.computeFullSubgroups", has_vk13 && b(f13.compute_full_subgroups)),
                ("vk13.dynamicRendering", has_vk13 && b(f13.dynamic_rendering)),
                ("vk13.maintenance4", has_vk13 && b(f13.maintenance4)),
                (
                    "vk13.shaderDemoteToHelperInvocation",
                    has_vk13 && b(f13.shader_demote_to_helper_invocation),
                ),
                (
                    "vk13.shaderZeroInitializeWorkgroupMemory",
                    has_vk13 && b(f13.shader_zero_initialize_workgroup_memory),
                ),
                ("vk13.subgroupSizeControl", has_vk13 && b(f13.subgroup_size_control)),
                ("vk13.synchronization2", has_vk13 && b(f13.synchronization2)),
                ("extDepthClipEnable.depthClipEnable", has_dc && b(f_dc.depth_clip_enable)),
                ("extRobustness2.robustBufferAccess2", has_rb2 && b(f_rb2.robust_buffer_access2)),
                ("extRobustness2.robustImageAccess2", has_rb2 && b(f_rb2.robust_image_access2)),
                ("extRobustness2.nullDescriptor", has_rb2 && b(f_rb2.null_descriptor)),
                ("extTransformFeedback.transformFeedback", has_xfb && b(f_xfb.transform_feedback)),
                ("extTransformFeedback.geometryStreams", has_xfb && b(f_xfb.geometry_streams)),
                ("khrMaintenance5.maintenance5", has_m5 && b(f_m5.maintenance5)),
                ("khrMaintenance6.maintenance6", has_m6 && b(f_m6.maintenance6)),
            ];
            let supported_features: Vec<String> = entries
                .iter()
                .filter_map(|&(name, ok)| ok.then(|| name.to_owned()))
                .collect();

            // Submit-and-readback GPU smoke: vkCmdFillBuffer(0xA5A5A5A5) + verify all 64 u32 words.
            let get_qf: GetQueueFams =
                vk_iproc(gipa, inst, "vkGetPhysicalDeviceQueueFamilyProperties")?;
            let mut qf_count = 0u32;
            get_qf(pdev, &mut qf_count, null_mut());
            let mut qfs = vec![std::mem::zeroed::<VkQueueFamilyProperties>(); qf_count as usize];
            if qf_count > 0 {
                get_qf(pdev, &mut qf_count, qfs.as_mut_ptr());
            }
            let queue_family = qfs
                .iter()
                .enumerate()
                .find(|(_, f)| {
                    (f.queue_flags & (VK_QUEUE_TRANSFER_BIT | VK_QUEUE_GRAPHICS_BIT)) != 0
                })
                .map(|(i, _)| i as u32);
            let get_mem: GetMemProps =
                vk_iproc(gipa, inst, "vkGetPhysicalDeviceMemoryProperties")?;
            let create_dev: CreateDev = vk_iproc(gipa, inst, "vkCreateDevice")?;

            let smoke = if let Some(qf) = queue_family {
                let prio = 1.0f32;
                let qci = VkDeviceQueueCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
                    p_next: null(),
                    flags: 0,
                    queue_family_index: qf,
                    queue_count: 1,
                    p_queue_priorities: &prio,
                };
                let dci = VkDeviceCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
                    p_next: null(),
                    flags: 0,
                    queue_create_info_count: 1,
                    p_queue_create_infos: &qci,
                    enabled_layer_count: 0,
                    pp_enabled_layer_names: null(),
                    enabled_extension_count: 0,
                    pp_enabled_extension_names: null(),
                    p_enabled_features: null(),
                };
                let mut dev: *mut c_void = null_mut();
                if create_dev(pdev, &dci, null(), &mut dev) == VK_SUCCESS && !dev.is_null() {
                    let gdpa = vk_iproc::<PfnGetDeviceProcAddr>(gipa, inst, "vkGetDeviceProcAddr").ok();
                    let passed = vk_run_fill_smoke(gipa, gdpa, inst, dev, pdev, qf, get_mem);
                    if let Ok(destroy_dev) =
                        vk_dproc::<unsafe extern "C" fn(*mut c_void, *const c_void)>(
                            gdpa,
                            gipa,
                            inst,
                            dev,
                            "vkDestroyDevice",
                        )
                    {
                        destroy_dev(dev, null());
                    }
                    passed
                } else {
                    false
                }
            } else {
                false
            };

            destroy_inst(inst, null());
            (
                GuestVulkanCaps {
                    api_major,
                    api_minor,
                    max_push_constants_size: max_push,
                    device_name,
                    extensions,
                    supported_features,
                },
                smoke,
            )
        };

        out.push(("device", caps.device_name.clone()));
        out.push(("vk_api", format!("{}.{}", caps.api_major, caps.api_minor)));
        out.push(("push", caps.max_push_constants_size.to_string()));
        out.push(("exts", caps.extensions.len().to_string()));
        out.push(("features", caps.supported_features.len().to_string()));
        out.push(("smoke", if smoke_passed { "passed" } else { "failed" }.into()));

        let report_text = format_live_guest_report(&icd_sha256, smoke_passed, &caps);
        if let Some(dest) = out_arg.filter(|p| !p.is_empty()) {
            let dest_path = std::path::Path::new(dest);
            if let Some(parent) = dest_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let tmp = format!("{dest}.tmp");
            std::fs::write(&tmp, report_text.as_bytes())
                .map_err(|e| format!("write {tmp}: {e}"))?;
            std::fs::rename(&tmp, dest_path)
                .map_err(|e| format!("rename {tmp} -> {dest}: {e}"))?;
            out.push(("out", dest.to_owned()));
        }
        Ok(smoke_passed)
    }

    unsafe fn vk_run_fill_smoke(
        gipa: PfnGetInstanceProcAddr,
        gdpa: Option<PfnGetDeviceProcAddr>,
        inst: *mut c_void,
        dev: *mut c_void,
        pdev: *mut c_void,
        qf: u32,
        get_mem: unsafe extern "C" fn(*mut c_void, *mut VkPhysicalDeviceMemoryProperties),
    ) -> bool {
        type GetQueue = unsafe extern "C" fn(*mut c_void, u32, u32, *mut *mut c_void);
        type CreateBuf =
            unsafe extern "C" fn(*mut c_void, *const VkBufferCreateInfo, *const c_void, *mut u64) -> i32;
        type DestroyBuf = unsafe extern "C" fn(*mut c_void, u64, *const c_void);
        type GetBufMemReq = unsafe extern "C" fn(*mut c_void, u64, *mut VkMemoryRequirements);
        type AllocMem =
            unsafe extern "C" fn(*mut c_void, *const VkMemoryAllocateInfo, *const c_void, *mut u64) -> i32;
        type FreeMem = unsafe extern "C" fn(*mut c_void, u64, *const c_void);
        type BindBufMem = unsafe extern "C" fn(*mut c_void, u64, u64, u64) -> i32;
        type CreatePool = unsafe extern "C" fn(
            *mut c_void,
            *const VkCommandPoolCreateInfo,
            *const c_void,
            *mut u64,
        ) -> i32;
        type DestroyPool = unsafe extern "C" fn(*mut c_void, u64, *const c_void);
        type AllocCmds =
            unsafe extern "C" fn(*mut c_void, *const VkCommandBufferAllocateInfo, *mut *mut c_void) -> i32;
        type FreeCmds = unsafe extern "C" fn(*mut c_void, u64, u32, *const *mut c_void);
        type BeginCmd = unsafe extern "C" fn(*mut c_void, *const VkCommandBufferBeginInfo) -> i32;
        type FillBuf = unsafe extern "C" fn(*mut c_void, u64, u64, u64, u32);
        type EndCmd = unsafe extern "C" fn(*mut c_void) -> i32;
        type QueueSubmit = unsafe extern "C" fn(*mut c_void, u32, *const VkSubmitInfo, u64) -> i32;
        type QueueWaitIdle = unsafe extern "C" fn(*mut c_void) -> i32;
        type MapMem = unsafe extern "C" fn(*mut c_void, u64, u64, u64, u32, *mut *mut c_void) -> i32;
        type UnmapMem = unsafe extern "C" fn(*mut c_void, u64);

        unsafe {
            let Ok(get_queue): Result<GetQueue, _> = vk_dproc(gdpa, gipa, inst, dev, "vkGetDeviceQueue") else { return false };
            let Ok(create_buf): Result<CreateBuf, _> = vk_dproc(gdpa, gipa, inst, dev, "vkCreateBuffer") else { return false };
            let Ok(destroy_buf): Result<DestroyBuf, _> = vk_dproc(gdpa, gipa, inst, dev, "vkDestroyBuffer") else { return false };
            let Ok(get_req): Result<GetBufMemReq, _> = vk_dproc(gdpa, gipa, inst, dev, "vkGetBufferMemoryRequirements") else { return false };
            let Ok(alloc_mem): Result<AllocMem, _> = vk_dproc(gdpa, gipa, inst, dev, "vkAllocateMemory") else { return false };
            let Ok(free_mem): Result<FreeMem, _> = vk_dproc(gdpa, gipa, inst, dev, "vkFreeMemory") else { return false };
            let Ok(bind_mem): Result<BindBufMem, _> = vk_dproc(gdpa, gipa, inst, dev, "vkBindBufferMemory") else { return false };
            let Ok(create_pool): Result<CreatePool, _> = vk_dproc(gdpa, gipa, inst, dev, "vkCreateCommandPool") else { return false };
            let Ok(destroy_pool): Result<DestroyPool, _> = vk_dproc(gdpa, gipa, inst, dev, "vkDestroyCommandPool") else { return false };
            let Ok(alloc_cmds): Result<AllocCmds, _> = vk_dproc(gdpa, gipa, inst, dev, "vkAllocateCommandBuffers") else { return false };
            let Ok(free_cmds): Result<FreeCmds, _> = vk_dproc(gdpa, gipa, inst, dev, "vkFreeCommandBuffers") else { return false };
            let Ok(begin_cmd): Result<BeginCmd, _> = vk_dproc(gdpa, gipa, inst, dev, "vkBeginCommandBuffer") else { return false };
            let Ok(fill_buf): Result<FillBuf, _> = vk_dproc(gdpa, gipa, inst, dev, "vkCmdFillBuffer") else { return false };
            let Ok(end_cmd): Result<EndCmd, _> = vk_dproc(gdpa, gipa, inst, dev, "vkEndCommandBuffer") else { return false };
            let Ok(submit): Result<QueueSubmit, _> = vk_dproc(gdpa, gipa, inst, dev, "vkQueueSubmit") else { return false };
            let Ok(wait_idle): Result<QueueWaitIdle, _> = vk_dproc(gdpa, gipa, inst, dev, "vkQueueWaitIdle") else { return false };
            let Ok(map_mem): Result<MapMem, _> = vk_dproc(gdpa, gipa, inst, dev, "vkMapMemory") else { return false };
            let Ok(unmap_mem): Result<UnmapMem, _> = vk_dproc(gdpa, gipa, inst, dev, "vkUnmapMemory") else { return false };

            let mut queue: *mut c_void = null_mut();
            get_queue(dev, qf, 0, &mut queue);
            if queue.is_null() {
                return false;
            }
            let bci = VkBufferCreateInfo {
                s_type: VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
                p_next: null(),
                flags: 0,
                size: VK_FILL_BYTES,
                usage: VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                sharing_mode: VK_SHARING_MODE_EXCLUSIVE,
                queue_family_index_count: 0,
                p_queue_family_indices: null(),
            };
            let mut buf = 0u64;
            if create_buf(dev, &bci, null(), &mut buf) != VK_SUCCESS {
                return false;
            }
            let mut req: VkMemoryRequirements = std::mem::zeroed();
            get_req(dev, buf, &mut req);
            let mut mem_props: VkPhysicalDeviceMemoryProperties = std::mem::zeroed();
            get_mem(pdev, &mut mem_props);
            let host_flags = VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
            let mut mem_type = None;
            for i in 0..mem_props.memory_type_count.min(32) {
                let ty = mem_props.memory_types[i as usize];
                if (req.memory_type_bits & (1u32 << i)) != 0 && (ty.property_flags & host_flags) == host_flags {
                    mem_type = Some(i);
                    break;
                }
            }
            let Some(mem_type) = mem_type else {
                destroy_buf(dev, buf, null());
                return false;
            };
            let mai = VkMemoryAllocateInfo {
                s_type: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                p_next: null(),
                allocation_size: req.size,
                memory_type_index: mem_type,
            };
            let mut mem = 0u64;
            if alloc_mem(dev, &mai, null(), &mut mem) != VK_SUCCESS {
                destroy_buf(dev, buf, null());
                return false;
            }
            if bind_mem(dev, buf, mem, 0) != VK_SUCCESS {
                free_mem(dev, mem, null());
                destroy_buf(dev, buf, null());
                return false;
            }
            let cpci = VkCommandPoolCreateInfo {
                s_type: VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
                p_next: null(),
                flags: VK_COMMAND_POOL_CREATE_TRANSIENT_BIT,
                queue_family_index: qf,
            };
            let mut pool = 0u64;
            if create_pool(dev, &cpci, null(), &mut pool) != VK_SUCCESS {
                free_mem(dev, mem, null());
                destroy_buf(dev, buf, null());
                return false;
            }
            let cbai = VkCommandBufferAllocateInfo {
                s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
                p_next: null(),
                command_pool: pool,
                level: VK_COMMAND_BUFFER_LEVEL_PRIMARY,
                command_buffer_count: 1,
            };
            let mut cmd: *mut c_void = null_mut();
            let mut passed = false;
            if alloc_cmds(dev, &cbai, &mut cmd) == VK_SUCCESS && !cmd.is_null() {
                let bi = VkCommandBufferBeginInfo {
                    s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
                    p_next: null(),
                    flags: VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
                    p_inheritance_info: null(),
                };
                if begin_cmd(cmd, &bi) == VK_SUCCESS {
                    fill_buf(cmd, buf, 0, VK_FILL_BYTES, VK_FILL_PATTERN);
                    if end_cmd(cmd) == VK_SUCCESS {
                        let si = VkSubmitInfo {
                            s_type: VK_STRUCTURE_TYPE_SUBMIT_INFO,
                            p_next: null(),
                            wait_semaphore_count: 0,
                            p_wait_semaphores: null(),
                            p_wait_dst_stage_mask: null(),
                            command_buffer_count: 1,
                            p_command_buffers: &cmd,
                            signal_semaphore_count: 0,
                            p_signal_semaphores: null(),
                        };
                        if submit(queue, 1, &si, 0) == VK_SUCCESS && wait_idle(queue) == VK_SUCCESS {
                            let mut ptr: *mut c_void = null_mut();
                            if map_mem(dev, mem, 0, VK_FILL_BYTES, 0, &mut ptr) == VK_SUCCESS && !ptr.is_null() {
                                let words = std::slice::from_raw_parts(
                                    ptr.cast::<u32>(),
                                    (VK_FILL_BYTES / 4) as usize,
                                );
                                passed = words.iter().all(|&w| w == VK_FILL_PATTERN);
                                unmap_mem(dev, mem);
                            }
                        }
                    }
                }
                free_cmds(dev, pool, 1, &cmd);
            }
            destroy_pool(dev, pool, null());
            free_mem(dev, mem, null());
            destroy_buf(dev, buf, null());
            passed
        }
    }
}
