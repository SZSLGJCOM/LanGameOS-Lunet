//! Per-user sign-in autostart through `HKCU\...\CurrentVersion\Run`. No administrator rights,
//! service or scheduled task: the host has to run in the signed-in desktop session to capture
//! the display, inject input and use the current user's DPAPI identity.

use crate::command_line::{join_command_line, quote_argument, split_program};
use serde::Serialize;
use std::{
    ffi::c_void,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, WIN32_ERROR},
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW,
            RegGetValueW, RegSetKeyValueW,
        },
    },
    core::PCWSTR,
};

/// A string value under `HKEY_CURRENT_USER`.
pub struct UserValue {
    pub key: &'static str,
    pub name: &'static str,
}

pub const RUN_VALUE: UserValue = UserValue {
    key: r"Software\Microsoft\Windows\CurrentVersion\Run",
    name: "LunetHost",
};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn check(error: WIN32_ERROR, action: &str, value: &UserValue) -> Result<(), String> {
    error
        .ok()
        .map_err(|error| format!("{action} HKCU\\{}\\{}: {error}", value.key, value.name))
}

impl UserValue {
    pub fn read(&self) -> Result<Option<String>, String> {
        self.read_in(HKEY_CURRENT_USER, "HKCU")
    }

    /// Reads the same key and name under `HKEY_LOCAL_MACHINE` (read-only; never written).
    pub fn read_machine(&self) -> Result<Option<String>, String> {
        self.read_in(HKEY_LOCAL_MACHINE, "HKLM")
    }

    fn read_in(&self, root: HKEY, root_name: &str) -> Result<Option<String>, String> {
        let check = |error: WIN32_ERROR| {
            error
                .ok()
                .map_err(|error| format!("read {root_name}\\{}\\{}: {error}", self.key, self.name))
        };
        let (key, name) = (wide(self.key), wide(self.name));
        let mut bytes = 0u32;
        let status = unsafe {
            RegGetValueW(
                root,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                None,
                Some(&mut bytes),
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        check(status)?;
        let mut data = vec![0u16; (bytes as usize).div_ceil(2)];
        let status = unsafe {
            RegGetValueW(
                root,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(data.as_mut_ptr().cast::<c_void>()),
                Some(&mut bytes),
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        check(status)?;
        let length = data
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(data.len());
        String::from_utf16(&data[..length])
            .map(Some)
            .map_err(|error| error.to_string())
    }

    pub fn write(&self, text: &str) -> Result<(), String> {
        let (key, name, data) = (wide(self.key), wide(self.name), wide(text));
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                REG_SZ.0,
                Some(data.as_ptr().cast::<c_void>()),
                (data.len() * 2) as u32,
            )
        };
        check(status, "write", self)
    }

    /// Returns whether a value was removed.
    pub fn remove(&self) -> Result<bool, String> {
        let (key, name) = (wide(self.key), wide(self.name));
        let status = unsafe {
            RegDeleteKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        check(status, "delete", self).map(|()| true)
    }
}

pub fn command_line(executable: &Path, arguments: &[String]) -> Result<String, String> {
    let program = executable
        .to_str()
        .ok_or("lunet-host 路径不是有效的 Unicode，无法写入自启动项")?;
    Ok(join_command_line(program, arguments))
}

/// How a sign-in autostart entry is registered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AutostartKind {
    /// `HKCU\...\CurrentVersion\Run\LunetHost`, what `lunet-host install` writes.
    HkcuRun,
    /// A Task Scheduler task named `\LunetHost` (lunet-host never creates one).
    ScheduledTask,
    /// Anything else found: the machine-wide `HKLM\...\Run\LunetHost`, or a file whose name
    /// contains `lunet` in the user's Startup folder.
    Other,
}

/// One autostart entry that was found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutostartEntry {
    pub kind: AutostartKind,
    /// Registry value, task path or Startup-folder file.
    pub location: String,
    /// The command line it runs; `null` for a Startup-folder file (a shortcut is not resolved).
    pub command: Option<String>,
    /// The program of that command line; `null` when there is no command.
    pub executable: Option<String>,
    /// Whether the program is this `lunet-host.exe`, directly or through `lunet-hostw.exe`
    /// in the same folder. `null` when there is no program or the current binary is unknown.
    pub points_to_current_binary: Option<bool>,
    /// Whether the program is the windowless launcher `lunet-hostw.exe`; `null` when there is
    /// no program.
    pub via_launcher: Option<bool>,
}

/// Read-only view of sign-in autostart for `lunet-host status` (`autostartDetails`). The
/// top-level fields repeat the first entry (`HKCU` Run first, then the task, then others);
/// they are `null` when `enabled` is false.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutostartStatus {
    pub enabled: bool,
    pub kind: Option<AutostartKind>,
    pub location: Option<String>,
    pub command: Option<String>,
    pub executable: Option<String>,
    pub points_to_current_binary: Option<bool>,
    pub via_launcher: Option<bool>,
    pub entries: Vec<AutostartEntry>,
    /// Sources that could not be read (the result may then miss an entry).
    pub detection_errors: Vec<String>,
}

impl AutostartStatus {
    pub fn from_entries(entries: Vec<AutostartEntry>, detection_errors: Vec<String>) -> Self {
        let first = entries.first().cloned();
        Self {
            enabled: first.is_some(),
            kind: first.as_ref().map(|entry| entry.kind),
            location: first.as_ref().map(|entry| entry.location.clone()),
            command: first.as_ref().and_then(|entry| entry.command.clone()),
            executable: first.as_ref().and_then(|entry| entry.executable.clone()),
            points_to_current_binary: first
                .as_ref()
                .and_then(|entry| entry.points_to_current_binary),
            via_launcher: first.as_ref().and_then(|entry| entry.via_launcher),
            entries,
            detection_errors,
        }
    }
}

/// Where [`detect`] looks; tests point it at private locations.
pub struct AutostartSources<'a> {
    pub run: &'a UserValue,
    /// Also read the same value under `HKLM`.
    pub machine_run: bool,
    /// Task Scheduler path queried with `schtasks /Query /XML` (read-only).
    pub task: Option<String>,
    pub startup_folder: Option<PathBuf>,
}

impl<'a> AutostartSources<'a> {
    pub fn system(run: &'a UserValue) -> Self {
        Self {
            run,
            machine_run: true,
            task: Some(format!(r"\{}", run.name)),
            startup_folder: std::env::var_os("APPDATA").map(|appdata| {
                PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs\Startup")
            }),
        }
    }
}

/// Finds autostart entries without changing anything: no registry write, no task change.
pub fn detect(sources: &AutostartSources, current: Option<&Path>) -> AutostartStatus {
    let mut entries = Vec::new();
    let mut errors = Vec::new();
    let run_location = |root: &str| format!(r"{root}\{}\{}", sources.run.key, sources.run.name);
    match sources.run.read() {
        Ok(Some(line)) => entries.push(command_entry(
            AutostartKind::HkcuRun,
            run_location("HKCU"),
            line,
            current,
        )),
        Ok(None) => {}
        Err(error) => errors.push(error),
    }
    if let Some(task) = &sources.task {
        match query_task(task) {
            Ok(Some(line)) => entries.push(command_entry(
                AutostartKind::ScheduledTask,
                task.clone(),
                line,
                current,
            )),
            Ok(None) => {}
            Err(error) => errors.push(error),
        }
    }
    if sources.machine_run {
        match sources.run.read_machine() {
            Ok(Some(line)) => entries.push(command_entry(
                AutostartKind::Other,
                run_location("HKLM"),
                line,
                current,
            )),
            Ok(None) => {}
            Err(error) => errors.push(error),
        }
    }
    if let Some(folder) = &sources.startup_folder {
        match std::fs::read_dir(folder) {
            Ok(items) => {
                let mut files: Vec<PathBuf> = items
                    .filter_map(Result::ok)
                    .map(|item| item.path())
                    .filter(|path| {
                        path.is_file()
                            && path.file_name().is_some_and(|name| {
                                name.to_string_lossy().to_lowercase().contains("lunet")
                            })
                    })
                    .collect();
                files.sort();
                entries.extend(files.into_iter().map(|path| AutostartEntry {
                    kind: AutostartKind::Other,
                    location: path.display().to_string(),
                    command: None,
                    executable: None,
                    points_to_current_binary: None,
                    via_launcher: None,
                }));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => errors.push(format!("read {}: {error}", folder.display())),
        }
    }
    AutostartStatus::from_entries(entries, errors)
}

pub fn command_entry(
    kind: AutostartKind,
    location: String,
    line: String,
    current: Option<&Path>,
) -> AutostartEntry {
    let executable = program_of(&line);
    let via_launcher = executable
        .as_deref()
        .map(|program| file_name(program).eq_ignore_ascii_case(crate::host_entry::LAUNCHER_FILE));
    let points_to_current_binary = match (&executable, current) {
        (Some(program), Some(current)) => {
            let program = Path::new(program);
            let host = if via_launcher == Some(true) {
                program.with_file_name(HOST_FILE)
            } else {
                program.to_path_buf()
            };
            Some(same_file(&host, current))
        }
        _ => None,
    };
    AutostartEntry {
        kind,
        location,
        command: Some(line),
        executable,
        points_to_current_binary,
        via_launcher,
    }
}

/// The console host the launcher starts from its own folder (`src/bin/lunet-hostw.rs`).
const HOST_FILE: &str = "lunet-host.exe";

fn file_name(program: &str) -> &str {
    program.rsplit(['\\', '/']).next().unwrap_or(program)
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => {
            let normal = |path: &Path| path.to_string_lossy().replace('/', "\\").to_lowercase();
            normal(a) == normal(b)
        }
    }
}

fn program_of(line: &str) -> Option<String> {
    let (program, _) = split_program(line);
    (!program.is_empty()).then(|| program.to_owned())
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// `schtasks /Query /TN <task> /XML`: `None` when the task does not exist (non-zero exit).
fn query_task(task: &str) -> Result<Option<String>, String> {
    let output = Command::new("schtasks.exe")
        .args(["/Query", "/TN", task, "/XML"])
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|error| format!("schtasks /Query /TN {task}: {error}"))?;
    if !output.status.success() {
        return Ok(None);
    }
    Ok(task_command(&decode_output(&output.stdout)))
}

/// `schtasks` writes the task XML as UTF-16 when it declares that encoding, else bytes.
pub fn decode_output(bytes: &[u8]) -> String {
    let utf16 = bytes.starts_with(&[0xFF, 0xFE]) || (bytes.len() >= 2 && bytes[1] == 0);
    if utf16 {
        let (pairs, _) = bytes.as_chunks::<2>();
        let units = pairs.iter().copied().map(u16::from_le_bytes);
        char::decode_utf16(units)
            .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
            .skip_while(|&ch| ch == '\u{feff}')
            .collect()
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// The first `<Exec>` action of a task as one command line (`"Command" Arguments`).
pub fn task_command(xml: &str) -> Option<String> {
    let exec = xml.split("<Exec>").nth(1)?.split("</Exec>").next()?;
    let element = |name: &str| {
        let value = exec
            .split(&format!("<{name}>"))
            .nth(1)?
            .split(&format!("</{name}>"))
            .next()?;
        Some(unescape_xml(value.trim()))
    };
    let command = element("Command")?;
    Some(
        match element("Arguments").filter(|arguments| !arguments.is_empty()) {
            Some(arguments) => format!("{} {arguments}", quote_argument(&command)),
            None => quote_argument(&command),
        },
    )
}

fn unescape_xml(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_round_trip_through_windows_quoting() {
        assert_eq!(quote_argument("start"), "start");
        assert_eq!(quote_argument(""), "\"\"");
        assert_eq!(
            quote_argument(r"C:\Program Files\lunet-host.exe"),
            r#""C:\Program Files\lunet-host.exe""#
        );
        assert_eq!(quote_argument(r"D:\with space\"), r#""D:\with space\\""#);
        assert_eq!(quote_argument(r#"a"b"#), r#""a\"b""#);
        assert_eq!(quote_argument(r#"a\"b c"#), r#""a\\\"b c""#);
        assert_eq!(quote_argument(r"C:\no\spaces\"), r"C:\no\spaces\");
        let line = command_line(
            Path::new(r"C:\Program Files\LanGameOS Lunet\lunet-host.exe"),
            &[
                "start".to_owned(),
                "--state-dir".to_owned(),
                r"D:\a b\".to_owned(),
            ],
        )
        .unwrap();
        assert_eq!(
            line,
            r#""C:\Program Files\LanGameOS Lunet\lunet-host.exe" start --state-dir "D:\a b\\""#
        );
    }

    #[test]
    fn user_value_writes_reads_and_removes_without_touching_run() {
        // A private test key, never the Run key, so testing cannot enable autostart.
        let key: &'static str =
            Box::leak(format!(r"Software\LunetHostTest-{}", uuid::Uuid::new_v4()).into_boxed_str());
        let value = UserValue {
            key,
            name: "LunetHost",
        };
        assert_eq!(value.read().unwrap(), None);
        value
            .write(r#""C:\x y\lunet-host.exe" start --no-wait"#)
            .unwrap();
        assert_eq!(
            value.read().unwrap().as_deref(),
            Some(r#""C:\x y\lunet-host.exe" start --no-wait"#)
        );
        assert!(value.remove().unwrap());
        assert!(!value.remove().unwrap());
        assert_eq!(value.read().unwrap(), None);
        let wide_key = wide(key);
        unsafe {
            let _ = windows::Win32::System::Registry::RegDeleteKeyW(
                HKEY_CURRENT_USER,
                PCWSTR(wide_key.as_ptr()),
            );
        }
    }

    #[test]
    fn command_lines_classify_the_launcher_and_the_current_binary() {
        assert_eq!(
            program_of(r#""C:\Lunet Host\lunet-hostw.exe" start --fps 30"#).as_deref(),
            Some(r"C:\Lunet Host\lunet-hostw.exe")
        );
        assert_eq!(
            program_of(r"C:\x\lunet-host.exe start --no-wait").as_deref(),
            Some(r"C:\x\lunet-host.exe")
        );
        assert_eq!(program_of("  "), None);

        let directory = std::env::temp_dir().join(format!("lunet-auto {}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let host = directory.join("lunet-host.exe");
        std::fs::write(&host, b"").unwrap();
        let launcher_line = command_line(
            &directory.join(crate::host_entry::LAUNCHER_FILE),
            &["start".to_owned()],
        )
        .unwrap();
        let entry = command_entry(
            AutostartKind::HkcuRun,
            "HKCU".to_owned(),
            launcher_line.clone(),
            Some(&host),
        );
        assert_eq!(entry.via_launcher, Some(true));
        assert_eq!(
            entry.points_to_current_binary,
            Some(true),
            "launcher in the same folder"
        );
        assert_eq!(entry.command.as_deref(), Some(launcher_line.as_str()));

        let direct = command_line(&host, &["start".to_owned(), "--no-wait".to_owned()]).unwrap();
        let entry = command_entry(
            AutostartKind::HkcuRun,
            "HKCU".to_owned(),
            direct,
            Some(&host),
        );
        assert_eq!(
            (entry.via_launcher, entry.points_to_current_binary),
            (Some(false), Some(true))
        );

        let elsewhere = command_entry(
            AutostartKind::HkcuRun,
            "HKCU".to_owned(),
            r#""D:\old build\lunet-hostw.exe" start"#.to_owned(),
            Some(&host),
        );
        assert_eq!(elsewhere.points_to_current_binary, Some(false));
        let unknown = command_entry(
            AutostartKind::Other,
            "x".to_owned(),
            "lunet-host.exe".to_owned(),
            None,
        );
        assert_eq!(unknown.points_to_current_binary, None);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn scheduled_task_xml_gives_its_command_line() {
        let xml = "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n<Task><Actions Context=\"Author\">\r\n<Exec>\r\n  <Command>C:\\Lunet Host\\lunet-hostw.exe</Command>\r\n  <Arguments>start --advertise &quot;a b&quot; &amp; more</Arguments>\r\n</Exec></Actions></Task>";
        assert_eq!(
            task_command(xml).as_deref(),
            Some(r#""C:\Lunet Host\lunet-hostw.exe" start --advertise "a b" & more"#)
        );
        assert_eq!(
            task_command("<Exec><Command>calc.exe</Command></Exec>").as_deref(),
            Some("calc.exe")
        );
        assert_eq!(task_command("<Task/>"), None);
        let utf16: Vec<u8> = std::iter::once(0xFEFFu16)
            .chain(xml.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(decode_output(&utf16), xml);
        assert_eq!(decode_output(xml.as_bytes()), xml);
        assert_eq!(
            decode_output(&[0xff, 0xfe, 0x00, 0xd8, 0x41, 0x00]),
            "\u{fffd}A"
        );
    }

    #[test]
    fn detect_reads_run_value_and_startup_folder_without_writing() {
        let key: &'static str =
            Box::leak(format!(r"Software\LunetHostTest-{}", uuid::Uuid::new_v4()).into_boxed_str());
        let value = UserValue {
            key,
            name: "LunetHost",
        };
        let startup = std::env::temp_dir().join(format!("lunet-startup-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&startup).unwrap();
        let sources = AutostartSources {
            run: &value,
            machine_run: true,
            // A task that cannot exist: the real query runs, read-only, and finds nothing.
            task: Some(format!(r"\LunetHostTest-{}", uuid::Uuid::new_v4())),
            startup_folder: Some(startup.clone()),
        };
        let none = detect(&sources, None);
        assert!(!none.enabled, "{none:?}");
        assert_eq!((none.kind, none.command.clone()), (None, None));
        assert!(
            none.detection_errors.is_empty(),
            "{:?}",
            none.detection_errors
        );
        let json = serde_json::to_value(&none).unwrap();
        for field in [
            "kind",
            "location",
            "command",
            "executable",
            "pointsToCurrentBinary",
            "viaLauncher",
        ] {
            assert!(json[field].is_null(), "{field}");
        }

        std::fs::write(startup.join("Lunet Host.lnk"), b"").unwrap();
        std::fs::write(startup.join("other.lnk"), b"").unwrap();
        value.write(r#""C:\Lunet\lunet-hostw.exe" start"#).unwrap();
        let found = detect(&sources, Some(Path::new(r"C:\Lunet\lunet-host.exe")));
        assert!(found.enabled);
        assert_eq!(found.kind, Some(AutostartKind::HkcuRun));
        assert_eq!(found.via_launcher, Some(true));
        assert_eq!(found.points_to_current_binary, Some(true));
        assert_eq!(found.entries.len(), 2, "{:?}", found.entries);
        assert_eq!(found.entries[1].kind, AutostartKind::Other);
        assert_eq!(found.entries[1].command, None);
        let json = serde_json::to_value(&found).unwrap();
        assert_eq!(json["kind"], "hkcu-run");
        assert_eq!(json["entries"][1]["kind"], "other");

        value.remove().unwrap();
        let wide_key = wide(key);
        unsafe {
            let _ = windows::Win32::System::Registry::RegDeleteKeyW(
                HKEY_CURRENT_USER,
                PCWSTR(wide_key.as_ptr()),
            );
        }
        std::fs::remove_dir_all(startup).unwrap();
    }
}
