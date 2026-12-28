//! Dual-sink diagnostic lines: Android logcat (`lunet-present`) and desktop stderr.
//!
//! Callers keep the existing sample/stop cadence; this is not a per-frame hot-path log.

pub fn info(msg: &str) {
    #[cfg(target_os = "android")]
    crate::android::log::info(msg);
    #[cfg(not(target_os = "android"))]
    eprintln!("{msg}");
}
