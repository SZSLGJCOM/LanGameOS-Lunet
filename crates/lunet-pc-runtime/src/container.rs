//! Guest container layout and the symlink tree that makes the Wine/Proton payload runnable.
//!
//! `untrusted_app` on Android (targetSdk >= 29) may not `execve` or `mmap(PROT_EXEC)` files that
//! live under its own data dir, so every ELF ships inside the APK `nativeLibraryDir` (packaged as
//! `lib*.so`, which stays executable) and is linked into the guest tree under its real soname.
//! Only PE/data files are real copies.
//!
//! Two invariants come straight from the packaging bugs fixed in app version 4 (t43):
//!
//! * [`RelinkPolicy`] forces a relink on every (re)install. `nativeLibraryDir` carries a random
//!   segment that changes on each install, so symlinks written by an earlier install dangle and
//!   the loader reports their targets as missing. A deploy stamp may guard the expensive archive
//!   unpack, but it must never guard symlink creation.
//! * The launcher owns the second invariant (LD_PRELOAD scope); see [`crate::launcher`].

use std::collections::BTreeSet;

/// Absolute paths that define one guest container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerPaths {
    /// Reconstructed guest tree root, e.g. `<filesDir>/g`.
    pub guest_root: String,
    /// APK `nativeLibraryDir`; the random segment changes on every (re)install.
    pub native_lib_dir: String,
}

/// One ELF image: the real file under `nativeLibraryDir` and the soname-bearing path it must
/// appear as inside the tree (relative to `guest_root`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElfImage {
    /// Relative path inside the guest tree, e.g. `wine/usr/lib/wine/wine64`.
    pub tree_rel_path: String,
    /// File name inside `nativeLibraryDir`, e.g. `lunetw_wine_usr_lib_wine_wine64.so`.
    pub native_lib_name: String,
}

/// A symlink to (re)create: `link_path -> target_path`, both absolute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymlinkOp {
    pub link_path: String,
    pub target_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeployError {
    EmptyGuestRoot,
    EmptyNativeDir,
    EmptyTreePath,
    EmptyNativeName,
    DuplicateTreePath(String),
}

/// Whether the symlink tree must be rebuilt, independent of the unpack stamp.
///
/// The regression this guards: version 3 skipped relinking when a `.deployed` stamp existed, but
/// the reinstall had changed `nativeLibraryDir`, leaving every link dangling. We therefore relink
/// whenever the recorded native dir differs from the current one (including when none is recorded).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelinkPolicy {
    Required,
    UpToDate,
}

impl RelinkPolicy {
    pub fn decide(recorded_native_dir: Option<&str>, current_native_dir: &str) -> Self {
        match recorded_native_dir {
            Some(prev) if prev == current_native_dir => RelinkPolicy::UpToDate,
            _ => RelinkPolicy::Required,
        }
    }

    pub fn must_relink(self) -> bool {
        matches!(self, RelinkPolicy::Required)
    }
}

fn join(base: &str, rel: &str) -> String {
    let base = base.trim_end_matches('/');
    let rel = rel.trim_start_matches('/');
    format!("{base}/{rel}")
}

/// Build the full set of symlink operations. Always emits every image (never a stamp-gated
/// subset), and every target resolves under the *current* `native_lib_dir`.
pub fn plan_symlinks(
    paths: &ContainerPaths,
    images: &[ElfImage],
) -> Result<Vec<SymlinkOp>, DeployError> {
    if paths.guest_root.trim().is_empty() {
        return Err(DeployError::EmptyGuestRoot);
    }
    if paths.native_lib_dir.trim().is_empty() {
        return Err(DeployError::EmptyNativeDir);
    }
    let mut seen = BTreeSet::new();
    let mut ops = Vec::with_capacity(images.len());
    for img in images {
        if img.tree_rel_path.trim().is_empty() {
            return Err(DeployError::EmptyTreePath);
        }
        if img.native_lib_name.trim().is_empty() {
            return Err(DeployError::EmptyNativeName);
        }
        if !seen.insert(img.tree_rel_path.as_str()) {
            return Err(DeployError::DuplicateTreePath(img.tree_rel_path.clone()));
        }
        ops.push(SymlinkOp {
            link_path: join(&paths.guest_root, &img.tree_rel_path),
            target_path: join(&paths.native_lib_dir, &img.native_lib_name),
        });
    }
    Ok(ops)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn images() -> Vec<ElfImage> {
        vec![
            ElfImage {
                tree_rel_path: "lib/libc.so.6".into(),
                native_lib_name: "lunetw_lib_libc_so_6.so".into(),
            },
            ElfImage {
                tree_rel_path: "wine/usr/lib/wine/wine64".into(),
                native_lib_name: "lunetw_wine_usr_lib_wine_wine64.so".into(),
            },
        ]
    }

    #[test]
    fn targets_resolve_under_the_current_native_dir() {
        let paths = ContainerPaths {
            guest_root: "/data/user/0/com.langame.lunet/files/g".into(),
            native_lib_dir: "/data/app/~~AAA==/com.langame.lunet-BBB==/lib/arm64".into(),
        };
        let ops = plan_symlinks(&paths, &images()).expect("plan");
        assert_eq!(ops.len(), 2);
        assert_eq!(
            ops[1].link_path,
            "/data/user/0/com.langame.lunet/files/g/wine/usr/lib/wine/wine64"
        );
        assert!(ops[1].target_path.starts_with(&paths.native_lib_dir));
    }

    /// Regression for the t43 dangling-symlink bug: after a reinstall moves `nativeLibraryDir`,
    /// a fresh plan must point every target at the NEW dir, not the old one.
    #[test]
    fn reinstall_moves_every_target_to_the_new_native_dir() {
        let before = ContainerPaths {
            guest_root: "/g".into(),
            native_lib_dir: "/data/app/~~OLD==/pkg-1==/lib/arm64".into(),
        };
        let after = ContainerPaths {
            native_lib_dir: "/data/app/~~NEW==/pkg-2==/lib/arm64".into(),
            ..before.clone()
        };
        let a = plan_symlinks(&before, &images()).expect("a");
        let b = plan_symlinks(&after, &images()).expect("b");
        assert!(a.iter().all(|o| o.target_path.contains("OLD")));
        assert!(b.iter().all(|o| o.target_path.contains("NEW")));
        assert!(b.iter().all(|o| !o.target_path.contains("OLD")));
    }

    #[test]
    fn relink_is_required_whenever_the_native_dir_changed_or_is_unknown() {
        assert!(RelinkPolicy::decide(None, "/lib/a").must_relink());
        assert!(RelinkPolicy::decide(Some("/lib/old"), "/lib/new").must_relink());
        assert!(!RelinkPolicy::decide(Some("/lib/same"), "/lib/same").must_relink());
    }

    #[test]
    fn duplicate_tree_paths_are_rejected() {
        let paths = ContainerPaths {
            guest_root: "/g".into(),
            native_lib_dir: "/n".into(),
        };
        let dup = vec![
            ElfImage {
                tree_rel_path: "lib/x".into(),
                native_lib_name: "a.so".into(),
            },
            ElfImage {
                tree_rel_path: "lib/x".into(),
                native_lib_name: "b.so".into(),
            },
        ];
        assert_eq!(
            plan_symlinks(&paths, &dup),
            Err(DeployError::DuplicateTreePath("lib/x".into()))
        );
    }
}
