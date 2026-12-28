//! Android 14+ SELinux sysfs shadow for `/sys/bus` and `/sys/class`.
//!
//! Android 14+ denies `readdir()` (`EACCES`) on `/sys/bus` and `/sys/class` to `untrusted_app`
//! while `stat()` on those directories still succeeds. Inside PRoot, `libudev`'s
//! `udev_enumerate_scan_devices()` opens `/sys/bus` and `/sys/class` *before* descending into
//! `/sys/bus/usb` or `/sys/class/input`. Even when `/sys/bus/usb` is bound to an empty directory
//! (`quiet-usb`), `opendir("/sys/bus")` fails immediately with `EACCES`, causing Steam's
//! `CSteamController::DetectUsbEntities` thread to retry in a tight loop and flood PRoot with
//! failing syscalls.
//!
//! When the host reports [`io::ErrorKind::PermissionDenied`] on `/sys/bus` or `/sys/class`, this
//! module creates a minimal readable shadow tree inside the session's runtime directory and
//! returns PRoot binds for only the denied root(s). Because `/sys/class/input` (virtual gamepads
//! from `evdev-fs`) and `/sys/bus/usb` (`quiet-usb`) are bound afterward with longer guest paths,
//! PRoot's longest-prefix resolution keeps virtual gamepads and `quiet-usb` intact while
//! `/sys/devices` (CPU capacity, cpufreq, `/sys/devices/virtual/input`) is never touched.

use std::fs;
use std::io;
use std::path::Path;

use crate::Bind;

/// Subdirectory inside the session `runtime_dir` holding the shadow trees.
pub const SHADOW_DIR: &str = "sysfs-shadow";
/// Guest `/sys/bus` root.
pub const SYS_BUS_GUEST: &str = "/sys/bus";
/// Guest `/sys/class` root.
pub const SYS_CLASS_GUEST: &str = "/sys/class";
/// Guest `/dev/full` device node (denied by Android 14+ SELinux to `untrusted_app`, breaking
/// `alsa-lib`'s `pcm_null` plugin used by `winealsa.drv` / FMOD / OpenAL).
pub const DEV_FULL_GUEST: &str = "/dev/full";
/// Host `/dev/null` device node substituted for `/dev/full` when `/dev/full` is EACCES.
pub const DEV_NULL_HOST: &str = "/dev/null";

const SYS_BUS_SUBDIRS: [&str; 8] = [
    "hid/devices",
    "hid/drivers",
    "input/devices",
    "input/drivers",
    "pci/devices",
    "pci/drivers",
    "usb/devices",
    "usb/drivers",
];

const SYS_CLASS_SUBDIRS: [&str; 6] = ["block", "drm", "hidraw", "input", "power_supply", "usb"];

/// Returns `true` only when `read_dir(path)` fails with [`io::ErrorKind::PermissionDenied`].
///
/// Desktop Linux hosts (where `/sys/bus` and `/sys/class` are readable) and non-Linux hosts
/// (where they return `NotFound`) both return `false`, keeping their PRoot argv unchanged.
pub fn host_dir_permission_denied(path: &Path) -> bool {
    matches!(fs::read_dir(path), Err(e) if e.kind() == io::ErrorKind::PermissionDenied)
}

/// Prepare shadow binds for `/sys/bus` and `/sys/class` when the host denies reading them.
pub fn prepare_binds(runtime_dir: &Path) -> io::Result<Vec<Bind>> {
    prepare_binds_with(runtime_dir, host_dir_permission_denied)
}

/// Testable core of [`prepare_binds`] with an injectable permission probe.
pub fn prepare_binds_with(
    runtime_dir: &Path,
    is_denied: impl Fn(&Path) -> bool,
) -> io::Result<Vec<Bind>> {
    let bus_denied = is_denied(Path::new(SYS_BUS_GUEST));
    let class_denied = is_denied(Path::new(SYS_CLASS_GUEST));
    if !bus_denied && !class_denied {
        return Ok(Vec::new());
    }

    let root = runtime_dir.join(SHADOW_DIR);
    match fs::remove_dir_all(&root) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }

    let mut binds = Vec::with_capacity(2);
    if bus_denied {
        let host = root.join("sys-bus");
        for sub in SYS_BUS_SUBDIRS {
            fs::create_dir_all(host.join(sub))?;
        }
        binds.push(Bind {
            host: host.to_string_lossy().into_owned(),
            guest: SYS_BUS_GUEST.to_owned(),
        });
    }
    if class_denied {
        let host = root.join("sys-class");
        for sub in SYS_CLASS_SUBDIRS {
            fs::create_dir_all(host.join(sub))?;
        }
        binds.push(Bind {
            host: host.to_string_lossy().into_owned(),
            guest: SYS_CLASS_GUEST.to_owned(),
        });
    }
    Ok(binds)
}

/// Returns `true` only when opening `path` for read/write fails with [`io::ErrorKind::PermissionDenied`].
pub fn host_file_permission_denied(path: &Path) -> bool {
    matches!(
        fs::OpenOptions::new().read(true).write(true).open(path),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied
    )
}

/// Bind `/dev/null` over `/dev/full` inside PRoot when Android 14+ SELinux denies `untrusted_app`
/// access to `/dev/full`. `alsa-lib`'s `pcm_null` plugin opens `/dev/full`, so without this bind
/// `winealsa.drv` / FMOD / SDL2 audio fails with `Cannot open /dev/full: Permission denied`.
pub fn prepare_dev_full_bind() -> Option<Bind> {
    prepare_dev_full_bind_with(host_file_permission_denied, |p| p.exists())
}

/// Testable core of [`prepare_dev_full_bind`] with injectable host probes.
pub fn prepare_dev_full_bind_with(
    is_denied: impl Fn(&Path) -> bool,
    dev_null_exists: impl Fn(&Path) -> bool,
) -> Option<Bind> {
    if is_denied(Path::new(DEV_FULL_GUEST)) && dev_null_exists(Path::new(DEV_NULL_HOST)) {
        Some(Bind {
            host: DEV_NULL_HOST.to_owned(),
            guest: DEV_FULL_GUEST.to_owned(),
        })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "lunet-sysfs-quiet-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch");
        dir
    }

    #[test]
    fn readable_host_sysfs_adds_no_binds_and_creates_nothing() {
        let dir = scratch("readable");
        let binds = prepare_binds_with(&dir, |_| false).expect("prepare");
        assert!(binds.is_empty());
        assert!(!dir.join(SHADOW_DIR).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn permission_denied_host_sysfs_creates_clean_shadow_tree() {
        let dir = scratch("denied");
        let stale = dir.join(SHADOW_DIR).join("sys-bus/usb/devices/1-1");
        fs::create_dir_all(&stale).expect("stale");

        let binds = prepare_binds_with(&dir, |_| true).expect("prepare");
        assert_eq!(binds.len(), 2);
        assert_eq!(binds[0].guest, SYS_BUS_GUEST);
        assert_eq!(binds[1].guest, SYS_CLASS_GUEST);

        let bus_host = Path::new(&binds[0].host);
        assert!(!stale.exists(), "stale entries must be cleared on recreate");
        assert!(bus_host.join("usb/devices").is_dir());
        assert!(bus_host.join("usb/drivers").is_dir());
        assert!(bus_host.join("hid/devices").is_dir());
        assert!(bus_host.join("input/devices").is_dir());
        assert_eq!(fs::read_dir(bus_host.join("usb/devices")).unwrap().count(), 0);

        let class_host = Path::new(&binds[1].host);
        for name in SYS_CLASS_SUBDIRS {
            assert!(class_host.join(name).is_dir(), "missing /sys/class/{name}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn partial_denial_shadows_only_the_denied_root() {
        let dir = scratch("partial");
        let binds = prepare_binds_with(&dir, |p| p == Path::new(SYS_BUS_GUEST)).expect("prepare");
        assert_eq!(binds.len(), 1);
        assert_eq!(binds[0].guest, SYS_BUS_GUEST);
        assert!(!dir.join(SHADOW_DIR).join("sys-class").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dev_full_bind_only_activates_when_denied_and_dev_null_exists() {
        assert_eq!(prepare_dev_full_bind_with(|_| false, |_| true), None);
        assert_eq!(prepare_dev_full_bind_with(|_| true, |_| false), None);
        assert_eq!(
            prepare_dev_full_bind_with(|p| p == Path::new(DEV_FULL_GUEST), |p| p == Path::new(DEV_NULL_HOST)),
            Some(Bind {
                host: DEV_NULL_HOST.to_owned(),
                guest: DEV_FULL_GUEST.to_owned(),
            })
        );
    }
}
