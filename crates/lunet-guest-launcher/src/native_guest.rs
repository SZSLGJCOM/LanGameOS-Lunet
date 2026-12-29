//! PRoot-free Native Guest launcher (`GuestRuntimeMode::NativeDirect`).
//!
//! NativeDirect invokes the guest's own dynamic loader with the VFS shim preloaded.
//!
//! - In-process longest-prefix VFS path translation (`LUNET_VFS_ROOTFS` + `LUNET_VFS_BINDS`).
//! - In-guest symlink resolution and `AF_UNIX` socket path rewriting.
//! - Transparent child execution (`execve`/`execveat`/`posix_spawn`) through guest `ld.so`.
//! - Android `untrusted_app` seccomp `SIGSYS` handler preventing `exit 159` on blocked syscalls.
//!
//! Controlled by `LUNET_GUEST_RUNTIME=native|proot` (or `<runtime>/guest-runtime-mode`).
//! Defaults to `NativeDirect` whenever `liblunet-vfs.so` and the guest `ld.so` are available,
//! with explicit `proot` opt-out and automatic single-shot SIGSYS fallback to `Proot`.

use std::collections::BTreeMap;
use std::path::Path;

use lunet_pc_runtime::launcher::{LaunchError, LaunchPlan};

use crate::{
    Bind, EVDEV_SHIM_PATH, GUEST_RUNTIME_DIR, GuestLaunchError, NTSYNC_SHIM_PATH, ProotSpec,
    SHM_DIR_NAME, VFS_SHIM_PATH, absolute, configure_guest_env, guest_locale, sysfs_quiet,
};

/// Environment variable selecting the Linux guest execution runtime (`proot` or `native`).
pub const GUEST_RUNTIME_ENV: &str = "LUNET_GUEST_RUNTIME";

/// Guest execution runtime mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GuestRuntimeMode {
    /// Traditional PRoot ptrace virtualization (maximum compatibility fallback).
    #[default]
    Proot,
    /// Direct `ld-linux-aarch64.so.1` execution with in-process `liblunet-vfs.so` (zero ptrace).
    NativeDirect,
}

impl GuestRuntimeMode {
    /// Parse an explicit `LUNET_GUEST_RUNTIME` value, returning `None` when unset or unrecognized.
    pub fn parse_explicit(raw: Option<&str>) -> Option<Self> {
        match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("native" | "direct" | "noprooot" | "no-proot" | "noproto" | "vfs") => {
                Some(Self::NativeDirect)
            }
            Some("proot" | "ptrace" | "legacy") => Some(Self::Proot),
            _ => None,
        }
    }

    /// Parse `LUNET_GUEST_RUNTIME` (`native`/`direct`/`noprooot`/`no-proot` -> `NativeDirect`,
    /// everything else -> `Proot`).
    pub fn parse(raw: Option<&str>) -> Self {
        Self::parse_explicit(raw).unwrap_or(Self::Proot)
    }

    /// Resolve mode from extra_env first, then current process environment.
    pub fn from_env<'a>(extra_env: impl IntoIterator<Item = &'a (String, String)>) -> Self {
        Self::explicit_from_env(extra_env).unwrap_or(Self::Proot)
    }

    /// Resolve an explicit override from `extra_env` first, then current process environment.
    pub fn explicit_from_env<'a>(
        extra_env: impl IntoIterator<Item = &'a (String, String)>,
    ) -> Option<Self> {
        extra_env
            .into_iter()
            .filter(|(key, _)| key == GUEST_RUNTIME_ENV)
            .last()
            .and_then(|(_, value)| Self::parse_explicit(Some(value)))
            .or_else(|| Self::parse_explicit(std::env::var(GUEST_RUNTIME_ENV).ok().as_deref()))
    }

    /// Resolve the active runtime mode with `NativeDirect` as the default when zero-PRoot assets
    /// (`liblunet-vfs.so` + guest `ld.so`) are available, while honoring explicit overrides in
    /// `extra_env`, process environment, or `<runtime>/guest-runtime-mode`.
    pub fn resolve_with_default<'a>(
        extra_env: impl IntoIterator<Item = &'a (String, String)>,
        runtime_mode_file: Option<&str>,
        native_available: bool,
    ) -> Self {
        if let Some(explicit) = Self::explicit_from_env(extra_env) {
            return explicit;
        }
        if let Some(explicit) = Self::parse_explicit(runtime_mode_file) {
            return explicit;
        }
        if native_available {
            Self::NativeDirect
        } else {
            Self::Proot
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Proot => "proot",
            Self::NativeDirect => "native",
        }
    }
}

/// Locate the guest dynamic linker inside `rootfs`.
pub fn find_guest_ldso(rootfs: &Path) -> Option<String> {
    for rel in [
        "lib/ld-linux-aarch64.so.1",
        "usr/lib/aarch64-linux-gnu/ld-linux-aarch64.so.1",
        "usr/lib/ld-linux-aarch64.so.1",
    ] {
        let cand = rootfs.join(rel);
        if cand.is_file() {
            return Some(cand.to_string_lossy().into_owned());
        }
    }
    None
}

/// Resolve a guest path to a host path using the bind table (longest guest prefix wins) or rootfs.
pub fn resolve_guest_to_host(rootfs: &str, binds: &[Bind], guest_path: &str) -> String {
    let norm = guest_path.trim_end_matches('/');
    let norm = if norm.is_empty() { "/" } else { norm };
    let mut best: Option<&Bind> = None;
    for b in binds {
        let g = b.guest.trim_end_matches('/');
        let g = if g.is_empty() { "/" } else { g };
        let matches = if g == "/" {
            norm.starts_with('/')
        } else {
            norm == g || (norm.starts_with(g) && norm.as_bytes().get(g.len()) == Some(&b'/'))
        };
        if matches && best.is_none_or(|prev| g.len() > prev.guest.trim_end_matches('/').len()) {
            best = Some(b);
        }
    }
    if let Some(b) = best {
        let g = b.guest.trim_end_matches('/');
        let rest = &norm[g.len()..];
        let h = b.host.trim_end_matches('/');
        return format!("{h}{rest}");
    }
    let root = rootfs.trim_end_matches('/');
    if norm == "/" {
        root.to_owned()
    } else {
        format!("{root}{norm}")
    }
}

/// Encode binds as semicolon-separated `host=guest` entries for `LUNET_VFS_BINDS`.
pub fn encode_vfs_binds(binds: &[Bind]) -> String {
    binds
        .iter()
        .map(|b| format!("{}={}", b.host, b.guest))
        .collect::<Vec<_>>()
        .join(";")
}

fn join_path(base: &str, rel: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches(['/', '\\']),
        rel.trim_start_matches('/')
    )
}

fn absolute_host(path: &str) -> Result<(), GuestLaunchError> {
    if path.starts_with('/') || (cfg!(windows) && Path::new(path).is_absolute()) {
        Ok(())
    } else {
        Err(GuestLaunchError::RelativePath(path.to_string()))
    }
}

/// Read a `#!` shebang from `host_entry` if it is a script rather than an ELF binary.
fn read_host_shebang(host_entry: &str) -> Option<(String, Option<String>)> {
    use std::io::{BufRead, BufReader, Read};

    let mut file = std::fs::File::open(host_entry).ok()?;
    let mut magic = [0; 2];
    file.read_exact(&mut magic).ok()?;
    if &magic != b"#!" {
        return None;
    }
    let mut line = String::new();
    BufReader::new(file).read_line(&mut line).ok()?;
    let mut parts = line.trim().splitn(2, [' ', '\t']);
    let interp = parts.next()?.trim();
    if !interp.starts_with('/') {
        return None;
    }
    let optarg = parts
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Some((interp.to_owned(), optarg))
}

const GUEST_LIBRARY_DIRS: &[&str] = &[
    "/usr/lib/aarch64-linux-gnu",
    "/lib/aarch64-linux-gnu",
    "/usr/lib",
    "/lib",
    "/usr/lib/pulseaudio",
    "/usr/lib/aarch64-linux-gnu/pulseaudio",
    "/usr/lib/pipewire-0.3",
    "/usr/lib/wireplumber-0.5",
];

/// A dynamically linked Linux sidecar needs the same loader as the guest, but
/// receives real host paths and must not inherit the guest's path translation.
pub fn glibc_sidecar(
    binary: &str,
    rootfs: &str,
    ldso: &str,
    exec_helper: Option<&str>,
) -> std::process::Command {
    let mut cmd = std::process::Command::new(exec_helper.unwrap_or(ldso));
    if exec_helper.is_some() {
        cmd.arg(ldso);
    }
    let libraries = GUEST_LIBRARY_DIRS
        .iter()
        .map(|dir| join_path(rootfs, dir))
        .collect::<Vec<_>>()
        .join(":");
    cmd.env_remove("LD_PRELOAD")
        .env_remove("LD_LIBRARY_PATH")
        .args(["--inhibit-cache", "--library-path", &libraries, binary]);
    cmd
}

/// Build a PRoot-free `LaunchPlan` running the guest directly through `ld-linux-aarch64.so.1`
/// with `liblunet-vfs.so` preloaded.
///
/// When `host_exec_helper` is supplied (e.g. `<nativeLibraryDir>/liblunet-native-exec.so` on
/// Android 10+ where SELinux `app_data_file:file execute_no_trans` blocks direct `execve()` on
/// `rootfs/lib/ld-linux-aarch64.so.1`), `argv[0]` runs the `apk_data_file` helper with
/// `host_ldso` at `argv[1]`, and `LUNET_VFS_EXEC_HELPER` propagates it to all child `execve`s.
pub fn build_native(
    spec: &ProotSpec,
    host_ldso: &str,
    host_vfs_shim: &str,
    host_exec_helper: Option<&str>,
) -> Result<LaunchPlan, GuestLaunchError> {
    let device = guest_locale::DeviceLocale::from_process_env();
    build_native_with_device(spec, host_ldso, host_vfs_shim, host_exec_helper, &device)
}

fn build_native_with_device(
    spec: &ProotSpec,
    host_ldso: &str,
    host_vfs_shim: &str,
    host_exec_helper: Option<&str>,
    device: &guest_locale::DeviceLocale,
) -> Result<LaunchPlan, GuestLaunchError> {
    for (field, value) in [
        ("guest_root", spec.paths.guest_root.as_str()),
        ("native_lib_dir", spec.paths.native_lib_dir.as_str()),
        ("tmp_dir", spec.tmp_dir.as_str()),
        ("runtime_dir", spec.runtime_dir.as_str()),
        ("wayland_display", spec.wayland_display.as_str()),
        ("host_ldso", host_ldso),
        ("host_vfs_shim", host_vfs_shim),
    ] {
        if value.trim().is_empty() {
            return Err(LaunchError::EmptyField(field).into());
        }
    }
    if let Some(helper) = host_exec_helper {
        if helper.trim().is_empty() {
            return Err(LaunchError::EmptyField("host_exec_helper").into());
        }
        absolute_host(helper)?;
    }
    for path in [
        spec.paths.guest_root.as_str(),
        spec.paths.native_lib_dir.as_str(),
        spec.tmp_dir.as_str(),
        spec.runtime_dir.as_str(),
        host_ldso,
        host_vfs_shim,
    ] {
        absolute_host(path)?;
    }
    let Some(entry) = spec.program.first() else {
        return Err(GuestLaunchError::EmptyProgram);
    };
    absolute(entry)?;

    let mut env = BTreeMap::new();
    // Skip Wine's static preloader, which bypasses the VFS shim.
    env.insert("WINELOADERNOEXEC".into(), "1".into());
    // Android may deny rseq(2). Native Wine and Steam can use glibc's normal heap padding.
    env.insert("GLIBC_TUNABLES".into(), "glibc.pthread.rseq=0".into());
    let synthetic_localtime = configure_guest_env(
        spec, device, &mut env, &join_path(&spec.runtime_dir, guest_locale::RUNTIME_ZONEINFO_DIR),
    )?;

    // glibc opens zoneinfo with internal syscalls, so native launches need a host path.
    if !env.contains_key("TZDIR") {
        let host_zoneinfo = join_path(&spec.paths.guest_root, "usr/share/zoneinfo");
        if Path::new(&host_zoneinfo).is_dir() {
            env.insert("TZDIR".into(), host_zoneinfo);
        }
    }

    if let Some(lang) = env.get("LANG")
        && !matches!(lang.as_str(), "C" | "POSIX" | "C.UTF-8" | "C.utf8")
    {
        let host_rootfs_locale_dir = join_path(&spec.paths.guest_root, "usr/lib/locale");
        let host_runtime_locale_dir = join_path(&spec.runtime_dir, "locale");
        let rootfs_locale_path = Path::new(&host_rootfs_locale_dir);
        let already_unpacked = guest_locale::normalized_locale_dir(lang)
            .is_some_and(|norm| rootfs_locale_path.join(norm).join("LC_CTYPE").is_file())
            || rootfs_locale_path.join(lang).join("LC_CTYPE").is_file();
        if !already_unpacked && Path::new(&spec.runtime_dir).is_dir() {
            let archive_path = rootfs_locale_path.join("locale-archive");
            if archive_path.is_file() {
                let _ = guest_locale::extract_archive_locale(
                    &archive_path,
                    lang,
                    Path::new(&host_runtime_locale_dir),
                );
            }
        }
        if !env.contains_key("LOCPATH") {
            env.insert(
                "LOCPATH".into(),
                format!("{host_runtime_locale_dir}:{host_rootfs_locale_dir}"),
            );
        }
    }

    if !env.contains_key("GCONV_PATH") {
        for rel in ["usr/lib/gconv", "usr/lib/aarch64-linux-gnu/gconv"] {
            let host_gconv = join_path(&spec.paths.guest_root, rel);
            if Path::new(&host_gconv).is_dir() {
                env.insert("GCONV_PATH".into(), host_gconv);
                break;
            }
        }
    }

    // Assemble complete bind table matching PRoot's exact guest namespace.
    let mut all_binds: Vec<Bind> = vec![
        Bind {
            host: "/dev".into(),
            guest: "/dev".into(),
        },
        Bind {
            host: "/proc".into(),
            guest: "/proc".into(),
        },
        Bind {
            host: "/sys".into(),
            guest: "/sys".into(),
        },
        Bind {
            host: spec.runtime_dir.clone(),
            guest: GUEST_RUNTIME_DIR.into(),
        },
        Bind {
            host: spec.tmp_dir.clone(),
            guest: "/tmp".into(),
        },
        Bind {
            host: join_path(&spec.runtime_dir, SHM_DIR_NAME),
            guest: "/dev/shm".into(),
        },
        Bind {
            host: host_vfs_shim.to_owned(),
            guest: VFS_SHIM_PATH.into(),
        },
    ];
    for b in sysfs_quiet::prepare_binds(Path::new(&spec.runtime_dir)).unwrap_or_default() {
        all_binds.push(b);
    }
    if let Some(b) = sysfs_quiet::prepare_dev_full_bind() {
        all_binds.push(b);
    }
    if let Some(input) = &spec.input {
        all_binds.extend(input.binds.iter().cloned());
    }
    all_binds.extend(spec.binds.iter().cloned());
    if let Some(ref host_tzif) = synthetic_localtime
        && !all_binds.iter().any(|b| b.guest == "/etc/localtime")
    {
        all_binds.push(Bind {
            host: host_tzif.clone(),
            guest: "/etc/localtime".into(),
        });
    }
    // Native mode runs with LD_PRELOAD=liblunet-vfs.so:liblunet-evdev.so. The static musl
    // lunet-lsof binary bypasses LD_PRELOAD (and thus liblunet-evdev.so's pidfd_getfd fallback
    // for /proc/self/net/tcp); bind the dynamic bash recovery script over /usr/local/bin/lsof
    // when present so lsof runs dynamically through guest bash + ld.so.
    let host_lsof_bash = join_path(&spec.paths.guest_root, "usr/local/bin/lsof.bash");
    if Path::new(&host_lsof_bash).is_file()
        && !all_binds.iter().any(|b| b.guest == "/usr/local/bin/lsof")
    {
        all_binds.push(Bind {
            host: host_lsof_bash,
            guest: "/usr/local/bin/lsof".into(),
        });
    }
    let font_binds = guest_locale::android_font_binds(|dir| Path::new(dir).is_dir());
    ensure_font_bind_mountpoints(Path::new(&spec.paths.guest_root), &font_binds);
    all_binds.extend(font_binds);

    env.insert("LUNET_VFS_ROOTFS".into(), spec.paths.guest_root.clone());
    env.insert("LUNET_VFS_BINDS".into(), encode_vfs_binds(&all_binds));
    env.insert("LUNET_VFS_LDSO".into(), host_ldso.to_owned());
    if let Some(helper) = host_exec_helper {
        env.insert("LUNET_VFS_EXEC_HELPER".into(), helper.to_owned());
    }
    env.insert("LUNET_VFS_SELF_EXE".into(), entry.clone());

    // Preload chain: virtual-device shims (`rendernode`, `ntsync`, `evdev`) MUST precede
    // `liblunet-vfs.so` so they intercept guest paths (`/dev/dri/renderD128`, `/dev/ntsync`,
    // `/dev/input/event64..71`) before `liblunet-vfs.so` rewrites them to host paths; every
    // other path forwards via `RTLD_NEXT` into `liblunet-vfs.so` -> glibc.
    let mut preloads = Vec::new();
    if spec.rendernode_preload {
        preloads.push(resolve_guest_to_host(
            &spec.paths.guest_root,
            &all_binds,
            crate::rendernode::SHIM_GUEST_PATH,
        ));
    }
    if spec.ntsync_preload {
        preloads.push(resolve_guest_to_host(
            &spec.paths.guest_root,
            &all_binds,
            NTSYNC_SHIM_PATH,
        ));
    }
    if spec.input.is_some() {
        preloads.push(resolve_guest_to_host(
            &spec.paths.guest_root,
            &all_binds,
            EVDEV_SHIM_PATH,
        ));
    }
    preloads.push(host_vfs_shim.to_owned());
    env.insert("LD_PRELOAD".into(), preloads.join(":"));

    let host_lib_path = GUEST_LIBRARY_DIRS
        .iter()
        .map(|d| resolve_guest_to_host(&spec.paths.guest_root, &all_binds, d))
        .collect::<Vec<_>>()
        .join(":");

    // Launch the dynamic guest entry directly through guest ld.so (static musl lunet-evdevd
    // cannot be invoked via glibc ld.so and bypasses LD_PRELOAD VFS translation). If the
    // entry is a `#!` script (e.g. lunet-steam or WINE_SHIM), unwrap its interpreter so
    // glibc ld.so loads the ELF interpreter and passes the guest script path as argv[1].
    let host_entry = resolve_guest_to_host(&spec.paths.guest_root, &all_binds, entry);
    let mut argv = Vec::with_capacity(spec.program.len() + 8);
    if let Some(helper) = host_exec_helper {
        argv.push(helper.to_owned());
    }
    argv.push(host_ldso.to_owned());
    argv.push("--library-path".into());
    argv.push(host_lib_path);
    if let Some((interp, optarg)) = read_host_shebang(&host_entry) {
        let host_interp = resolve_guest_to_host(&spec.paths.guest_root, &all_binds, &interp);
        env.insert("LUNET_VFS_SELF_EXE".into(), interp.clone());
        argv.push("--argv0".into());
        argv.push(interp);
        argv.push(host_interp);
        if let Some(arg) = optarg {
            argv.push(arg);
        }
        argv.push(entry.clone());
    } else {
        argv.push("--argv0".into());
        argv.push(entry.clone());
        argv.push(host_entry);
    }
    argv.extend(spec.program.iter().skip(1).cloned());

    Ok(LaunchPlan {
        work_dir: spec.tmp_dir.clone(),
        env,
        argv,
        exec_only_env: BTreeMap::new(),
    })
}

/// Ensure mount-point stub directories for Android font binds exist inside the guest rootfs.
///
/// Under `liblunet-vfs.so` (NativeDirect), `fontconfig` walks `readdir("/usr/share/fonts")` on
/// the host rootfs tree before opening subdirectories; unlike PRoot, absent mount-point stubs
/// are invisible to `readdir`, leaving CJK/system fonts undiscovered (`□□` tofu glyphs in Steam).
/// Only runs when `guest_root` already exists on disk so pure unit tests with mock paths never
/// touch the filesystem.
fn ensure_font_bind_mountpoints(guest_root: &Path, binds: &[Bind]) {
    if !guest_root.is_dir() {
        return;
    }
    for bind in binds {
        let rel = bind.guest.trim_start_matches('/');
        if rel.is_empty() {
            continue;
        }
        let target = guest_root.join(rel);
        if !target.exists() {
            let _ = std::fs::create_dir_all(&target);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ContainerPaths, InputDevices};

    fn sample_spec() -> ProotSpec {
        ProotSpec {
            paths: ContainerPaths {
                guest_root: "/data/app/rootfs".into(),
                native_lib_dir: "/data/app/lib/arm64".into(),
            },
            proot_name: "libproot.so".into(),
            loader_name: "libproot-loader.so".into(),
            tmp_dir: "/data/app/tmp".into(),
            runtime_dir: "/data/app/run".into(),
            wayland_display: "wayland-lunet".into(),
            binds: vec![Bind {
                host: "/data/app/lib/arm64/liblunet-ntsync.so".into(),
                guest: NTSYNC_SHIM_PATH.into(),
            }],
            program: vec!["/usr/bin/vkcube".into(), "--wsi".into(), "wayland".into()],
            extra_env: vec![],
            input: Some(InputDevices { binds: vec![] }),
            rendernode_preload: false,
            ntsync_preload: true,
        }
    }

    #[test]
    fn mode_parsing_defaults_to_proot_and_accepts_native() {
        assert_eq!(GuestRuntimeMode::parse(None), GuestRuntimeMode::Proot);
        assert_eq!(GuestRuntimeMode::parse(Some("")), GuestRuntimeMode::Proot);
        assert_eq!(GuestRuntimeMode::parse(Some("proot")), GuestRuntimeMode::Proot);
        assert_eq!(GuestRuntimeMode::parse(Some("native")), GuestRuntimeMode::NativeDirect);
        assert_eq!(GuestRuntimeMode::parse(Some("DIRECT")), GuestRuntimeMode::NativeDirect);

        // resolve_with_default prefers NativeDirect when assets exist, while respecting explicit overrides.
        let empty: Vec<(String, String)> = vec![];
        assert_eq!(
            GuestRuntimeMode::resolve_with_default(&empty, None, true),
            GuestRuntimeMode::NativeDirect
        );
        assert_eq!(
            GuestRuntimeMode::resolve_with_default(&empty, None, false),
            GuestRuntimeMode::Proot
        );
        assert_eq!(
            GuestRuntimeMode::resolve_with_default(&empty, Some("proot\n"), true),
            GuestRuntimeMode::Proot
        );
        let force_proot = vec![(GUEST_RUNTIME_ENV.to_owned(), "proot".to_owned())];
        assert_eq!(
            GuestRuntimeMode::resolve_with_default(&force_proot, Some("native"), true),
            GuestRuntimeMode::Proot
        );
    }

    #[test]
    fn resolve_guest_to_host_prefers_longest_prefix_bind() {
        let binds = vec![
            Bind { host: "/h/run".into(), guest: "/run/lunet".into() },
            Bind { host: "/h/override".into(), guest: "/run/lunet/sub".into() },
        ];
        assert_eq!(
            resolve_guest_to_host("/h/root", &binds, "/run/lunet/sub/file"),
            "/h/override/file"
        );
        assert_eq!(
            resolve_guest_to_host("/h/root", &binds, "/run/lunet/other"),
            "/h/run/other"
        );
        assert_eq!(
            resolve_guest_to_host("/h/root", &binds, "/usr/bin/sh"),
            "/h/root/usr/bin/sh"
        );
    }

    #[test]
    fn glibc_sidecar_uses_the_guest_loader_and_host_paths_without_vfs() {
        let binary = "/apk/liblunet-evdevd.so";
        let loader = "/guest root/lib/ld-linux-aarch64.so.1";
        for helper in [None, Some("/apk/liblunet-native-exec.so")] {
            let command = glibc_sidecar(binary, "/guest root/", loader, helper);
            assert_eq!(command.get_program(), helper.unwrap_or(loader));
            let mut args = command.get_args();
            if helper.is_some() {
                assert_eq!(args.next().unwrap(), loader);
            }
            assert_eq!(args.next().unwrap(), "--inhibit-cache");
            assert_eq!(args.next().unwrap(), "--library-path");
            let libs = args.next().unwrap().to_str().unwrap();
            assert!(libs.split(':').any(|s| s == "/guest root/usr/lib/aarch64-linux-gnu"));
            assert!(libs.split(':').all(|s| s.starts_with("/guest root/")));
            assert_eq!(args.next().unwrap(), binary);
            assert!(args.next().is_none());
            assert!(command.get_envs().any(|(k, v)| k == "LD_PRELOAD" && v.is_none()));
        }
    }

    #[test]
    fn build_native_launches_guest_ldso_with_vfs_and_ntsync_preloads() {
        let spec = sample_spec();
        let plan = build_native(
            &spec,
            "/data/app/rootfs/lib/ld-linux-aarch64.so.1",
            "/data/app/lib/arm64/liblunet-vfs.so",
            None,
        )
        .expect("native plan");
        assert_eq!(plan.argv[0], "/data/app/rootfs/lib/ld-linux-aarch64.so.1");
        assert_eq!(plan.argv[1], "--library-path");
        assert_eq!(plan.env.get("LUNET_VFS_ROOTFS").map(String::as_str), Some("/data/app/rootfs"));
        assert_eq!(plan.env.get("LUNET_VFS_SELF_EXE").map(String::as_str), Some("/usr/bin/vkcube"));
        assert_eq!(plan.env.get("WINELOADERNOEXEC").map(String::as_str), Some("1"));
        assert_eq!(plan.env["GLIBC_TUNABLES"], "glibc.pthread.rseq=0");
        assert!(!plan.env.contains_key("LUNET_VFS_EXEC_HELPER"));
        let preload = plan.env.get("LD_PRELOAD").expect("LD_PRELOAD");
        assert!(preload.ends_with(":/data/app/lib/arm64/liblunet-vfs.so"));
        assert!(preload.contains("/data/app/lib/arm64/liblunet-ntsync.so:"));
        let ntsync_pos = preload.find("liblunet-ntsync.so").unwrap();
        let evdev_pos = preload.find("liblunet-evdev.so").unwrap();
        let vfs_pos = preload.find("liblunet-vfs.so").unwrap();
        assert!(ntsync_pos < vfs_pos && evdev_pos < vfs_pos);
        assert!(!plan.argv.iter().any(|a| a.contains("libproot.so")));

        let helper_plan = build_native(
            &spec,
            "/data/app/rootfs/lib/ld-linux-aarch64.so.1",
            "/data/app/lib/arm64/liblunet-vfs.so",
            Some("/data/app/lib/arm64/liblunet-native-exec.so"),
        )
        .expect("native plan with exec helper");
        assert_eq!(helper_plan.argv[0], "/data/app/lib/arm64/liblunet-native-exec.so");
        assert_eq!(helper_plan.argv[1], "/data/app/rootfs/lib/ld-linux-aarch64.so.1");
        assert_eq!(helper_plan.argv[2], "--library-path");
        assert_eq!(
            helper_plan.env.get("LUNET_VFS_EXEC_HELPER").map(String::as_str),
            Some("/data/app/lib/arm64/liblunet-native-exec.so")
        );
    }

    #[test]
    fn read_host_shebang_parses_interpreter_and_optional_arg() {
        let dir = std::env::temp_dir().join(format!("lunet-native-shebang-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script1 = dir.join("with-arg.sh");
        let script2 = dir.join("plain.sh");
        let elf = dir.join("elf.bin");
        std::fs::write(&script1, b"#!/bin/bash\t-e\r\n\xff\n").unwrap();
        std::fs::write(&script2, "#!/bin/sh\necho hi\n").unwrap();
        std::fs::write(&elf, b"\x7fELF\x02\x01\x01\x00").unwrap();

        assert_eq!(
            read_host_shebang(&script1.to_string_lossy()),
            Some(("/bin/bash".into(), Some("-e".into())))
        );
        assert_eq!(
            read_host_shebang(&script2.to_string_lossy()),
            Some(("/bin/sh".into(), None))
        );
        assert_eq!(read_host_shebang(&elf.to_string_lossy()), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp_host_spec(tag: &str) -> (std::path::PathBuf, ProotSpec) {
        let root = std::env::temp_dir().join(format!(
            "lunet-native-guest-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let rootfs = root.join("rootfs");
        let run = root.join("run");
        let tmp = root.join("tmp");
        let lib = root.join("lib");
        std::fs::create_dir_all(&rootfs).unwrap();
        std::fs::create_dir_all(&run).unwrap();
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::create_dir_all(&lib).unwrap();
        let norm = |p: &Path| p.to_string_lossy().replace('\\', "/");
        let spec = ProotSpec {
            paths: ContainerPaths {
                guest_root: norm(&rootfs),
                native_lib_dir: norm(&lib),
            },
            proot_name: "libproot.so".into(),
            loader_name: "libproot-loader.so".into(),
            tmp_dir: norm(&tmp),
            runtime_dir: norm(&run),
            wayland_display: "wayland-lunet".into(),
            binds: vec![],
            program: vec!["/usr/bin/vkcube".into()],
            extra_env: vec![],
            input: Some(InputDevices { binds: vec![] }),
            rendernode_preload: false,
            ntsync_preload: false,
        };
        (root, spec)
    }

    #[test]
    fn build_native_extracts_locale_sets_locpath_gconv_records_result_and_binds_lsof_bash() {
        let (root, spec) = temp_host_spec("locale-gconv-lsof");
        let rootfs = root.join("rootfs");
        let run = root.join("run");
        let archive = rootfs.join("usr/lib/locale/locale-archive");
        guest_locale::write_synthetic_archive_for_test(
            &archive,
            &[(
                "zh_CN.utf8",
                &[
                    (0, b"zh-ctype"),
                    (5, b"zh-sys-messages"),
                    (12, b"zh-ident"),
                ],
            )],
        );
        std::fs::create_dir_all(rootfs.join("usr/lib/gconv")).unwrap();
        let lsof_bash = rootfs.join("usr/local/bin/lsof.bash");
        std::fs::create_dir_all(lsof_bash.parent().unwrap()).unwrap();
        std::fs::write(&lsof_bash, "#!/bin/bash\nexit 0\n").unwrap();

        let device = guest_locale::DeviceLocale {
            language_tag: Some("zh-Hans-CN".into()),
            time_zone: Some("Asia/Shanghai".into()),
            utc_offset_secs: Some(8 * 3600),
            posix_rule: None,
        };
        let ldso = join_path(&spec.paths.guest_root, "lib/ld-linux-aarch64.so.1");
        let vfs = join_path(&spec.paths.native_lib_dir, "liblunet-vfs.so");
        let plan = build_native_with_device(&spec, &ldso, &vfs, None, &device).expect("plan");

        assert_eq!(plan.env.get("LANG").map(String::as_str), Some("zh_CN.UTF-8"));
        let expected_locpath = format!(
            "{}:{}",
            join_path(&spec.runtime_dir, "locale"),
            join_path(&spec.paths.guest_root, "usr/lib/locale"),
        );
        assert_eq!(
            plan.env.get("LOCPATH").map(String::as_str),
            Some(expected_locpath.as_str())
        );
        assert_eq!(
            std::fs::read(run.join("locale/zh_CN.utf8/LC_CTYPE")).unwrap(),
            b"zh-ctype"
        );
        assert_eq!(
            std::fs::read(run.join("locale/zh_CN.utf8/LC_MESSAGES/SYS_LC_MESSAGES")).unwrap(),
            b"zh-sys-messages"
        );
        assert_eq!(
            std::fs::read_to_string(run.join(guest_locale::RESULT_FILE)).unwrap(),
            "requested=zh-Hans-CN\nlang=zh_CN.UTF-8\nfallback=0\n"
        );

        // Synthetic TZif2 -> host TZDIR under runtime_dir (not guest /run/lunet/zoneinfo).
        assert_eq!(plan.env.get("TZ").map(String::as_str), Some("Asia/Shanghai"));
        assert_eq!(
            plan.env.get("TZDIR").map(String::as_str),
            Some(join_path(&spec.runtime_dir, guest_locale::RUNTIME_ZONEINFO_DIR).as_str())
        );
        assert_ne!(
            plan.env.get("TZDIR").map(String::as_str),
            Some(guest_locale::GUEST_RUNTIME_ZONEINFO_DIR)
        );
        assert!(run.join("zoneinfo/Asia/Shanghai").is_file());

        // Host GCONV_PATH exported when usr/lib/gconv exists.
        assert_eq!(
            plan.env.get("GCONV_PATH").map(String::as_str),
            Some(join_path(&spec.paths.guest_root, "usr/lib/gconv").as_str())
        );

        // Dynamic bash lsof recovery script bound over /usr/local/bin/lsof.
        let binds = plan.env.get("LUNET_VFS_BINDS").expect("LUNET_VFS_BINDS");
        let expected_lsof_bind = format!(
            "{}=/usr/local/bin/lsof",
            join_path(&spec.paths.guest_root, "usr/local/bin/lsof.bash")
        );
        assert!(
            binds.split(';').any(|b| b == expected_lsof_bind),
            "missing lsof.bash bind in {binds}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn build_native_uses_host_rootfs_zoneinfo_skips_unpacked_extract_and_respects_extra_env() {
        let (root, mut spec) = temp_host_spec("rootfs-zone-and-overrides");
        let rootfs = root.join("rootfs");
        let run = root.join("run");

        // Unpacked locale + rootfs zoneinfo present; no gconv dir and no lsof.bash.
        let unpacked = rootfs.join("usr/lib/locale/ja_JP.utf8");
        std::fs::create_dir_all(&unpacked).unwrap();
        std::fs::write(unpacked.join("LC_CTYPE"), b"unpacked-ja").unwrap();
        let zone = rootfs.join("usr/share/zoneinfo/Asia/Tokyo");
        std::fs::create_dir_all(zone.parent().unwrap()).unwrap();
        std::fs::write(&zone, b"TZif2").unwrap();

        let device = guest_locale::DeviceLocale {
            language_tag: Some("ja-JP".into()),
            time_zone: Some("Asia/Tokyo".into()),
            utc_offset_secs: Some(9 * 3600),
            posix_rule: None,
        };
        let ldso = join_path(&spec.paths.guest_root, "lib/ld-linux-aarch64.so.1");
        let vfs = join_path(&spec.paths.native_lib_dir, "liblunet-vfs.so");
        let plan = build_native_with_device(&spec, &ldso, &vfs, None, &device).expect("plan");

        assert_eq!(plan.env.get("LANG").map(String::as_str), Some("ja_JP.UTF-8"));
        assert!(!run.join("locale").exists(), "already unpacked locale must not extract");
        assert_eq!(
            plan.env.get("LOCPATH").map(String::as_str),
            Some(
                format!(
                    "{}:{}",
                    join_path(&spec.runtime_dir, "locale"),
                    join_path(&spec.paths.guest_root, "usr/lib/locale"),
                )
                .as_str()
            )
        );
        assert_eq!(plan.env.get("TZ").map(String::as_str), Some("Asia/Tokyo"));
        assert_eq!(
            plan.env.get("TZDIR").map(String::as_str),
            Some(join_path(&spec.paths.guest_root, "usr/share/zoneinfo").as_str())
        );
        assert!(!plan.env.contains_key("GCONV_PATH"));
        assert!(
            !plan
                .env
                .get("LUNET_VFS_BINDS")
                .unwrap()
                .contains("=/usr/local/bin/lsof")
        );

        // Explicit extra_env LOCPATH / GCONV_PATH / TZDIR win, and C.UTF-8 omits LOCPATH.
        let c_device = guest_locale::DeviceLocale::default();
        let c_plan = build_native_with_device(&spec, &ldso, &vfs, None, &c_device).expect("c plan");
        assert_eq!(c_plan.env.get("LANG").map(String::as_str), Some("C.UTF-8"));
        assert!(!c_plan.env.contains_key("LOCPATH"));

        std::fs::create_dir_all(rootfs.join("usr/lib/gconv")).unwrap();
        spec.extra_env = vec![
            ("LOCPATH".into(), "/custom/locale".into()),
            ("GCONV_PATH".into(), "/custom/gconv".into()),
            ("TZDIR".into(), "/custom/zoneinfo".into()),
            ("VK_DRIVER_FILES".into(), "/custom/icd.json".into()),
            ("GLIBC_TUNABLES".into(), "glibc.malloc.top_pad=4194304".into()),
        ];
        let custom = build_native_with_device(&spec, &ldso, &vfs, None, &device).expect("custom");
        assert_eq!(custom.env.get("LOCPATH").map(String::as_str), Some("/custom/locale"));
        assert_eq!(custom.env.get("GCONV_PATH").map(String::as_str), Some("/custom/gconv"));
        assert_eq!(custom.env.get("TZDIR").map(String::as_str), Some("/custom/zoneinfo"));
        assert_eq!(custom.env["VK_DRIVER_FILES"], "/custom/icd.json");
        assert_eq!(custom.env["GLIBC_TUNABLES"], "glibc.malloc.top_pad=4194304");

        spec.extra_env.push(("WAYLAND_DISPLAY".into(), "another-display".into()));
        assert_eq!(
            build_native_with_device(&spec, &ldso, &vfs, None, &device),
            Err(GuestLaunchError::Contract(LaunchError::ReservedEnvKey("WAYLAND_DISPLAY".into())))
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ensure_font_bind_mountpoints_creates_stub_dirs_for_real_rootfs_only() {
        let binds = guest_locale::android_font_binds(|p| p == "/system/fonts" || p == "/product/fonts");
        assert_eq!(binds.len(), 2);

        // Non-existent mock rootfs stays untouched.
        let missing = std::env::temp_dir().join("lunet-missing-font-root-never-created");
        let _ = std::fs::remove_dir_all(&missing);
        ensure_font_bind_mountpoints(&missing, &binds);
        assert!(!missing.exists());

        // Real rootfs gets mount-point stub directories created so readdir("/usr/share/fonts") sees them.
        let root = std::env::temp_dir().join(format!("lunet-font-mountpoint-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("usr/share/fonts")).unwrap();
        ensure_font_bind_mountpoints(&root, &binds);
        assert!(root.join("usr/share/fonts/lunet-android/system").is_dir());
        assert!(root.join("usr/share/fonts/lunet-android/product").is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }
}
