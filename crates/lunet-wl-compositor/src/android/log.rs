//! Android logcat bridge for present-path diagnostics (`tag=lunet-present`).

use std::ffi::CString;
use std::os::raw::{c_char, c_int};

const ANDROID_LOG_INFO: c_int = 4;
const ANDROID_LOG_WARN: c_int = 5;
const ANDROID_LOG_ERROR: c_int = 6;

unsafe extern "C" {
    fn __android_log_print(prio: c_int, tag: *const c_char, fmt: *const c_char, ...) -> c_int;
}

fn present(prio: c_int, msg: &str) {
    let tag = CString::new("lunet-present").unwrap_or_default();
    let clean: String = msg.chars().map(|c| if c == '\0' { ' ' } else { c }).collect();
    let body = CString::new(clean).unwrap_or_else(|_| CString::new("log encode failed").unwrap());
    // SAFETY: NUL-terminated tag/body; format is a literal "%s".
    unsafe {
        __android_log_print(prio, tag.as_ptr(), c"%s".as_ptr(), body.as_ptr());
    }
}

pub fn info(msg: &str) {
    present(ANDROID_LOG_INFO, msg);
}

pub fn warn(msg: &str) {
    present(ANDROID_LOG_WARN, msg);
}

pub fn error(msg: &str) {
    present(ANDROID_LOG_ERROR, msg);
}
