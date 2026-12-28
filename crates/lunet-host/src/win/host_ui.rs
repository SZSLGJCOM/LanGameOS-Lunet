//! Starts the host window process (`lunet-host-ui.exe`) from the tray. The window is a
//! sibling executable; this module never links Tauri. Without WebView2, the tray keeps using
//! the existing MessageBox, settings window and pairing QR window.

use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

use windows::{
    Win32::{
        Foundation::ERROR_SUCCESS,
        System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW},
    },
    core::PCWSTR,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const WEBVIEW2_CLIENT: &str =
    r"Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";

fn registry_string(
    root: windows::Win32::System::Registry::HKEY,
    key: &str,
    value: &str,
) -> Option<String> {
    let key_wide: Vec<u16> = key.encode_utf16().chain(Some(0)).collect();
    let value_wide: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    let mut buffer = vec![0u16; 128];
    let mut size = (buffer.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            root,
            PCWSTR(key_wide.as_ptr()),
            PCWSTR(value_wide.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let length = (size as usize / 2).saturating_sub(1).min(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..length]))
}

fn usable_version(version: &str) -> bool {
    let version = version.trim();
    !version.is_empty()
        && version != "0.0.0.0"
        && version.split('.').count() == 4
        && version.split('.').all(|part| part.parse::<u32>().is_ok())
}

/// Whether a WebView2 Evergreen runtime is installed (same client key Microsoft documents).
pub fn webview2_available() -> bool {
    let keys = [
        (
            HKEY_LOCAL_MACHINE,
            format!(r"SOFTWARE\WOW6432Node\{WEBVIEW2_CLIENT}"),
        ),
        (HKEY_LOCAL_MACHINE, format!(r"SOFTWARE\{WEBVIEW2_CLIENT}")),
        (HKEY_CURRENT_USER, format!(r"Software\{WEBVIEW2_CLIENT}")),
    ];
    keys.into_iter()
        .filter_map(|(root, key)| registry_string(root, &key, "pv"))
        .any(|version| usable_version(&version))
}

pub fn executable() -> Option<PathBuf> {
    let directory = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let path = directory.join("lunet-host-ui.exe");
    path.is_file().then_some(path)
}

/// `true` when the window process can be started (the executable is present and WebView2 is).
pub fn available() -> bool {
    executable().is_some() && webview2_available()
}

/// Starts or activates the window for `state_dir`. `page` is overview/devices/settings/diagnostics.
pub fn launch(state_dir: &Path, page: Option<&str>, approve: Option<&str>) -> Result<(), String> {
    let program =
        executable().ok_or("找不到 lunet-host-ui.exe（请把它和 lunet-host.exe 放在同一目录）")?;
    if !webview2_available() {
        return Err(
            "请安装 WebView2 后再打开主机窗口。\nhttps://go.microsoft.com/fwlink/p/?LinkId=2124703"
                .into(),
        );
    }
    let mut command = Command::new(&program);
    command.creation_flags(CREATE_NO_WINDOW);
    if state_dir != crate::state_store::default_directory() {
        command.args(["--state-dir", &state_dir.to_string_lossy()]);
    }
    if let Some(page) = page {
        command.args(["--page", page]);
    }
    if let Some(approve) = approve {
        command.args(["--approve", approve]);
    }
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("无法启动主机窗口：{error}"))
}

#[cfg(test)]
mod tests {
    use super::usable_version;

    #[test]
    fn webview2_versions_follow_the_detection_rule() {
        assert!(usable_version("142.0.3595.80"));
        assert!(!usable_version(""));
        assert!(!usable_version("0.0.0.0"));
        assert!(!usable_version("garbage"));
    }
}
