//! Windows UTF-16 clipboard access (opt-in only). Uses RAII guard so `CloseClipboard` always runs.

use std::ptr;

use windows::Win32::{
    Foundation::{HANDLE, HGLOBAL, HWND},
    System::{
        DataExchange::{
            CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
            OpenClipboard, SetClipboardData,
        },
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
    },
};

const CF_UNICODETEXT_FORMAT: u32 = 13;

struct ClipboardGuard;

impl ClipboardGuard {
    fn open() -> Result<Self, String> {
        for attempt in 0..5 {
            if unsafe { OpenClipboard(Some(HWND::default())) }.is_ok() {
                return Ok(Self);
            }
            if attempt < 4 {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        Err("clipboard is locked by another application".to_owned())
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

/// Reads plain UTF-8 text from the Windows clipboard, bounded by `max_bytes`.
pub fn read_text(max_bytes: usize) -> Result<String, String> {
    let _guard = ClipboardGuard::open()?;
    if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT_FORMAT) }.is_err() {
        return Ok(String::new());
    }
    let handle = unsafe { GetClipboardData(CF_UNICODETEXT_FORMAT) }
        .map_err(|error| format!("GetClipboardData: {error}"))?;
    let hglobal = HGLOBAL(handle.0);
    let locked = unsafe { GlobalLock(hglobal) };
    if locked.is_null() {
        return Err("GlobalLock returned null".to_owned());
    }
    let ptr_u16 = locked as *const u16;
    let max_units = max_bytes.saturating_add(1);
    let mut len = 0usize;
    while len < max_units {
        let ch = unsafe { *ptr_u16.add(len) };
        if ch == 0 {
            break;
        }
        len += 1;
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr_u16, len) };
    let text = String::from_utf16_lossy(slice);
    let _ = unsafe { GlobalUnlock(hglobal) };
    if text.len() > max_bytes {
        return Err(format!(
            "clipboard text exceeds {} byte limit",
            max_bytes
        ));
    }
    Ok(text)
}

/// Writes plain UTF-8 text to the Windows clipboard, bounded by `max_bytes`.
pub fn write_text(text: &str, max_bytes: usize) -> Result<(), String> {
    if text.len() > max_bytes {
        return Err(format!("clipboard text exceeds {} byte limit", max_bytes));
    }
    if text.as_bytes().contains(&0) {
        return Err("clipboard text contains NUL byte".to_owned());
    }
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    let _guard = ClipboardGuard::open()?;
    unsafe { EmptyClipboard() }.map_err(|error| format!("EmptyClipboard: {error}"))?;

    let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, byte_len) }
        .map_err(|error| format!("GlobalAlloc: {error}"))?;
    let locked = unsafe { GlobalLock(hmem) };
    if locked.is_null() {
        return Err("GlobalLock returned null".to_owned());
    }
    unsafe {
        ptr::copy_nonoverlapping(wide.as_ptr(), locked as *mut u16, wide.len());
        let _ = GlobalUnlock(hmem);
        SetClipboardData(CF_UNICODETEXT_FORMAT, Some(HANDLE(hmem.0)))
    }
    .map_err(|error| format!("SetClipboardData: {error}"))?;
    Ok(())
}
