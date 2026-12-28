//! Guest GL selection for X11 sessions (Mali: Zink on the pinned PanVK driver vs. llvmpipe).
//!
//! The decision itself is made inside the guest by the shared gate script
//! (`guest/lunet-gl-gate`, installed at [`GATE_SCRIPT_GUEST_PATH`] and sourced by
//! `lunet-x11-echo-session` and `lunet-steam`): it runs `lunet-gpu-probe glxpresent` with the Zink
//! variables against the session's Xwayland and only exports them to the script's X11 clients when
//! a GPU context's frame really reached the X server. This module installs that script, carries the
//! engineering override and the OpenTTD video driver into the guest env, and exposes FEX's data
//! directory so x86 programs can reach the host GL (and therefore Zink) through FEX's GL thunk.

use std::path::Path;

/// `auto` (gate decides), `zink` (forced) or `llvmpipe` (forced; no Zink, no FEX GL thunk).
pub const GUEST_GL_ENV: &str = "LUNET_GUEST_GL";
const GUEST_GL_MODES: [&str; 3] = ["auto", "zink", "llvmpipe"];

/// OpenTTD's `-v` driver for the official-OpenTTD X11 session.
pub const OPENTTD_VIDEO_ENV: &str = "LUNET_OPENTTD_VIDEO";
const OPENTTD_VIDEOS: [&str; 2] = ["sdl", "sdl-opengl"];

/// Guest mount of the pinned x86 emulator (FEX) tree.
pub const X86_EMULATOR_MOUNT: &str = "/opt/lunet/x86";
/// FEX looks for `ThunksDB.json` (and the default guest thunk overlays) here only.
pub const FEX_DATA_GUEST_DIR: &str = "/usr/share/fex-emu";

/// Guest path of the shared gate script; the session scripts source it from here.
pub const GATE_SCRIPT_GUEST_PATH: &str = "/usr/lib/lunet/lunet-gl-gate";
const GATE_SCRIPT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../lunet-guest-launcher/guest/lunet-gl-gate"
));

/// Write the gate script into `rootfs` (refreshed whenever the embedded copy changes).
pub fn ensure_gate_script(rootfs: &Path) -> Result<(), String> {
    let path = rootfs.join(GATE_SCRIPT_GUEST_PATH.trim_start_matches('/'));
    if std::fs::metadata(&path).ok().is_some_and(|m| m.len() == GATE_SCRIPT.len() as u64)
        && std::fs::read(&path).ok().is_some_and(|existing| existing == GATE_SCRIPT.as_bytes())
    {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("gl-gate dir: {e}"))?;
    }
    std::fs::write(&path, GATE_SCRIPT).map_err(|e| format!("gl-gate write: {e}"))
}

/// Normalised `LUNET_GUEST_GL`; anything unknown or absent is `auto`.
pub fn guest_gl_mode(raw: Option<&str>) -> &'static str {
    pick(raw, &GUEST_GL_MODES)
}

/// Normalised `LUNET_OPENTTD_VIDEO`; anything unknown or absent is the software `sdl` driver.
pub fn openttd_video(raw: Option<&str>) -> &'static str {
    pick(raw, &OPENTTD_VIDEOS)
}

fn pick(raw: Option<&str>, allowed: &[&'static str]) -> &'static str {
    let want = raw.unwrap_or_default().trim().to_ascii_lowercase();
    allowed
        .iter()
        .copied()
        .find(|m| *m == want)
        .unwrap_or(allowed[0])
}

/// `(host, guest)` bind of the FEX tree's `share/fex-emu` over [`FEX_DATA_GUEST_DIR`], when the
/// session mounts a FEX tree at [`X86_EMULATOR_MOUNT`] that has one. Without it FEX ignores
/// `FEX_THUNKCONFIG` (no `ThunksDB.json`), so x86 GL stays on the x86 rootfs' llvmpipe.
pub fn fex_data_bind<'a>(
    mut binds: impl Iterator<Item = (&'a str, &'a str)>,
) -> Option<(String, String)> {
    let (host, _) = binds.find(|(_, guest)| *guest == X86_EMULATOR_MOUNT)?;
    let data = Path::new(host).join("share").join("fex-emu");
    data.join("ThunksDB.json").is_file().then(|| {
        (
            data.to_string_lossy().into_owned(),
            FEX_DATA_GUEST_DIR.to_owned(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guest_gl_mode_is_allowlisted_with_auto_default() {
        assert_eq!(guest_gl_mode(None), "auto");
        assert_eq!(guest_gl_mode(Some(" Zink ")), "zink");
        assert_eq!(guest_gl_mode(Some("llvmpipe")), "llvmpipe");
        assert_eq!(guest_gl_mode(Some("zink; rm -rf /")), "auto");
    }

    #[test]
    fn openttd_video_defaults_to_software_sdl() {
        assert_eq!(openttd_video(None), "sdl");
        assert_eq!(openttd_video(Some("sdl-opengl")), "sdl-opengl");
        assert_eq!(openttd_video(Some("opengl")), "sdl");
    }

    #[test]
    fn both_x11_session_scripts_source_the_installed_gate() {
        let sessions = [
            (
                "x11echo",
                include_str!("../../lunet-guest-launcher/guest/lunet-x11-echo-session"),
            ),
            (
                "steam",
                include_str!("../../lunet-guest-launcher/guest/lunet-steam"),
            ),
        ];
        for (name, script) in sessions {
            assert!(
                script.contains(&format!(". {GATE_SCRIPT_GUEST_PATH}\n")),
                "{name} does not source the gate"
            );
            assert!(
                script.contains(&format!("lunet_gl_gate {name}\n")),
                "{name} gate call"
            );
        }
        let root = std::env::temp_dir().join(format!("lunet-gl-gate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        ensure_gate_script(&root).unwrap();
        let written = std::fs::read_to_string(root.join("usr/lib/lunet/lunet-gl-gate")).unwrap();
        assert_eq!(written, GATE_SCRIPT);
        assert!(written.contains("lunet_gl_gate() {") && written.contains("lunet_gl_x86() {"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn fex_data_is_bound_only_for_a_fex_tree_with_a_thunks_db() {
        let root = std::env::temp_dir().join(format!("lunet-guest-gl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let data = root.join("share").join("fex-emu");
        std::fs::create_dir_all(&data).unwrap();
        let host = root.to_string_lossy().into_owned();
        let binds = |guest: &'static str| vec![(host.clone(), guest)];
        let find = |b: Vec<(String, &str)>| fex_data_bind(b.iter().map(|(h, g)| (h.as_str(), *g)));
        assert_eq!(find(binds(X86_EMULATOR_MOUNT)), None);
        std::fs::write(data.join("ThunksDB.json"), b"{}").unwrap();
        assert_eq!(find(binds("/opt/lunet/vulkan")), None);
        let (h, g) = find(binds(X86_EMULATOR_MOUNT)).unwrap();
        assert_eq!(Path::new(&h), data.as_path());
        assert_eq!(g, FEX_DATA_GUEST_DIR);
        let _ = std::fs::remove_dir_all(&root);
    }
}
