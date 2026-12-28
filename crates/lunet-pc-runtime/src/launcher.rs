//! Builds the guest launch command and its environment.
//!
//! The second t43 packaging invariant lives here: the glibc `lunet-tmpdirshim` must be
//! `LD_PRELOAD`ed **only** into the final glibc program (the `ld-linux` invocation that runs
//! `wine64`). Exporting it in the shell environment poisons every bionic helper (`mkdir`, `env`,
//! ...) with `library "libc.so.6" not found`, because those are Android/bionic binaries that
//! cannot load the glibc shim. So [`build`] never places `LD_PRELOAD` in the process environment;
//! it is attached to the exec argv instead (as a per-exec `env VAR=VAL` prefix).

use std::collections::BTreeMap;

use crate::container::ContainerPaths;

/// Everything the platform needs to spawn one guest program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub paths: ContainerPaths,
    /// `ld-linux` loader file name inside `nativeLibraryDir`.
    pub ld_linux_name: String,
    /// `lunet-tmpdirshim` file name inside `nativeLibraryDir`.
    pub shim_name: String,
    /// `wine64` path relative to `guest_root`.
    pub wine64_rel: String,
    /// Executable to run inside the prefix, e.g. `d3d11smoke.exe`.
    pub exe: String,
    /// Working directory (absolute) for the exec.
    pub work_dir: String,
    /// Per-launch env additions (e.g. `LUNET_FRAMES`). Reserved keys are rejected by [`build`].
    pub extra_env: Vec<(String, String)>,
}

/// A spawnable plan. The platform runs `argv` with environment `env` plus `exec_only_env`; the
/// latter carries the preload and must not leak into any other process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchPlan {
    pub work_dir: String,
    pub env: BTreeMap<String, String>,
    pub argv: Vec<String>,
    /// Env applied to THIS exec only (never exported to the shell): the LD_PRELOAD of the shim.
    pub exec_only_env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchError {
    ReservedEnvKey(String),
    EmptyField(&'static str),
}

/// Env keys the launcher owns; callers (and game profiles) may not set them.
pub const RESERVED_ENV: [&str; 4] = ["LD_PRELOAD", "VK_ICD_FILENAMES", "VK_DRIVER_FILES", "HOME"];

fn join(base: &str, rel: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        rel.trim_start_matches('/')
    )
}

pub fn build(spec: &LaunchSpec) -> Result<LaunchPlan, LaunchError> {
    for (field, value) in [
        ("guest_root", spec.paths.guest_root.as_str()),
        ("native_lib_dir", spec.paths.native_lib_dir.as_str()),
        ("ld_linux_name", spec.ld_linux_name.as_str()),
        ("shim_name", spec.shim_name.as_str()),
        ("wine64_rel", spec.wine64_rel.as_str()),
        ("exe", spec.exe.as_str()),
        ("work_dir", spec.work_dir.as_str()),
    ] {
        if value.trim().is_empty() {
            return Err(LaunchError::EmptyField(field));
        }
    }

    let g = spec.paths.guest_root.trim_end_matches('/').to_string();
    let icd = format!("{g}/icd.json");

    let mut env = BTreeMap::new();
    env.insert("VK_ICD_FILENAMES".into(), icd.clone());
    env.insert("VK_DRIVER_FILES".into(), icd);
    env.insert("HOME".into(), format!("{g}/home"));
    env.insert("XDG_CACHE_HOME".into(), format!("{g}/home/.cache"));
    env.insert("TMPDIR".into(), format!("{g}/tmp"));
    env.insert("WINEPREFIX".into(), format!("{g}/home/prefix"));
    env.insert("WINEDEBUG".into(), "err+all,fixme-all".into());
    env.insert("WINELOADER".into(), join(&g, &spec.wine64_rel));

    for (k, v) in &spec.extra_env {
        if RESERVED_ENV.contains(&k.as_str()) {
            return Err(LaunchError::ReservedEnvKey(k.clone()));
        }
        env.insert(k.clone(), v.clone());
    }

    let ld = join(&spec.paths.native_lib_dir, &spec.ld_linux_name);
    let argv = vec![
        ld,
        "--library-path".into(),
        format!("{g}/lib"),
        join(&g, &spec.wine64_rel),
        spec.exe.clone(),
    ];

    let mut exec_only_env = BTreeMap::new();
    exec_only_env.insert(
        "LD_PRELOAD".into(),
        join(&spec.paths.native_lib_dir, &spec.shim_name),
    );

    Ok(LaunchPlan {
        work_dir: spec.work_dir.clone(),
        env,
        argv,
        exec_only_env,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> LaunchSpec {
        LaunchSpec {
            paths: ContainerPaths {
                guest_root: "/g".into(),
                native_lib_dir: "/n/arm64".into(),
            },
            ld_linux_name: "lunetw_lib_ld_linux_aarch64_so_1.so".into(),
            shim_name: "lunetw_lib_lunet_tmpdirshim_so.so".into(),
            wine64_rel: "wine/usr/lib/wine/wine64".into(),
            exe: "d3d11smoke.exe".into(),
            work_dir: "/g/test".into(),
            extra_env: vec![("LUNET_FRAMES".into(), "3000".into())],
        }
    }

    /// Core t43 invariant: LD_PRELOAD is never in the exported environment, only on the exec.
    #[test]
    fn preload_is_scoped_to_the_exec_not_the_environment() {
        let plan = build(&spec()).expect("plan");
        assert!(!plan.env.contains_key("LD_PRELOAD"));
        assert_eq!(
            plan.exec_only_env.get("LD_PRELOAD").map(String::as_str),
            Some("/n/arm64/lunetw_lib_lunet_tmpdirshim_so.so")
        );
    }

    #[test]
    fn exec_runs_wine_through_the_loader_with_the_library_path() {
        let plan = build(&spec()).expect("plan");
        assert_eq!(plan.argv[0], "/n/arm64/lunetw_lib_ld_linux_aarch64_so_1.so");
        assert_eq!(plan.argv[1], "--library-path");
        assert_eq!(plan.argv[2], "/g/lib");
        assert_eq!(plan.argv[3], "/g/wine/usr/lib/wine/wine64");
        assert_eq!(plan.argv[4], "d3d11smoke.exe");
    }

    #[test]
    fn icd_and_prefix_env_point_inside_the_guest_root() {
        let plan = build(&spec()).expect("plan");
        assert_eq!(plan.env["VK_ICD_FILENAMES"], "/g/icd.json");
        assert_eq!(plan.env["WINEPREFIX"], "/g/home/prefix");
        assert_eq!(plan.env["LUNET_FRAMES"], "3000");
    }

    #[test]
    fn callers_cannot_override_reserved_env() {
        let mut s = spec();
        s.extra_env = vec![("LD_PRELOAD".into(), "/evil.so".into())];
        assert_eq!(
            build(&s),
            Err(LaunchError::ReservedEnvKey("LD_PRELOAD".into()))
        );
    }

    #[test]
    fn empty_fields_are_rejected() {
        let mut s = spec();
        s.exe = "  ".into();
        assert_eq!(build(&s), Err(LaunchError::EmptyField("exe")));
    }
}
