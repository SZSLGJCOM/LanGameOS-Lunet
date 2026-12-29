//! Android SurfaceControl entry points shared by guest scanout and host diagnostics.

use std::ffi::{CString, c_char, c_int, c_void};
use std::sync::OnceLock;

#[repr(C)]
pub(super) struct ARect {
    pub(super) left: i32,
    pub(super) top: i32,
    pub(super) right: i32,
    pub(super) bottom: i32,
}

type CreateFromWindowFn = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;
type ReleaseScFn = unsafe extern "C" fn(*mut c_void);
type TxCreateFn = unsafe extern "C" fn() -> *mut c_void;
type TxVoidFn = unsafe extern "C" fn(*mut c_void);
type ReparentFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void);
type SetBufferFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, c_int);
type SetZFn = unsafe extern "C" fn(*mut c_void, *mut c_void, i32);
type SetVisFn = unsafe extern "C" fn(*mut c_void, *mut c_void, i8);
type SetBufferTransparencyFn = unsafe extern "C" fn(*mut c_void, *mut c_void, i8);
type SetFrameRateStrategyFn = unsafe extern "C" fn(*mut c_void, *mut c_void, f32, i8, i8);
type SetFrameRateFn = unsafe extern "C" fn(*mut c_void, *mut c_void, f32, i8);
type SetGeoFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *const ARect, *const ARect, i32);
type SetOnCompleteFn = unsafe extern "C" fn(*mut c_void, *mut c_void, OnCompleteFn);
type FenceFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;
type LatchTimeFn = unsafe extern "C" fn(*mut c_void) -> i64;
type PresentFenceFn = unsafe extern "C" fn(*mut c_void) -> c_int;
type OnCompleteFn = unsafe extern "C" fn(*mut c_void, *mut c_void);
type WinDimFn = unsafe extern "C" fn(*mut c_void) -> i32;

pub(super) struct SurfaceControl {
    pub(super) create_from_window: CreateFromWindowFn,
    pub(super) release_sc: ReleaseScFn,
    pub(super) tx_create: TxCreateFn,
    pub(super) tx_delete: TxVoidFn,
    pub(super) tx_apply: TxVoidFn,
    pub(super) set_buffer: SetBufferFn,
    pub(super) reparent: ReparentFn,
    pub(super) set_z: SetZFn,
    pub(super) set_vis: SetVisFn,
    pub(super) set_buffer_transparency: Option<SetBufferTransparencyFn>,
    pub(super) set_frame_rate_strategy: Option<SetFrameRateStrategyFn>,
    pub(super) set_frame_rate: Option<SetFrameRateFn>,
    pub(super) set_geo: SetGeoFn,
    pub(super) set_on_complete: SetOnCompleteFn,
    pub(super) prev_release: FenceFn,
    pub(super) latch_time: Option<LatchTimeFn>,
    pub(super) present_fence: Option<PresentFenceFn>,
    pub(super) win_width: Option<WinDimFn>,
    pub(super) win_height: Option<WinDimFn>,
}

pub(super) unsafe fn load_sym<T>(lib: *mut c_void, name: &str) -> Option<T> {
    let c = CString::new(name).ok()?;
    let p = unsafe { libc::dlsym(lib, c.as_ptr()) };
    if p.is_null() {
        None
    } else {
        Some(unsafe { std::mem::transmute_copy(&p) })
    }
}

pub(super) fn load() -> Result<&'static SurfaceControl, String> {
    static API: OnceLock<Result<SurfaceControl, String>> = OnceLock::new();
    API.get_or_init(load_symbols).as_ref().map_err(Clone::clone)
}

fn load_symbols() -> Result<SurfaceControl, String> {
    unsafe {
        let c = c"libandroid.so";
        let mut andr = libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_NOLOAD);
        if andr.is_null() {
            andr = libc::dlopen(c.as_ptr(), libc::RTLD_NOW);
        }
        if andr.is_null() {
            return Err("dlopen(libandroid.so) failed".into());
        }
        let miss = |n: &str| format!("symbol {n} missing");
        Ok(SurfaceControl {
            create_from_window: load_sym(andr, "ASurfaceControl_createFromWindow")
                .ok_or_else(|| miss("ASurfaceControl_createFromWindow"))?,
            release_sc: load_sym(andr, "ASurfaceControl_release")
                .ok_or_else(|| miss("ASurfaceControl_release"))?,
            tx_create: load_sym(andr, "ASurfaceTransaction_create")
                .ok_or_else(|| miss("ASurfaceTransaction_create"))?,
            tx_delete: load_sym(andr, "ASurfaceTransaction_delete")
                .ok_or_else(|| miss("ASurfaceTransaction_delete"))?,
            tx_apply: load_sym(andr, "ASurfaceTransaction_apply")
                .ok_or_else(|| miss("ASurfaceTransaction_apply"))?,
            set_buffer: load_sym(andr, "ASurfaceTransaction_setBuffer")
                .ok_or_else(|| miss("ASurfaceTransaction_setBuffer"))?,
            reparent: load_sym(andr, "ASurfaceTransaction_reparent")
                .ok_or_else(|| miss("ASurfaceTransaction_reparent"))?,
            set_z: load_sym(andr, "ASurfaceTransaction_setZOrder")
                .ok_or_else(|| miss("ASurfaceTransaction_setZOrder"))?,
            set_vis: load_sym(andr, "ASurfaceTransaction_setVisibility")
                .ok_or_else(|| miss("ASurfaceTransaction_setVisibility"))?,
            set_buffer_transparency: load_sym(andr, "ASurfaceTransaction_setBufferTransparency"),
            set_frame_rate_strategy: load_sym(
                andr,
                "ASurfaceTransaction_setFrameRateWithChangeStrategy",
            ),
            set_frame_rate: load_sym(andr, "ASurfaceTransaction_setFrameRate"),
            set_geo: load_sym(andr, "ASurfaceTransaction_setGeometry")
                .ok_or_else(|| miss("ASurfaceTransaction_setGeometry"))?,
            set_on_complete: load_sym(andr, "ASurfaceTransaction_setOnComplete")
                .ok_or_else(|| miss("ASurfaceTransaction_setOnComplete"))?,
            prev_release: load_sym(andr, "ASurfaceTransactionStats_getPreviousReleaseFenceFd")
                .ok_or_else(|| miss("ASurfaceTransactionStats_getPreviousReleaseFenceFd"))?,
            latch_time: load_sym(andr, "ASurfaceTransactionStats_getLatchTime"),
            present_fence: load_sym(andr, "ASurfaceTransactionStats_getPresentFenceFd"),
            win_width: load_sym(andr, "ANativeWindow_getWidth"),
            win_height: load_sym(andr, "ANativeWindow_getHeight"),
        })
    }
}
