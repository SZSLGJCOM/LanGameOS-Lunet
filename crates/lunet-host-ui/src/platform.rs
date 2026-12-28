//! Native window integration, single-instance activation and console-free child processes.

use std::{
    ffi::OsStr,
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
};

type Handle = *mut core::ffi::c_void;

const ERROR_ALREADY_EXISTS: u32 = 183;
/// `CREATE_NO_WINDOW`: console programs (lunet-host.exe) start without flashing a console.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(attributes: *const core::ffi::c_void, initial_owner: i32, name: *const u16) -> Handle;
    fn GetLastError() -> u32;
    fn CloseHandle(handle: Handle) -> i32;
}

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(Some(0)).collect()
}

/// Held for the life of the window process; one window per state directory.
pub struct SingleInstance(Handle);

impl SingleInstance {
    /// `None` when another window for the same key already runs.
    pub fn acquire(key: &str) -> Result<Option<Self>, String> {
        let name = wide(format!(r"Local\LunetHostUi-{key}"));
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        let error = unsafe { GetLastError() };
        if handle.is_null() {
            return Err(format!("CreateMutexW 失败（{error}）"));
        }
        if error == ERROR_ALREADY_EXISTS {
            unsafe { CloseHandle(handle) };
            return Ok(None);
        }
        Ok(Some(Self(handle)))
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

// The handle is only closed on drop; the mutex itself is process-wide.
unsafe impl Send for SingleInstance {}
unsafe impl Sync for SingleInstance {}

/// `%LOCALAPPDATA%\Lunet\HostUI`: the WebView2 profile and activation files. Deliberately not the
/// host's state directory, whose ACL protects the identity and trust files.
pub fn data_directory() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Lunet")
        .join("HostUI")
}

/// A sibling console program without a console window.
pub fn hidden(program: &Path) -> Command {
    let mut command = Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW);
    // A host launched by the trial UI must not pass trial flags back to later tray windows.
    command.env_remove("LUNET_UPDATE_TRIAL").env_remove("LUNET_UPDATE_NOTICE");
    command
}

pub fn open_folder(target: &std::path::Path) -> Result<(), String> {
    let windows = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    Command::new(windows.join("explorer.exe"))
        .arg(target)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("无法打开 {}：{error}", target.display()))
}

const CF_UNICODETEXT: u32 = 13;
const GMEM_MOVEABLE: u32 = 0x0002;

#[link(name = "user32")]
unsafe extern "system" {
    fn OpenClipboard(owner: Handle) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(format: u32, memory: Handle) -> Handle;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalAlloc(flags: u32, bytes: usize) -> Handle;
    fn GlobalLock(memory: Handle) -> *mut core::ffi::c_void;
    fn GlobalUnlock(memory: Handle) -> i32;
    fn GlobalFree(memory: Handle) -> Handle;
}

/// Puts Unicode text on the clipboard (the WebView is not given a clipboard capability).
pub fn copy_text(text: &str) -> Result<(), String> {
    let units = wide(text);
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return Err(format!("无法打开剪贴板（{}）", GetLastError()));
        }
        let result = (|| {
            if EmptyClipboard() == 0 {
                return Err(format!("无法清空剪贴板（{}）", GetLastError()));
            }
            let memory = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2);
            if memory.is_null() {
                return Err("GlobalAlloc 失败".to_owned());
            }
            let target = GlobalLock(memory).cast::<u16>();
            if target.is_null() {
                GlobalFree(memory);
                return Err("GlobalLock 失败".to_owned());
            }
            std::ptr::copy_nonoverlapping(units.as_ptr(), target, units.len());
            GlobalUnlock(memory);
            if SetClipboardData(CF_UNICODETEXT, memory).is_null() {
                GlobalFree(memory);
                return Err(format!("无法写入剪贴板（{}）", GetLastError()));
            }
            Ok(())
        })();
        CloseClipboard();
        result
    }
}
