//! Windowless launcher for the sign-in autostart entry: runs `lunet-host.exe` from the same
//! directory with the same arguments and no console window, and shows a message box if it
//! fails. `lunet-host.exe` stays a console program so `install`, `status` and `approve` keep
//! printing to the terminal; only this launcher uses the Windows subsystem.

#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use std::{
        os::windows::process::CommandExt,
        process::{Command, ExitCode, Stdio},
    };
    use windows::{
        Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW},
        core::PCWSTR,
    };
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const HOST_FILE: &str = "lunet-host.exe";
    const MAX_DETAIL_CHARS: usize = 1500;

    let outcome = std::env::current_exe()
        .map_err(|error| error.to_string())
        .and_then(|launcher| {
            let host = launcher.with_file_name(HOST_FILE);
            Command::new(&host)
                .args(std::env::args_os().skip(1))
                .stdin(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .map_err(|error| format!("{}: {error}", host.display()))
        });
    let detail = match outcome {
        Ok(output) if output.status.success() => return ExitCode::SUCCESS,
        Ok(output) => {
            let text = if output.stderr.is_empty() {
                output.stdout
            } else {
                output.stderr
            };
            let text = String::from_utf8_lossy(&text);
            let text = text.trim();
            // Keep the end: it holds the error and the host log tail.
            let skip = text.chars().count().saturating_sub(MAX_DETAIL_CHARS);
            format!(
                "（{}）\n\n{}",
                output.status,
                text.chars().skip(skip).collect::<String>()
            )
        }
        Err(error) => error,
    };
    let text: Vec<u16> = format!("LanGameOS Lunet 串流主机未能在后台启动。\n{detail}")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let title: Vec<u16> = "LanGameOS Lunet".encode_utf16().chain(Some(0)).collect();
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
    ExitCode::from(2)
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("lunet-hostw is the Windows sign-in launcher for lunet-host");
    std::process::ExitCode::from(2)
}
