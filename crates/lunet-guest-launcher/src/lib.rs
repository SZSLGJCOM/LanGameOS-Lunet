//! Build and spawn PRoot sessions for Linux guest programs.
//!
//! The Android package supplies the PRoot executable and loader. The rootfs
//! stays in app data. When [`InputDevices`] is present, the program runs under
//! `lunet-evdevd` with its gamepad shim in `LD_PRELOAD`.
//! [`steam_session`] builds the native ARM64 Steam launch plan.

use std::collections::{BTreeMap, VecDeque};
use std::io::{self, BufRead, BufReader};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub use lunet_pc_runtime::container::ContainerPaths;
pub use lunet_pc_runtime::launcher::{LaunchError, LaunchPlan, RESERVED_ENV};
use lunet_pc_runtime::session::FailureKind;

mod guest_reap;

pub mod guest_locale;
pub mod layout_migration;
pub mod native_fallback;
pub mod native_guest;
pub mod rootfs_layout;
pub mod rendernode;
pub mod steam_session;
pub mod sysfs_quiet;

/// PRoot executable shipped in the APK `nativeLibraryDir`.
pub const PROOT_NAME: &str = "libproot.so";
/// PRoot loader shipped next to [`PROOT_NAME`].
pub const LOADER_NAME: &str = "libproot-loader.so";
/// Lines of guest stderr kept for status and failure reports.
pub const STDERR_TAIL_LINES: usize = 64;

/// Guest directory where the app's runtime dir (Wayland socket, rings) is bound.
pub const GUEST_RUNTIME_DIR: &str = "/run/lunet";
/// Subdirectory of the runtime dir bound at `/dev/shm`. Android has no `/dev/shm`; POSIX shared
/// memory (`shm_open`, Chromium/CEF's `mkostemp` there) needs a writable tmpfs-like directory.
/// The session creates it empty.
pub const SHM_DIR_NAME: &str = "shm";
/// PRoot extensions every guest gets (termux/proot, unmodified): `--link2symlink` turns hard
/// links, which the app sandbox denies (EACCES), into PRoot-managed symlinks (Xwayland's lock
/// file, package tools); `--sysvipc` emulates System V semaphores, shared memory and message
/// queues inside PRoot, because Android kernels ship without `CONFIG_SYSVIPC` (the Steam client's
/// tier0 needs semaphores across its processes).
pub const PROOT_COMPAT_FLAGS: [&str; 2] = ["--link2symlink", "--sysvipc"];
const GUEST_HOME: &str = "/root";
const GUEST_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
/// Default glibc tunables for Linux guests under PRoot on Android:
/// - `glibc.pthread.rseq=0`: skips per-thread `rseq(2)` registration (denied/ENOSYS on Android).
/// - `glibc.malloc.top_pad=16777216`: keeps 16 MiB top pad to slash `brk(2)` (`FILTER_SYSEXIT`
///   double-ptrace trap in PRoot) churn during Steam/CEF, FEX and Wine allocations.
///
/// Overridable via `ProotSpec::extra_env`.
pub const DEFAULT_GLIBC_TUNABLES: &str = "glibc.pthread.rseq=0:glibc.malloc.top_pad=16777216";

/// Env keys owned by this launcher in addition to [`RESERVED_ENV`].
pub const PROOT_RESERVED_ENV: [&str; 8] = [
    "PROOT_LOADER",
    "PROOT_TMP_DIR",
    "XDG_RUNTIME_DIR",
    "WAYLAND_DISPLAY",
    "PATH",
    "SDL_JOYSTICK_DISABLE_UDEV",
    "SYSTEMD_DEVICE_VERIFY_SYSFS",
    "LUNET_INPUT_RING",
];

/// Guest gamepad daemon; it starts first and runs the program as its child.
pub const EVDEVD_PATH: &str = "/usr/lib/lunet/lunet-evdevd";
/// The one gamepad shim, preloaded into every guest process.
pub const EVDEV_SHIM_PATH: &str = "/usr/lib/liblunet-evdev.so";
/// Clean-room userspace `/dev/ntsync` futex preload library for Wine 10/11+ on Linux < 6.14.
pub const NTSYNC_SHIM_PATH: &str = "/usr/lib/liblunet-ntsync.so";
/// Clean-room PRoot-free Native Guest VFS + seccomp SIGSYS preload library.
pub const VFS_SHIM_PATH: &str = "/usr/lib/liblunet-vfs.so";
/// NativeDirect already provides the interface functions through its VFS.
const INTERFACES_SHIM_NAME: &str = "liblunet-interfaces.so";
/// Guest `env`: sets [`EVDEV_SHIM_PATH`] as `LD_PRELOAD` inside the guest only. In PRoot's own
/// environment Android's linker would try to preload the guest path into `libproot.so`.
pub const GUEST_ENV_PATH: &str = "/usr/bin/env";
/// Input ring file name inside the runtime directory (guest `/run/lunet/input.ring`).
pub const INPUT_RING_NAME: &str = "input.ring";

/// Virtual gamepads: the binds of the host-side device tree (`/dev/input`, sysfs, `/run/udev`,
/// `/run/host`), produced by `lunet_input_ring::evdev_fs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputDevices {
    pub binds: Vec<Bind>,
}

/// Host path bound into the guest at `guest`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bind {
    pub host: String,
    pub guest: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProotSpec {
    pub paths: ContainerPaths,
    /// PRoot executable file name inside `nativeLibraryDir`, e.g. `libproot.so`.
    pub proot_name: String,
    /// PRoot loader file name inside `nativeLibraryDir`, e.g. `libproot-loader.so`.
    pub loader_name: String,
    /// Writable host directory PRoot uses for its own temporary files.
    pub tmp_dir: String,
    /// Host runtime directory holding the Wayland socket; bound at [`GUEST_RUNTIME_DIR`].
    pub runtime_dir: String,
    /// Wayland socket name inside the runtime directory.
    pub wayland_display: String,
    pub binds: Vec<Bind>,
    /// Guest argv; `program[0]` is an absolute guest path.
    pub program: Vec<String>,
    pub extra_env: Vec<(String, String)>,
    pub input: Option<InputDevices>,
    /// When true, `liblunet-rendernode.so` is prepended to the guest `LD_PRELOAD`
    /// chain (ahead of the evdev shim). Default off.
    pub rendernode_preload: bool,
    /// When true, `liblunet-ntsync.so` is included in the guest `LD_PRELOAD` chain so
    /// Wine 10/11+ gets shared-memory + futex `/dev/ntsync` acceleration on Linux < 6.14.
    pub ntsync_preload: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuestLaunchError {
    Contract(LaunchError),
    RelativePath(String),
    EmptyProgram,
}

impl From<LaunchError> for GuestLaunchError {
    fn from(e: LaunchError) -> Self {
        Self::Contract(e)
    }
}

fn join(base: &str, rel: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        rel.trim_start_matches('/')
    )
}

fn absolute(path: &str) -> Result<(), GuestLaunchError> {
    if path.starts_with('/') {
        Ok(())
    } else {
        Err(GuestLaunchError::RelativePath(path.to_string()))
    }
}

/// Both launchers apply device defaults, then explicit overrides, then the bound input devices.
/// A synthetic timezone file has one host path but each launcher exposes its own TZDIR.
fn configure_guest_env(
    spec: &ProotSpec,
    device: &guest_locale::DeviceLocale,
    env: &mut BTreeMap<String, String>,
    synthetic_zone_dir: &str,
) -> Result<Option<String>, GuestLaunchError> {
    env.insert("XDG_RUNTIME_DIR".into(), GUEST_RUNTIME_DIR.into());
    env.insert("WAYLAND_DISPLAY".into(), spec.wayland_display.clone());
    env.insert("HOME".into(), GUEST_HOME.into());
    env.insert("PATH".into(), GUEST_PATH.into());
    env.insert("GLIBC_TUNABLES".into(), DEFAULT_GLIBC_TUNABLES.into());
    let rootfs = guest_locale::HostRootfs::new(&spec.paths.guest_root);
    env.extend(guest_locale::guest_env(device, &rootfs));

    // Chromium needs an IANA name even when glibc can use the device's POSIX rule directly.
    let mut synthetic_localtime = None;
    if let Some(iana) = device.time_zone.as_deref().filter(|id| guest_locale::usable_iana_zone_id(id))
        && !guest_locale::RootfsLocaleData::has_zoneinfo(&rootfs, iana)
        && let Some(rule) = env.get("TZ")
        && let Ok(path) = guest_locale::write_synthetic_tzif2(std::path::Path::new(&spec.runtime_dir), iana, rule)
    {
        env.insert("TZ".into(), iana.to_owned());
        env.insert("TZDIR".into(), synthetic_zone_dir.to_owned());
        synthetic_localtime = Some(path.to_string_lossy().into_owned());
    }
    for (k, v) in &spec.extra_env {
        // Guest component pins own the Vulkan driver paths in both launch modes.
        let blocked = match k.as_str() {
            "VK_ICD_FILENAMES" | "VK_DRIVER_FILES" => false,
            key => RESERVED_ENV.contains(&key) || PROOT_RESERVED_ENV.contains(&key),
        };
        if blocked {
            return Err(LaunchError::ReservedEnvKey(k.clone()).into());
        }
        env.insert(k.clone(), v.clone());
    }
    // What the guest really gets (after `extra_env`), for the app's diagnostics; best effort.
    if let Some(lang) = env.get("LANG") {
        let _ = guest_locale::record_result(
            std::path::Path::new(&spec.runtime_dir),
            device.language_tag.as_deref(),
            lang,
        );
    }
    if spec.input.is_some() {
        // Explicit and authoritative; the `/run/host/container-manager` marker in the bound
        // tree covers children that clear their environment. SYSTEMD_DEVICE_VERIFY_SYSFS=0 lets
        // systemd v255+ libudev accept PRoot-bound virtual /sys/devices/virtual/input nodes that
        // live on Android app storage rather than kernel sysfs.
        env.insert("SDL_JOYSTICK_DISABLE_UDEV".into(), "1".into());
        env.insert("SYSTEMD_DEVICE_VERIFY_SYSFS".into(), "0".into());
        env.insert(
            "LUNET_INPUT_RING".into(),
            format!("{GUEST_RUNTIME_DIR}/{INPUT_RING_NAME}"),
        );
    }
    Ok(synthetic_localtime)
}

pub fn build(spec: &ProotSpec) -> Result<LaunchPlan, GuestLaunchError> {
    build_proot(spec, |path| {
        std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0)
    })
}

fn build_proot(
    spec: &ProotSpec,
    shipped: impl FnOnce(&str) -> bool,
) -> Result<LaunchPlan, GuestLaunchError> {
    for (field, value) in [
        ("guest_root", spec.paths.guest_root.as_str()),
        ("native_lib_dir", spec.paths.native_lib_dir.as_str()),
        ("proot_name", spec.proot_name.as_str()),
        ("loader_name", spec.loader_name.as_str()),
        ("tmp_dir", spec.tmp_dir.as_str()),
        ("runtime_dir", spec.runtime_dir.as_str()),
        ("wayland_display", spec.wayland_display.as_str()),
    ] {
        if value.trim().is_empty() {
            return Err(LaunchError::EmptyField(field).into());
        }
    }
    for path in [
        &spec.paths.guest_root,
        &spec.paths.native_lib_dir,
        &spec.tmp_dir,
        &spec.runtime_dir,
    ] {
        absolute(path)?;
    }
    let Some(entry) = spec.program.first() else {
        return Err(GuestLaunchError::EmptyProgram);
    };
    absolute(entry)?;

    let mut env = BTreeMap::new();
    env.insert(
        "PROOT_LOADER".into(),
        join(&spec.paths.native_lib_dir, &spec.loader_name),
    );
    env.insert("PROOT_TMP_DIR".into(), spec.tmp_dir.clone());
    // Opt into Lunet PRoot's seccomp fast-IPC & fstat bypass (Wayland/X11/Mojo/wineserver/
    // host-export socket I/O and link2symlink fstat skip ptrace traps). Overridable via extra_env.
    env.insert("PROOT_LUNET_FAST_IPC".into(), "1".into());
    let device = guest_locale::DeviceLocale::from_process_env();
    let synthetic_localtime = configure_guest_env(
        spec, &device, &mut env, guest_locale::GUEST_RUNTIME_ZONEINFO_DIR,
    )?;

    let mut argv = vec![
        join(&spec.paths.native_lib_dir, &spec.proot_name),
        "--kill-on-exit".into(),
        PROOT_COMPAT_FLAGS[0].into(),
        PROOT_COMPAT_FLAGS[1].into(),
        "-r".into(),
        spec.paths.guest_root.clone(),
        "-b".into(),
        "/dev".into(),
        "-b".into(),
        "/proc".into(),
        "-b".into(),
        "/sys".into(),
        "-b".into(),
        format!("{}:{GUEST_RUNTIME_DIR}", spec.runtime_dir),
        "-b".into(),
        format!("{}:/dev/shm", join(&spec.runtime_dir, SHM_DIR_NAME)),
    ];
    // Android 14+ SELinux denies readdir() on /sys/bus and /sys/class to untrusted_app, causing
    // libudev's udev_enumerate_scan_devices() to fail with EACCES every 3 s in Steam's
    // CSteamController thread even when /sys/bus/usb is bound. Shadow only whichever root returns
    // PermissionDenied; more-specific binds (/sys/class/input from evdev-fs, /sys/bus/usb from
    // quiet-usb) follow and win by longest guest path prefix.
    let sysfs_shadow_binds =
        sysfs_quiet::prepare_binds(std::path::Path::new(&spec.runtime_dir)).unwrap_or_default();
    for bind in &sysfs_shadow_binds {
        absolute(&bind.host)?;
        absolute(&bind.guest)?;
        argv.push("-b".into());
        argv.push(format!("{}:{}", bind.host, bind.guest));
    }
    // Android 14+ SELinux denies `/dev/full` to untrusted_app while `/dev/null` stays 0666.
    // `alsa-lib`'s `pcm_null` opens `/dev/full`; aliasing it to `/dev/null` fixes Wine/FMOD audio.
    if let Some(bind) = sysfs_quiet::prepare_dev_full_bind() {
        absolute(&bind.host)?;
        absolute(&bind.guest)?;
        argv.push("-b".into());
        argv.push(format!("{}:{}", bind.host, bind.guest));
    }
    // Bind the APK's glibc library only in PRoot. Use /usr/lib alongside the
    // other guest shims so a nested mount under /run/lunet isn't required.
    let host = join(&spec.paths.native_lib_dir, INTERFACES_SHIM_NAME);
    let interfaces = shipped(&host).then(|| Bind {
        host,
        guest: join("/usr/lib", INTERFACES_SHIM_NAME),
    });
    let input_binds = spec.input.iter().flat_map(|input| input.binds.iter());
    // An ordinary bind cannot substitute another file for a preloaded APK library.
    let binds = input_binds
        .chain(&spec.binds)
        .filter(|b| interfaces.as_ref().is_none_or(|shim| shim.guest != b.guest));
    for bind in binds.chain(&interfaces) {
        absolute(&bind.host)?;
        absolute(&bind.guest)?;
        argv.push("-b".into());
        argv.push(format!("{}:{}", bind.host, bind.guest));
    }
    if let Some(ref host_tzif) = synthetic_localtime
        && !spec.binds.iter().any(|b| b.guest == "/etc/localtime")
    {
        argv.push("-b".into());
        argv.push(format!("{host_tzif}:/etc/localtime"));
    }
    // Device fonts as the CJK fallback for guest fontconfig (Steam/CEF, Wine); host directories
    // that do not exist (non-Android hosts, devices without that partition) are skipped.
    for bind in guest_locale::android_font_binds(|dir| std::path::Path::new(dir).is_dir()) {
        argv.push("-b".into());
        argv.push(format!("{}:{}", bind.host, bind.guest));
    }
    argv.push("-w".into());
    argv.push(GUEST_HOME.into());
    let mut preloads = Vec::new();
    if spec.rendernode_preload {
        preloads.push(crate::rendernode::SHIM_GUEST_PATH);
    }
    if spec.ntsync_preload {
        preloads.push(NTSYNC_SHIM_PATH);
    }
    if spec.input.is_some() {
        preloads.push(EVDEV_SHIM_PATH);
    }
    if let Some(shim) = &interfaces {
        preloads.push(shim.guest.as_str());
    }
    if !preloads.is_empty() {
        argv.push(GUEST_ENV_PATH.into());
        argv.push(format!("LD_PRELOAD={}", preloads.join(":")));
        if spec.input.is_some() {
            argv.push(EVDEVD_PATH.into());
            argv.push("--".into());
        }
    }
    argv.extend(spec.program.iter().cloned());

    Ok(LaunchPlan {
        work_dir: spec.tmp_dir.clone(),
        env,
        argv,
        exec_only_env: BTreeMap::new(),
    })
}

/// Spawn the plan with exactly its environment (nothing inherited from the app process).
pub fn spawn(plan: &LaunchPlan) -> io::Result<Child> {
    command(plan)?.spawn()
}

/// App-side directories of one guest session, all absolute host paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionDirs {
    pub native_lib_dir: String,
    pub rootfs: String,
    pub runtime_dir: String,
    pub tmp_dir: String,
}

/// Assemble the standard session spec: the APK's PRoot pair, the rootfs, and the compositor's
/// Wayland socket in `runtime_dir` (formerly the `lunet_launcher run` probe's argument parsing).
pub fn session_spec(
    dirs: &SessionDirs,
    wayland_display: &str,
    program: Vec<String>,
    binds: Vec<Bind>,
    extra_env: Vec<(String, String)>,
    input: Option<InputDevices>,
) -> ProotSpec {
    ProotSpec {
        paths: ContainerPaths {
            guest_root: dirs.rootfs.clone(),
            native_lib_dir: dirs.native_lib_dir.clone(),
        },
        proot_name: PROOT_NAME.into(),
        loader_name: LOADER_NAME.into(),
        tmp_dir: dirs.tmp_dir.clone(),
        runtime_dir: dirs.runtime_dir.clone(),
        wayland_display: wayland_display.into(),
        binds,
        program,
        extra_env,
        input,
        rendernode_preload: false,
        ntsync_preload: false,
    }
}

/// How a guest process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestExit {
    /// Exit code 0 after a normal shutdown.
    Clean,
    /// Non-zero exit code, or `None` when a signal ended it.
    Failed { code: Option<i32> },
}

impl GuestExit {
    fn from_status(status: ExitStatus) -> Self {
        match status.code() {
            Some(0) => Self::Clean,
            Some(code) => Self::Failed { code: Some(code) },
            None => {
                #[cfg(unix)]
                {
                    use std::os::unix::process::ExitStatusExt;
                    Self::Failed {
                        code: status.signal().map(|sig| 128 + sig),
                    }
                }
                #[cfg(not(unix))]
                {
                    Self::Failed { code: None }
                }
            }
        }
    }

    /// Session failure for an exit the app did not ask for. 126/127 are the shell conventions
    /// for "not executable"/"not found", and 255 is PRoot's own setup failure.
    pub fn failure_kind(self) -> Option<FailureKind> {
        match self {
            Self::Clean => None,
            Self::Failed {
                code: Some(126 | 127 | 255),
            } => Some(FailureKind::ComponentsInvalid),
            Self::Failed { .. } => Some(FailureKind::SpawnFailed),
        }
    }
}

/// Minimum interval between `/proc` descendant scans during steady-state [`GuestProcess::poll`].
/// Scanning `/proc` every compositor tick (125+ Hz) burned ~60% of a big core on Android;
/// [`GuestProcess::stop`] always performs a fresh scan before sending TERM.
const TRACEE_SCAN_INTERVAL: Duration = Duration::from_secs(2);

/// A running guest: PRoot plus its tracees (`--kill-on-exit` ties their lifetime to PRoot).
pub struct GuestProcess {
    child: Child,
    suspended: bool,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    stderr_reader: Option<JoinHandle<()>>,
    // A weak reference keeps the pipe identity available while the reader is alive.
    // It must not keep a second read end open after the reader exits.
    #[cfg(any(target_os = "android", target_os = "linux"))]
    stderr_pipe: std::sync::Weak<std::fs::File>,
    exit: Option<GuestExit>,
    recorded_tracees: Vec<crate::guest_reap::TraceeId>,
    last_tracee_scan: Option<Instant>,
}

impl GuestProcess {
    /// Spawn the plan with exactly its environment; guest stderr goes to a bounded tail.
    pub fn spawn(plan: &LaunchPlan) -> io::Result<Self> {
        let mut command = command(plan)?;
        #[cfg(any(target_os = "android", target_os = "linux"))]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = command.spawn()?;
        let stderr_tail = Arc::new(Mutex::new(VecDeque::with_capacity(STDERR_TAIL_LINES)));
        #[cfg(any(target_os = "android", target_os = "linux"))]
        let mut stderr_pipe = std::sync::Weak::new();
        let stderr_reader = child.stderr.take().map(|stderr| {
            #[cfg(any(target_os = "android", target_os = "linux"))]
            let stderr = {
                let file = Arc::new(std::fs::File::from(std::os::fd::OwnedFd::from(stderr)));
                stderr_pipe = Arc::downgrade(&file);
                file
            };
            let tail = Arc::clone(&stderr_tail);
            std::thread::Builder::new()
                .name("lunet-guest-stderr".into())
                .spawn(move || {
                    #[cfg(any(target_os = "android", target_os = "linux"))]
                    let stderr = stderr.as_ref();
                    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                        if line.starts_with("lunet-pad-diag") {
                            eprintln!("{line}");
                        }
                        let mut tail = tail.lock().unwrap_or_else(PoisonError::into_inner);
                        if tail.len() == STDERR_TAIL_LINES {
                            tail.pop_front();
                        }
                        tail.push_back(line);
                    }
                })
        });
        let stderr_reader = match stderr_reader.transpose() {
            Ok(reader) => reader,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        Ok(Self {
            child,
            suspended: false,
            stderr_tail,
            stderr_reader,
            #[cfg(any(target_os = "android", target_os = "linux"))]
            stderr_pipe,
            exit: None,
            recorded_tracees: Vec::new(),
            last_tracee_scan: None,
        })
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn suspended(&self) -> bool {
        self.suspended
    }

    /// Signal only our own unreaped group leader and its process group. Never signal
    /// the Android service, the compositor or a recycled pid from a previous launch.
    #[cfg(any(target_os = "android", target_os = "linux"))]
    pub fn set_suspended(&mut self, value: bool) -> io::Result<()> {
        use rustix::process::{Pid, Signal, getpgid, kill_process_group};
        if self.suspended == value {
            return Ok(());
        }
        let group = Pid::from_child(&self.child);
        if self.exit.is_some() || self.child.id() <= 1 || getpgid(Some(group))? != group {
            return Err(io::Error::other("guest process group no longer owned"));
        }
        kill_process_group(group, if value { Signal::STOP } else { Signal::CONT })?;
        self.suspended = value;
        Ok(())
    }

    fn refresh_tracees(&mut self) {
        self.last_tracee_scan = Some(Instant::now());
        crate::guest_reap::merge_tracees(
            &mut self.recorded_tracees,
            &crate::guest_reap::scan_proc_descendants(self.child.id()),
        );
    }

    fn maybe_refresh_tracees(&mut self) {
        let due = self
            .last_tracee_scan
            .is_none_or(|t| t.elapsed() >= TRACEE_SCAN_INTERVAL);
        if due {
            self.refresh_tracees();
        }
    }

    fn term_recorded_tracees(&self) {
        for id in &self.recorded_tracees {
            crate::guest_reap::term_if_same_identity(id);
        }
    }

    /// Non-blocking: `Some` once the guest has exited.
    pub fn poll(&mut self) -> io::Result<Option<GuestExit>> {
        self.maybe_refresh_tracees();
        if self.exit.is_none() {
            self.exit = self.child.try_wait()?.map(GuestExit::from_status);
        }
        Ok(self.exit)
    }

    /// A lost device can leave a reparented Wine game recording thousands of
    /// commands per second. Stop this session's writers before waiting for EOF.
    #[cfg(any(target_os = "android", target_os = "linux"))]
    pub fn stop_after_device_loss(&mut self) -> io::Result<GuestExit> {
        use rustix::process::{Pid, Signal, getpgid, kill_process_group};
        if self.exit.is_none() {
            self.refresh_tracees();
            if let Some(pipe) = self.stderr_pipe.upgrade() {
                crate::guest_reap::term_stderr_writers(&pipe);
            }
            let group = Pid::from_child(&self.child);
            if self.child.id() > 1 && getpgid(Some(group)) == Ok(group) {
                // A process can redirect stderr. Cover the unreaped launch
                // group too, then use the normal TERM/wait/reap fallback.
                let _ = kill_process_group(group, Signal::TERM);
            }
        }
        self.stop()
    }

    /// TERM PRoot first so `--kill-on-exit` can run, wait with a timeout, TERM any
    /// recorded leftover guests (including init-orphans), then SIGKILL PRoot if needed.
    /// Never blocks forever on `wait()`: a hung PRoot must not pin `START_STOP`.
    pub fn stop(&mut self) -> io::Result<GuestExit> {
        #[cfg(any(target_os = "android", target_os = "linux"))]
        if self.exit.is_none() && self.suspended {
            // Even if the leader just died, continue the existing terminate/reap path.
            let _ = self.set_suspended(false);
        }
        self.refresh_tracees();
        if let Some(exit) = self.poll()? {
            self.term_recorded_tracees();
            if let Some(reader) = self.stderr_reader.take() {
                let _ = reader.join();
            }
            return Ok(exit);
        }
        crate::guest_reap::term_one_pid(self.child.id());
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            self.refresh_tracees();
            if self.poll()?.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        self.refresh_tracees();
        self.term_recorded_tracees();
        if self.poll()?.is_none() {
            match self.child.kill() {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::InvalidInput => {}
                Err(e) => return Err(e),
            }
            let kill_deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < kill_deadline {
                if self.poll()?.is_some() {
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
        self.term_recorded_tracees();
        let exit = if let Some(exit) = self.poll()? {
            exit
        } else {
            GuestExit::Failed { code: None }
        };
        self.exit = Some(exit);
        if let Some(reader) = self.stderr_reader.take() {
            let _ = reader.join();
        }
        Ok(exit)
    }

    /// The most recent guest stderr lines, oldest first.
    pub fn stderr_tail(&self) -> Vec<String> {
        self.stderr_tail
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    /// Shared handle to the bounded stderr tail, so a session can log it after `stop`.
    pub fn stderr_tail_shared(&self) -> Arc<Mutex<VecDeque<String>>> {
        Arc::clone(&self.stderr_tail)
    }
}

impl Drop for GuestProcess {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn command(plan: &LaunchPlan) -> io::Result<Command> {
    let Some((program, args)) = plan.argv.split_first() else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty argv"));
    };
    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .envs(&plan.env)
        .envs(&plan.exec_only_env)
        .current_dir(&plan.work_dir);
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "linux")]
    fn group_pause_does_not_stop_the_launcher_and_stop_thaws_first() {
        let mut plan = build(&spec()).unwrap();
        plan.argv = vec!["/bin/sleep".into(), "30".into()];
        plan.work_dir = "/".into();
        let mut guest = GuestProcess::spawn(&plan).unwrap();
        guest.set_suspended(true).unwrap();
        let stopped = || {
            std::fs::read_to_string(format!("/proc/{}/status", guest.id()))
                .unwrap()
                .lines()
                .any(|line| line.starts_with("State:\tT"))
        };
        for _ in 0..100 {
            if stopped() { break; }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(stopped());
        guest.set_suspended(false).unwrap();
        assert!(!guest.suspended());
        guest.set_suspended(true).unwrap();
        guest.stop().unwrap();
        assert!(!guest.suspended());
        assert!(guest.set_suspended(true).is_err());
    }

    fn spec() -> ProotSpec {
        ProotSpec {
            paths: ContainerPaths {
                guest_root: "/data/g/rootfs".into(),
                native_lib_dir: "/n/arm64".into(),
            },
            proot_name: "libproot.so".into(),
            loader_name: "libproot-loader.so".into(),
            tmp_dir: "/data/g/tmp".into(),
            runtime_dir: "/data/g/run".into(),
            wayland_display: "wayland-lunet".into(),
            binds: vec![Bind {
                host: "/sdcard/Games".into(),
                guest: "/mnt/games".into(),
            }],
            program: vec!["/usr/bin/true".into()],
            extra_env: vec![("MESA_VK_WSI_DEBUG".into(), "sw".into())],
            input: None,
            rendernode_preload: false,
            ntsync_preload: false,
        }
    }

    #[test]
    fn proot_and_loader_come_from_native_library_dir() {
        let plan = build(&spec()).expect("plan");
        assert_eq!(plan.argv[0], "/n/arm64/libproot.so");
        assert_eq!(plan.env["PROOT_LOADER"], "/n/arm64/libproot-loader.so");
        assert!(plan.exec_only_env.is_empty());
        assert!(!plan.env.contains_key("LD_PRELOAD"));
    }

    #[test]
    fn argv_enters_the_rootfs_with_binds_then_runs_the_program() {
        let plan = build(&spec()).expect("plan");
        let argv: Vec<&str> = plan.argv.iter().map(String::as_str).collect();
        assert_eq!(
            argv,
            vec![
                "/n/arm64/libproot.so",
                "--kill-on-exit",
                "--link2symlink",
                "--sysvipc",
                "-r",
                "/data/g/rootfs",
                "-b",
                "/dev",
                "-b",
                "/proc",
                "-b",
                "/sys",
                "-b",
                "/data/g/run:/run/lunet",
                "-b",
                "/data/g/run/shm:/dev/shm",
                "-b",
                "/sdcard/Games:/mnt/games",
                "-w",
                "/root",
                "/usr/bin/true",
            ]
        );
    }

    #[test]
    fn wayland_env_points_at_the_bound_runtime_dir() {
        let plan = build(&spec()).expect("plan");
        assert_eq!(plan.env["XDG_RUNTIME_DIR"], GUEST_RUNTIME_DIR);
        assert_eq!(plan.env["WAYLAND_DISPLAY"], "wayland-lunet");
        assert_eq!(plan.env["MESA_VK_WSI_DEBUG"], "sw");
        assert_eq!(plan.env["GLIBC_TUNABLES"], DEFAULT_GLIBC_TUNABLES);
        assert_eq!(plan.env["PROOT_LUNET_FAST_IPC"], "1");
        let mut custom = spec();
        custom
            .extra_env
            .push(("GLIBC_TUNABLES".into(), "glibc.malloc.top_pad=4194304".into()));
        custom
            .extra_env
            .push(("PROOT_LUNET_FAST_IPC".into(), "0".into()));
        let custom_plan = build(&custom).expect("custom plan");
        assert_eq!(
            custom_plan.env["GLIBC_TUNABLES"],
            "glibc.malloc.top_pad=4194304"
        );
        assert_eq!(custom_plan.env["PROOT_LUNET_FAST_IPC"], "0");
    }

    #[test]
    fn session_spec_uses_the_shipped_proot_pair() {
        let dirs = SessionDirs {
            native_lib_dir: "/n/arm64".into(),
            rootfs: "/data/g/rootfs".into(),
            runtime_dir: "/data/g/run".into(),
            tmp_dir: "/data/g/tmp".into(),
        };
        let s = session_spec(
            &dirs,
            "wayland-lunet",
            vec!["/usr/bin/true".into()],
            vec![],
            vec![],
            None,
        );
        let plan = build(&s).expect("plan");
        assert_eq!(plan.argv[0], "/n/arm64/libproot.so");
        assert_eq!(plan.env["PROOT_LOADER"], "/n/arm64/libproot-loader.so");
    }

    #[test]
    fn pad_diag_extra_env_reaches_the_guest_plan() {
        let mut spec = spec();
        spec.input = Some(InputDevices { binds: Vec::new() });
        spec.extra_env.push(("LUNET_PAD_DIAG".into(), "1".into()));
        let plan = build(&spec).expect("plan");
        assert_eq!(
            plan.env.get("LUNET_PAD_DIAG").map(String::as_str),
            Some("1")
        );
        assert_eq!(plan.env["LUNET_INPUT_RING"], "/run/lunet/input.ring");
    }

    #[test]
    fn input_devices_wrap_the_program_in_evdevd_with_the_shim_preloaded() {
        let mut s = spec();
        s.input = Some(InputDevices {
            binds: vec![Bind {
                host: "/data/g/run/evdev-fs/dev-input".into(),
                guest: "/dev/input".into(),
            }],
        });
        let plan = build(&s).expect("plan");
        // The host (PRoot) environment never carries the guest shim; the guest argv does.
        assert!(!plan.env.contains_key("LD_PRELOAD"));
        assert_eq!(plan.env["SDL_JOYSTICK_DISABLE_UDEV"], "1");
        assert_eq!(plan.env["SYSTEMD_DEVICE_VERIFY_SYSFS"], "0");
        assert_eq!(plan.env["LUNET_INPUT_RING"], "/run/lunet/input.ring");
        let argv: Vec<&str> = plan.argv.iter().map(String::as_str).collect();
        let bind = argv
            .iter()
            .position(|a| *a == "/data/g/run/evdev-fs/dev-input:/dev/input");
        let user = argv.iter().position(|a| *a == "/sdcard/Games:/mnt/games");
        assert!(bind.expect("input bind") < user.expect("user bind"));
        let preload = format!("LD_PRELOAD={EVDEV_SHIM_PATH}");
        assert_eq!(
            &argv[argv.len() - 5..],
            &[
                GUEST_ENV_PATH,
                preload.as_str(),
                EVDEVD_PATH,
                "--",
                "/usr/bin/true"
            ]
        );
        let mut s = spec();
        s.extra_env = vec![("SDL_JOYSTICK_DISABLE_UDEV".into(), "0".into())];
        assert!(matches!(build(&s), Err(GuestLaunchError::Contract(_))));
    }

    #[test]
    fn proot_interfaces_require_the_shipped_library_and_stay_in_the_guest() {
        let s = spec();
        let absent = build_proot(&s, |_| false).expect("old package");
        assert!(!absent.argv.iter().any(|arg| arg.contains("LD_PRELOAD")));
        assert!(
            !absent
                .argv
                .iter()
                .any(|arg| arg.contains("liblunet-interfaces"))
        );

        let plan = build_proot(&s, |path| path == "/n/arm64/liblunet-interfaces.so").unwrap();
        assert!(!plan.env.contains_key("LD_PRELOAD"));
        assert!(!plan.exec_only_env.contains_key("LD_PRELOAD"));
        assert!(plan.argv.windows(2).any(|args| {
            args == [
                "-b",
                "/n/arm64/liblunet-interfaces.so:/usr/lib/liblunet-interfaces.so",
            ]
        }));
        assert_eq!(
            &plan.argv[plan.argv.len() - 3..],
            &[
                GUEST_ENV_PATH,
                "LD_PRELOAD=/usr/lib/liblunet-interfaces.so",
                "/usr/bin/true"
            ]
        );
    }

    #[test]
    fn proot_interfaces_preserve_shim_order_and_cannot_be_shadowed() {
        let mut s = spec();
        s.rendernode_preload = true;
        s.ntsync_preload = true;
        s.input = Some(InputDevices { binds: vec![] });
        s.binds.push(Bind {
            host: "/data/another.so".into(),
            guest: "/usr/lib/liblunet-interfaces.so".into(),
        });
        let plan = build_proot(&s, |_| true).unwrap();
        assert!(!plan.argv.iter().any(|arg| arg.contains("another.so")));
        let preload = format!(
            "LD_PRELOAD={}:{NTSYNC_SHIM_PATH}:{EVDEV_SHIM_PATH}:/usr/lib/liblunet-interfaces.so",
            crate::rendernode::SHIM_GUEST_PATH
        );
        assert_eq!(
            &plan.argv[plan.argv.len() - 5..],
            &[
                GUEST_ENV_PATH,
                preload.as_str(),
                EVDEVD_PATH,
                "--",
                "/usr/bin/true"
            ]
        );
    }

    #[test]
    fn rendernode_preload_is_first_in_ld_preload_and_default_off() {
        let plan = build(&spec()).expect("plan");
        assert!(!plan.argv.iter().any(|a| a.contains("liblunet-rendernode.so")));
        assert!(!plan.env.contains_key("LD_PRELOAD"));

        let mut s = spec();
        s.rendernode_preload = true;
        let plan = build(&s).expect("plan");
        assert!(!plan.env.contains_key("LD_PRELOAD"));
        let preload = format!("LD_PRELOAD={}", crate::rendernode::SHIM_GUEST_PATH);
        assert_eq!(
            &plan.argv[plan.argv.len() - 3..],
            &[GUEST_ENV_PATH, preload.as_str(), "/usr/bin/true"]
        );

        let mut s = spec();
        s.rendernode_preload = true;
        s.input = Some(InputDevices { binds: vec![] });
        let plan = build(&s).expect("plan");
        let preload = format!(
            "LD_PRELOAD={}:{EVDEV_SHIM_PATH}",
            crate::rendernode::SHIM_GUEST_PATH
        );
        assert!(plan.argv.contains(&preload));
        assert!(plan.argv.contains(&EVDEVD_PATH.to_string()));
    }

    #[test]
    fn exit_codes_map_to_session_failures() {
        assert_eq!(GuestExit::Clean.failure_kind(), None);
        assert_eq!(
            GuestExit::Failed { code: Some(127) }.failure_kind(),
            Some(FailureKind::ComponentsInvalid)
        );
        assert_eq!(
            GuestExit::Failed { code: None }.failure_kind(),
            Some(FailureKind::SpawnFailed)
        );
    }

    #[test]
    fn reserved_env_and_relative_paths_are_rejected() {
        let mut s = spec();
        s.extra_env = vec![("PROOT_LOADER".into(), "/evil".into())];
        assert_eq!(
            build(&s),
            Err(GuestLaunchError::Contract(LaunchError::ReservedEnvKey(
                "PROOT_LOADER".into()
            )))
        );
        let mut s = spec();
        s.extra_env = vec![("LD_PRELOAD".into(), "/evil.so".into())];
        assert!(matches!(build(&s), Err(GuestLaunchError::Contract(_))));
        let mut s = spec();
        s.binds[0].guest = "mnt".into();
        assert_eq!(build(&s), Err(GuestLaunchError::RelativePath("mnt".into())));
        let mut s = spec();
        s.program.clear();
        assert_eq!(build(&s), Err(GuestLaunchError::EmptyProgram));
        let mut s = spec();
        s.wayland_display = " ".into();
        assert_eq!(
            build(&s),
            Err(GuestLaunchError::Contract(LaunchError::EmptyField(
                "wayland_display"
            )))
        );
    }
}
