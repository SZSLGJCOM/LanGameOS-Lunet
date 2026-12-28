//! Launch the user-installed ARM64 Steam client in the Linux guest.
//!
//! Android writes one argument per line to [`PLAN_FILE_NAME`] in the shared runtime
//! directory. [`LAUNCHER_SCRIPT`] reads that plan at startup. User arguments extend
//! the defaults. The CEF failure marker overrides GPU opt-in to avoid reopening
//! a black Big Picture window.

use std::io;
use std::path::{Path, PathBuf};

use crate::{Bind, InputDevices, ProotSpec, SessionDirs, session_spec};

#[path = "chrome_flags.rs"]
pub mod chrome_flags;
#[path = "steam_language.rs"]
pub mod steam_language;
pub use chrome_flags::{cef_gpu_wanted, merge_chrome_feature_args, merge_feature_csv};

/// The host directory can start empty. Steam is installed separately from the APK.
pub fn prepare_host_dir(path: &Path) -> io::Result<()> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Steam directory must be absolute",
        ));
    }
    std::fs::create_dir_all(path)
}

/// Steam install root inside the rootfs (bootstrap downloaded from Valve on the device).
pub const STEAM_ROOT: &str = "/opt/steam";
/// Native ARM64 client binary.
pub const STEAM_CLIENT: &str = "/opt/steam/steamrtarm64/steam";
/// Guest path of the launcher script.
pub const LAUNCHER_PATH: &str = "/usr/local/bin/lunet-steam";
/// Repo version of the guest launcher script.
pub const LAUNCHER_SCRIPT: &str = include_str!("../guest/lunet-steam");
/// Runtime-dir mailbox for a single run, install or downloads request. The launcher
/// validates the request again before handing it to the running client.
pub const OPEN_URI_FILE: &str = "steam-open.uri";
/// The watcher accepts Android requests only after the initial, possibly deferred, request
/// has finished writing to the mailbox. The launcher removes this marker on exit.
pub const OPEN_READY_FILE: &str = "steam-open.ready";
/// Guest `HOME` of the Steam session.
pub const STEAM_HOME: &str = "/home/lunet";
/// Fixed client flags: PRoot cannot host CEF's sandbox; no crash-monitor process.
pub const CLIENT_ARGS: [&str; 2] = ["-no-cef-sandbox", "-nocrashmonitor"];
/// A client or setup session opens Big Picture. A game request leaves Steam in the background.
pub const UI_ARG: &str = "-gamepadui";
const GAME_ARG: &str = "-silent";
/// CEF software compositing; the GPU path renders black under Xwayland with glamor off.
pub const CEF_GPU_OFF_ARGS: [&str; 2] = ["-cef-disable-gpu", "-cef-disable-gpu-compositing"];
/// Guest file of extend-only user args (comma or whitespace separated, `#` comment lines).
pub const USER_ARGS_FILE: &str = "/var/lib/lunet/steam_args";
/// Guest file whose existence is the explicit opt-out of [`CEF_GPU_OFF_ARGS`].
pub const CEF_GPU_OPT_OUT_FILE: &str = "/var/lib/lunet/steam_cef_gpu";
/// Guest/host env that also opts into the CEF GPU path (same effect as the file).
pub const CEF_GPU_ENV: &str = "LUNET_STEAM_CEF_GPU";
/// Guest marker the launcher script writes after a CEF GPU session lost the Vulkan device
/// (CSF fatal error / `DEVICE LOST` in steamwebhelper.log). While it exists the GPU-off flags
/// stay even with [`CEF_GPU_OPT_OUT_FILE`]; delete it to retry (e.g. after a driver update).
pub const CEF_GPU_FAILED_FILE: &str = "/var/lib/lunet/steam_cef_gpu_failed";
/// Host/guest env of the quiet-USB A/B switch (default off): `1`/`true`/`yes`/`on` binds an
/// empty dir over each of [`QUIET_USB_GUEST_DIRS`] for the Steam session only; `probe` adds no
/// bind and only makes the launcher script log what the guest sees; anything else is off. When
/// set it wins over [`QUIET_USB_FILE`] (so `0` turns a present file off).
pub const QUIET_USB_ENV: &str = "LUNET_STEAM_QUIET_USB";
/// Guest flag file of the same switch: content `probe` means probe, any other content means on.
pub const QUIET_USB_FILE: &str = "/var/lib/lunet/steam_quiet_usb";
/// Host dir inside the session runtime dir holding the empty bind sources.
pub const QUIET_USB_RUNTIME_DIR: &str = "quiet-usb";
/// Guest path hidden by the switch, the host subdir bound over it and the empty subdirs made in
/// it. Steam's CSteamController thread runs DetectUsbEntities in a loop under PRoot (libusb
/// init, udev monitor, then `udev_enumerate_scan_devices` on the `usb` subsystem, which fails
/// on Android's sysfs and is retried). With an empty `/sys/bus/usb/devices` the scan finds no
/// USB device instead of failing. Input paths (`/dev/input`, `/sys/class/input`,
/// `/run/udev`) are not touched; Android apps cannot open USB devices anyway.
pub const QUIET_USB_GUEST_DIRS: [(&str, &str, &[&str]); 1] =
    [("/sys/bus/usb", "sys-bus-usb", &["devices", "drivers"])];
/// Plan file name inside the session runtime dir (guest [`crate::GUEST_RUNTIME_DIR`]).
pub const PLAN_FILE_NAME: &str = "steam-session.args";
/// Guest DNS file; the app binds its generated copy over it (`guest_dns` in lunet-core).
pub const GUEST_RESOLV_CONF: &str = "/etc/resolv.conf";
/// Client library dirs, set by the launcher script inside the guest only (never in PRoot's
/// own environment, where Android's linker would read it).
pub const CLIENT_LIBRARY_DIRS: [&str; 3] = [
    "/opt/steam/steamrtarm64",
    "/opt/steam/steamrtarm64/libs",
    "/opt/steam/linuxarm64",
];
/// Session environment (PRoot passes it to the guest). `HOME` is launcher-owned
/// (`/root`); the script sets [`STEAM_HOME`] itself.
///
/// `DISPLAY` is **not** hard-coded here. The narrow X bridge lives in
/// [`LAUNCHER_SCRIPT`] (`guest/lunet-steam`): after the session compositor binds
/// `wayland-lunet`, the script starts sidecar Xwayland (`-ac`, no cookie) and
/// exports `DISPLAY=:1` when unset; if `DISPLAY` is set but the X11 socket is
/// dead, it relaunches. Session code must not inject a fake `DISPLAY` without a
/// live X server.
pub const SESSION_ENV: [(&str, &str); 3] =
    [("STEAM_RUNTIME", "0"), ("STEAMOS", "1"), ("SteamDeck", "1")];
/// Upper bound of user args taken from the file; more are ignored.
pub const MAX_USER_ARGS: usize = 32;

/// Quiet-USB A/B switch ([`QUIET_USB_ENV`] / [`QUIET_USB_FILE`]). Default off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QuietUsb {
    /// No bind, no env: the session is exactly as without the switch.
    #[default]
    Off,
    /// No bind; the launcher script logs what Steam would see.
    Probe,
    /// Empty-dir binds over [`QUIET_USB_GUEST_DIRS`], plus the log.
    On,
}

impl QuietUsb {
    /// Env value: `1`/`true`/`yes`/`on` is on, `probe` is probe, anything else is off.
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Self::On,
            "probe" => Self::Probe,
            _ => Self::Off,
        }
    }

    /// Flag file content: `probe` is probe, anything else (also empty) is on.
    pub fn from_file_text(text: &str) -> Self {
        if text.trim().eq_ignore_ascii_case("probe") {
            Self::Probe
        } else {
            Self::On
        }
    }

    /// Environment overrides the flag file. Without either, keep the profile default.
    pub fn resolve(self, file_text: Option<&str>, env: Option<&str>) -> Self {
        match (env, file_text) {
            (Some(v), _) => Self::parse(v),
            (None, Some(t)) => Self::from_file_text(t),
            (None, None) => self,
        }
    }
}

/// Makes the empty bind sources under `<runtime_dir>/quiet-usb/` (recreated, so nothing stale
/// can show up as a device) and returns the binds over [`QUIET_USB_GUEST_DIRS`].
pub fn quiet_usb_binds(runtime_dir: &Path) -> io::Result<Vec<Bind>> {
    let base = runtime_dir.join(QUIET_USB_RUNTIME_DIR);
    let mut out = Vec::new();
    for (guest, sub, children) in QUIET_USB_GUEST_DIRS {
        let host = base.join(sub);
        if std::fs::symlink_metadata(&host).is_ok() {
            std::fs::remove_dir_all(&host)?;
        }
        std::fs::create_dir_all(&host)?;
        for child in children {
            std::fs::create_dir(host.join(child))?;
        }
        out.push(Bind {
            host: host.to_string_lossy().into_owned(),
            guest: guest.to_owned(),
        });
    }
    Ok(out)
}

/// User overrides. Default: no extra args, CEF GPU off, quiet USB off.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SteamOverrides {
    /// Extra client args, appended after the defaults (duplicates dropped).
    pub user_args: Vec<String>,
    /// `true` only with the explicit opt-out: the CEF GPU-off flags are not added.
    pub cef_gpu: bool,
    /// Steam API language passed as `-language <name>`: the device language, only while the user
    /// never chose one in Steam ([`steam_language`]). `None` passes nothing.
    pub language: Option<String>,
    /// Quiet-USB A/B switch; [`QuietUsb::Off`] leaves the session spec untouched.
    pub quiet_usb: QuietUsb,
}

impl SteamOverrides {
    /// Split an args file: commas and whitespace separate, `#` lines are comments, only
    /// `-`-prefixed tokens are kept.
    pub fn parse_user_args(text: &str) -> Vec<String> {
        text.lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .flat_map(|l| l.split(|c: char| c == ',' || c.is_whitespace()))
            .filter(|a| a.starts_with('-') && a.len() > 1)
            .take(MAX_USER_ARGS)
            .map(str::to_owned)
            .collect()
    }

    /// Read stored values without applying Android process settings.
    pub fn from_rootfs(rootfs: &Path) -> Self {
        Self::read(rootfs, None, QuietUsb::Off, None)
    }

    /// Android hides inaccessible USB sysfs entries by default. Steam otherwise
    /// repeats a failed controller scan every three seconds under PRoot.
    pub fn from_rootfs_and_env(rootfs: &Path, cef_gpu_env: Option<&str>) -> Self {
        let usb = std::env::var(QUIET_USB_ENV).ok();
        let settings = Self::read(rootfs, cef_gpu_env, QuietUsb::On, usb.as_deref());
        let device = crate::guest_locale::DeviceLocale::from_process_env();
        settings.with_device_language(rootfs, device.language_tag.as_deref())
    }

    fn read(
        rootfs: &Path,
        cef_gpu_env: Option<&str>,
        usb_default: QuietUsb,
        usb_env: Option<&str>,
    ) -> Self {
        let host = |guest: &str| rootfs.join(guest.trim_start_matches('/'));
        Self {
            user_args: std::fs::read_to_string(host(USER_ARGS_FILE))
                .map(|text| Self::parse_user_args(&text))
                .unwrap_or_default(),
            cef_gpu: cef_gpu_wanted(
                host(CEF_GPU_OPT_OUT_FILE).exists(),
                host(CEF_GPU_FAILED_FILE).exists(),
                cef_gpu_env,
            ),
            language: None,
            quiet_usb: usb_default.resolve(
                std::fs::read_to_string(host(QUIET_USB_FILE)).ok().as_deref(),
                usb_env,
            ),
        }
    }

    /// Sets [`Self::language`] from the device language tag (`LUNET_GUEST_LOCALE`, BCP 47) under
    /// the [`steam_language`] rule: only the client registry's language key and the user args are
    /// looked at; no account file is read. A passed language is recorded in
    /// [`steam_language::PASSED_FILE`] so Steam writing it back is not taken for a user choice.
    pub fn with_device_language(mut self, rootfs: &Path, device_tag: Option<&str>) -> Self {
        let registry = steam_language::registry_state(rootfs);
        self.language = steam_language::language_to_pass(device_tag, registry, &self.user_args).map(str::to_owned);
        if let Some(language) = &self.language {
            // Best effort: without the record a written-back value later counts as the user's.
            let _ = steam_language::record_passed(rootfs, language);
        }
        self
    }
}

/// The Steam session as the guest runs it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SteamSessionProfile {
    pub overrides: SteamOverrides,
    game_launch: bool,
}

impl SteamSessionProfile {
    pub fn new(overrides: SteamOverrides) -> Self {
        Self { overrides, game_launch: false }
    }

    /// Publish this launch's arguments before the guest can read them.
    /// A write failure must not launch Steam with the previous session's settings.
    pub fn prepare(
        rootfs: &Path,
        runtime_dir: &Path,
        cef_gpu_env: Option<&str>,
        request: &[String],
    ) -> io::Result<Self> {
        let cef_gpu = cef_gpu_env.map(str::trim).filter(|value| !value.is_empty()).unwrap_or("1");
        let mut profile = Self::new(SteamOverrides::from_rootfs_and_env(rootfs, Some(cef_gpu)));
        // A Proton install may also carry a game pin. Only the actual request selects the UI.
        profile.game_launch = matches!(request, [uri] if uri.starts_with("steam://rungameid/"));
        profile.write_plan(runtime_dir)?;
        Ok(profile)
    }

    /// Session args after the fixed client flags: UI, CEF GPU-off (unless opted out), the device
    /// language (`-language <name>`, see [`SteamOverrides::language`]), then the user's extras. Extend-only: a user arg never replaces or removes a default.
    pub fn args(&self) -> Vec<String> {
        let ui = if self.game_launch { GAME_ARG } else { UI_ARG };
        let mut out: Vec<String> = vec![ui.into()];
        if !self.overrides.cef_gpu {
            out.extend(CEF_GPU_OFF_ARGS.iter().map(|a| (*a).to_owned()));
        }
        if let Some(language) = &self.overrides.language {
            out.push(steam_language::LANGUAGE_ARG.to_owned());
            out.push(language.clone());
        }
        for a in &self.overrides.user_args {
            if self.game_launch && matches!(
                a.to_ascii_lowercase().as_str(),
                "-gamepadui" | "-bigpicture" | "-tenfoot" | "-steamdeck" | "-steamos"
            ) {
                continue;
            }
            if !out.contains(a) && !CLIENT_ARGS.contains(&a.as_str()) {
                out.push(a.clone());
            }
        }
        out
    }

    /// Full client argv as the launcher script runs it.
    pub fn client_argv(&self) -> Vec<String> {
        let mut argv = vec![STEAM_CLIENT.to_owned()];
        argv.extend(CLIENT_ARGS.iter().map(|a| (*a).to_owned()));
        argv.extend(self.args());
        argv
    }

    /// Environment for the PRoot spec.
    pub fn env(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = SESSION_ENV
            .iter()
            .filter(|(key, _)| !self.game_launch || *key == "STEAM_RUNTIME")
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        if self.overrides.cef_gpu {
            out.push((CEF_GPU_ENV.to_owned(), "1".to_owned()));
        }
        out
    }

    /// Guest `LD_LIBRARY_PATH` of the client (set by the script, see [`CLIENT_LIBRARY_DIRS`]).
    pub fn client_library_path() -> String {
        CLIENT_LIBRARY_DIRS.join(":")
    }

    /// Plan file contents: one arg per line.
    pub fn plan_text(&self) -> String {
        self.args().iter().map(|a| format!("{a}\n")).collect()
    }

    /// Write the plan into the host runtime dir (temp file + rename, so the guest never reads
    /// a partial plan).
    pub fn write_plan(&self, runtime_dir: &Path) -> io::Result<PathBuf> {
        let path = runtime_dir.join(PLAN_FILE_NAME);
        let tmp = runtime_dir.join(format!("{PLAN_FILE_NAME}.tmp"));
        std::fs::write(&tmp, self.plan_text())?;
        std::fs::rename(&tmp, &path)?;
        Ok(path)
    }

    /// Extra binds of the session: the generated `resolv.conf` when the app has DNS servers.
    /// The runtime dir (`/run/lunet`) and `/dev/shm` binds plus [`crate::PROOT_COMPAT_FLAGS`]
    /// come from [`crate::build`] for every guest; the compat preload
    /// ([`crate::EVDEV_SHIM_PATH`]) comes with [`InputDevices`].
    pub fn binds(host_resolv_conf: Option<&str>) -> Vec<Bind> {
        host_resolv_conf
            .map(|host| Bind {
                host: host.to_owned(),
                guest: GUEST_RESOLV_CONF.to_owned(),
            })
            .into_iter()
            .collect()
    }

    /// PRoot spec that runs [`LAUNCHER_PATH`] with this profile's env and binds.
    pub fn proot_spec(
        &self,
        dirs: &SessionDirs,
        wayland_display: &str,
        host_resolv_conf: Option<&str>,
        extra_env: Vec<(String, String)>,
        input: Option<InputDevices>,
    ) -> ProotSpec {
        let mut env = self.env();
        env.extend(extra_env);
        let mut binds = Self::binds(host_resolv_conf);
        match self.overrides.quiet_usb {
            QuietUsb::Off => {}
            QuietUsb::Probe => env.push((QUIET_USB_ENV.to_owned(), "probe".to_owned())),
            QuietUsb::On => match quiet_usb_binds(Path::new(&dirs.runtime_dir)) {
                Ok(extra) => {
                    binds.extend(extra);
                    env.push((QUIET_USB_ENV.to_owned(), "1".to_owned()));
                }
                Err(_) => env.push((QUIET_USB_ENV.to_owned(), "mkdir-failed".to_owned())),
            },
        }
        session_spec(
            dirs,
            wayland_display,
            vec![LAUNCHER_PATH.to_owned()],
            binds,
            env,
            input,
        )
    }
}

#[cfg(test)]
#[path = "steam_session_tests.rs"]
mod tests;
