//! Host-side virtual render node tree and PRoot bind list.
//!
//! Layout under `root` (host path, `{SessionDirs.runtime_dir}/rendernode-fs`):
//!
//! | host | guest |
//! |---|---|
//! | `dev-dri/renderD128` (empty regular file) | `/dev/dri/renderD128` |
//! | `sys-dev-char-226-128/` | `/sys/dev/char/226:128` |
//! | `sys-devices-lunet-renderD128/` | `/sys/devices/virtual/lunet-renderD128` |
//!
//! The `device` symlink under the char sysfs dir points at the guest path
//! `/sys/devices/virtual/lunet-renderD128`, which does not end in `vgem`.
//!
//! These binds must be applied *after* PRoot's `-b /dev` and `-b /sys`. They
//! overlay a single node, and must not replace the whole `/dev/dri` (guest
//! `card0` comes from the host `/dev` bind). Directory binds under `/sys` and
//! `/dev` are excluded from `prepare_bind_targets` so the rootfs product tree
//! is not mkdir'd.

use std::fs;
use std::io;
use std::path::Path;

use crate::Bind;

/// Engineering gate. Only the exact value `1` enables the node. Default off.
pub const GATE_ENV: &str = "LUNET_EXP_RENDER_NODE";
/// Host subdirectory of `runtime_dir`.
pub const FS_DIR: &str = "rendernode-fs";
/// Guest path Chromium 126 scans first.
pub const GUEST_NODE: &str = "/dev/dri/renderD128";
/// Sysfs path used by `FindDrmRenderNodePath`.
pub const GUEST_SYSFS_CHAR: &str = "/sys/dev/char/226:128";
/// Target of the `device` symlink; must not end with `vgem`.
pub const GUEST_SYSFS_DEVICE: &str = "/sys/devices/virtual/lunet-renderD128";
/// Guest path of the ioctl preload (bound from a shipped or staged .so).
pub const SHIM_GUEST_PATH: &str = "/usr/lib/liblunet-rendernode.so";
/// APK / nativeLibraryDir file name.
pub const SHIM_SHIPPED_NAME: &str = "liblunet-rendernode.so";

const DEVICE_LINK: &str = "/sys/devices/virtual/lunet-renderD128";

/// True only for the explicit engineering value `1`.
pub fn gate_enabled(value: Option<&str>) -> bool {
    matches!(value.map(str::trim), Some("1"))
}

/// Look up the gate in a `KEY=VALUE` extra-env list.
pub fn gate_from_env<'a>(pairs: impl IntoIterator<Item = &'a (String, String)>) -> bool {
    pairs
        .into_iter()
        .find(|(k, _)| k == GATE_ENV)
        .map(|(_, v)| gate_enabled(Some(v)))
        .unwrap_or(false)
}

/// Guest paths whose bind destinations must not be created inside the rootfs.
pub fn skip_rootfs_bind_target(guest: &str) -> bool {
    guest == GUEST_NODE
        || guest == GUEST_SYSFS_CHAR
        || guest == GUEST_SYSFS_DEVICE
        || guest.starts_with("/sys/dev/char/226:128/")
        || guest.starts_with("/sys/devices/virtual/lunet-renderD128/")
}

/// Recreate the empty host tree for the guest DRM and sysfs bind mounts.
pub fn prepare(root: &Path) -> io::Result<()> {
    match fs::remove_dir_all(root) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let dev_dri = root.join("dev-dri");
    fs::create_dir_all(&dev_dri)?;
    fs::write(dev_dri.join("renderD128"), b"")?;

    let char_dir = root.join("sys-dev-char-226-128");
    fs::create_dir_all(&char_dir)?;
    fs::write(char_dir.join("dev"), b"226:128\n")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let link = char_dir.join("device");
        match fs::remove_file(&link) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        symlink(DEVICE_LINK, link)?;
    }
    #[cfg(not(unix))]
    {
        fs::write(char_dir.join("device"), DEVICE_LINK.as_bytes())?;
    }

    let dev_dir = root.join("sys-devices-lunet-renderD128");
    fs::create_dir_all(&dev_dir)?;
    fs::write(dev_dir.join("uevent"), b"MAJOR=226\nMINOR=128\nDEVNAME=dri/renderD128\n")?;
    fs::write(dev_dir.join("dev"), b"226:128\n")?;
    Ok(())
}

/// `(host, guest)` binds relative to a prepared `root`.
pub fn binds(root: &Path) -> Vec<Bind> {
    let root = root.to_string_lossy();
    vec![
        Bind {
            host: format!("{root}/dev-dri/renderD128"),
            guest: GUEST_NODE.into(),
        },
        Bind {
            host: format!("{root}/sys-dev-char-226-128"),
            guest: GUEST_SYSFS_CHAR.into(),
        },
        Bind {
            host: format!("{root}/sys-devices-lunet-renderD128"),
            guest: GUEST_SYSFS_DEVICE.into(),
        },
    ]
}


/// Staged ioctl preload (outside the wiped `rendernode-fs` tree).
pub const STAGED_SHIM_NAME: &str = "liblunet-rendernode.so";

/// Which copy the guest will load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShimSource {
    /// APK copy at this host path, bound over [`SHIM_GUEST_PATH`].
    Shipped { host: String, guest: String },
    /// Engineering/offline copy at `{runtime_dir}/liblunet-rendernode.so`.
    Staged { host: String, guest: String },
    /// No APK or staged copy; the rootfs file is used as a fallback.
    RootfsFallback,
    /// Neither copy exists.
    Missing,
}

impl ShimSource {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Shipped { .. } => "shipped",
            Self::Staged { .. } => "staged",
            Self::RootfsFallback => "rootfs_fallback",
            Self::Missing => "missing",
        }
    }

    pub fn bind(&self) -> Option<(String, String)> {
        match self {
            Self::Shipped { host, guest } | Self::Staged { host, guest } => {
                Some((host.clone(), guest.clone()))
            }
            _ => None,
        }
    }

    pub fn available(&self) -> bool {
        !matches!(self, Self::Missing)
    }
}

/// shipped-wins, then a file staged next to (not inside) `rendernode-fs`, then rootfs.
pub fn select_shim(native_lib_dir: &Path, runtime_dir: &Path, rootfs: &Path) -> ShimSource {
    let shipped = native_lib_dir.join(SHIM_SHIPPED_NAME);
    if shipped.is_file() {
        return ShimSource::Shipped {
            host: shipped.to_string_lossy().into_owned(),
            guest: SHIM_GUEST_PATH.to_owned(),
        };
    }
    let staged = runtime_dir.join(STAGED_SHIM_NAME);
    if staged.is_file() {
        return ShimSource::Staged {
            host: staged.to_string_lossy().into_owned(),
            guest: SHIM_GUEST_PATH.to_owned(),
        };
    }
    if rootfs
        .join(SHIM_GUEST_PATH.trim_start_matches('/'))
        .is_file()
    {
        ShimSource::RootfsFallback
    } else {
        ShimSource::Missing
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "lunet-rendernode-fs-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn gate_is_off_unless_exactly_one() {
        assert!(!gate_enabled(None));
        assert!(!gate_enabled(Some("")));
        assert!(!gate_enabled(Some("0")));
        assert!(!gate_enabled(Some("true")));
        assert!(gate_enabled(Some("1 ")));
        assert!(gate_enabled(Some("1")));
        let env = vec![
            ("LUNET_STEAM_CEF_GPU".into(), "1".into()),
            (GATE_ENV.into(), "1".into()),
        ];
        assert!(gate_from_env(&env));
        assert!(!gate_from_env(&[(GATE_ENV.into(), "0".into())]));
        assert!(!gate_from_env(&[]));
    }

    #[test]
    fn prepare_writes_p1_p2_p3_tree() {
        let root = scratch("tree");
        prepare(&root).expect("prepare");
        assert!(root.join("dev-dri/renderD128").is_file());
        assert_eq!(
            fs::read_to_string(root.join("sys-dev-char-226-128/dev")).expect("dev"),
            "226:128\n"
        );
        #[cfg(unix)]
        {
            let target = fs::read_link(root.join("sys-dev-char-226-128/device")).expect("link");
            assert_eq!(target, PathBuf::from(DEVICE_LINK));
            let text = target.to_string_lossy();
            assert!(!text.ends_with("vgem"));
        }
        let list = binds(&root);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].guest, GUEST_NODE);
        assert_eq!(list[1].guest, GUEST_SYSFS_CHAR);
        assert_eq!(list[2].guest, GUEST_SYSFS_DEVICE);
        assert!(skip_rootfs_bind_target(GUEST_SYSFS_CHAR));
        assert!(skip_rootfs_bind_target(GUEST_NODE));
        assert!(!skip_rootfs_bind_target("/mnt/games"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn select_shim_prefers_shipped_then_staged() {
        let root = scratch("shim-sel");
        let native = root.join("lib");
        let runtime = root.join("run");
        let rootfs = root.join("rootfs");
        fs::create_dir_all(&native).unwrap();
        fs::create_dir_all(&runtime).unwrap();
        fs::create_dir_all(rootfs.join("usr/lib")).unwrap();
        fs::write(rootfs.join("usr/lib/liblunet-rendernode.so"), b"rootfs").unwrap();
        assert_eq!(select_shim(&native, &runtime, &rootfs).label(), "rootfs_fallback");
        fs::write(runtime.join(STAGED_SHIM_NAME), b"staged").unwrap();
        assert_eq!(select_shim(&native, &runtime, &rootfs).label(), "staged");
        fs::write(native.join(SHIM_SHIPPED_NAME), b"shipped").unwrap();
        let source = select_shim(&native, &runtime, &rootfs);
        assert_eq!(source.label(), "shipped");
        assert!(source.available());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn select_shim_missing_without_any_copy() {
        let root = scratch("shim-miss");
        fs::create_dir_all(root.join("lib")).unwrap();
        fs::create_dir_all(root.join("run")).unwrap();
        fs::create_dir_all(root.join("rootfs")).unwrap();
        assert_eq!(
            select_shim(&root.join("lib"), &root.join("run"), &root.join("rootfs")),
            ShimSource::Missing
        );
        let _ = fs::remove_dir_all(&root);
    }
}
