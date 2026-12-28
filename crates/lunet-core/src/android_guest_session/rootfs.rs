use super::{GuestKind, Shared, WorkerFailure, invalid};
use crate::guest_components;
use lunet_components::desktop as desktop_session;
use lunet_guest_launcher::steam_session;
use lunet_pc_runtime::manifest::Sha256Digest;
use std::path::Path;
use std::sync::atomic::Ordering;

pub(super) const X11_ECHO_LAUNCHER: &str = "/usr/local/bin/lunet-x11-echo-session";
const X11_ECHO_BIN: &str = "/usr/local/bin/lunet-x11-text-echo";
pub(super) const XIM_LAUNCHER: &str = "/usr/local/bin/lunet-xim-session";
const XIM_BIN: &str = "/usr/local/bin/lunet-xim-bridge";

/// Startup cancellation is a normal stop. Only completed imports may run guest programs.
pub(super) fn import(
    kind: &GuestKind,
    shared: &Shared,
    rootfs_dir: &Path,
    bundle: &Path,
    bundle_sha: &Sha256Digest,
) -> Result<bool, WorkerFailure> {
    shared.set_status("importing rootfs");
    let mut last_percent = None;
    // A desktop launch registers its import like the app's pre-unpack, so GC and `prepare` leave
    // the tree alone while it runs.
    let desktop_import = match kind {
        GuestKind::Desktop => Some(
            desktop_session::PrepareJob::begin(rootfs_dir).map_err(|e| invalid(e.to_string()))?,
        ),
        _ => None,
    };
    let mut observe = |p: lunet_rootfs::Progress| {
        // sessionStatus is the progress channel; stopSession is the cancel.
        let percent = (p.total > 0).then(|| p.done.saturating_mul(100) / p.total);
        if last_percent != Some((p.phase, percent)) {
            last_percent = Some((p.phase, percent));
            shared.set_status(match percent {
                Some(percent) => format!("importing rootfs {:?} {percent}%", p.phase),
                None => format!("importing rootfs {:?}", p.phase),
            });
        }
        let reported = desktop_import.as_ref().map_or(true, |job| {
            job.report(
                guest_components::desktop::import::phase(p.phase),
                p.done,
                p.total,
            )
        });
        reported && !shared.stop.load(Ordering::Acquire)
    };
    // Only desktop trees support resuming an interrupted import.
    let imported = if desktop_import.is_some() {
        lunet_rootfs::resume::import(bundle, bundle_sha, rootfs_dir, &mut observe)
    } else {
        lunet_rootfs::import(bundle, bundle_sha, rootfs_dir, &mut observe)
    };
    if let Some(job) = desktop_import {
        job.finish(guest_components::desktop::import::outcome(&imported));
    }
    match imported {
        Ok(_) => {}
        Err(lunet_rootfs::RootfsError::Cancelled) => {
            shared.set_status("rootfs import cancelled");
            return Ok(false);
        }
        Err(e) => return Err(invalid(format!("rootfs: {e:?}"))),
    }
    Ok(true)
}

pub(super) fn install_launchers(kind: &GuestKind, rootfs: &Path) -> Result<(), String> {
    if matches!(kind, GuestKind::Steam { .. }) {
        ensure_lunet_steam(rootfs)?;
    }
    if let GuestKind::X11Echo { echo_host_path } = kind {
        ensure_x11_echo_session(rootfs)?;
        if let Some(host) = echo_host_path.as_deref() {
            ensure_x11_echo_binary(rootfs, host)?;
        }
    }
    if matches!(kind, GuestKind::Steam { .. } | GuestKind::X11Echo { .. }) {
        // Shared GL gate sourced by both X11 session scripts.
        crate::guest_gl::ensure_gate_script(rootfs)?;
    }
    if let GuestKind::XimEcho { bridge_host_path } = kind {
        ensure_xim_session(rootfs)?;
        if let Some(host) = bridge_host_path.as_deref() {
            ensure_xim_binary(rootfs, host)?;
        }
    }
    ensure_lunet_lsof(rootfs)
}

fn ensure_lunet_lsof(rootfs: &Path) -> Result<(), String> {
    // The launcher bundle supplies lsof alongside lunet-steam.
    // Payload SHA is the musl ELF hash, not the Mali Verified ICD fingerprint.
    // Status: rust+bash table read; pending removal of bash. See crates/lunet-lsof/README.md.
    #[cfg(target_os = "android")]
    {
        const PAYLOAD: &[u8] = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../lunet-lsof/dist/lunet-lsof"
        ));
        const PIN: &str = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../lunet-lsof/dist/lunet-lsof.sha256"
        ));
        const BASH: &str = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../lunet-guest-launcher/guest/lunet-lsof"
        ));
        lunet_lsof::install_transitional_bundle(rootfs, PAYLOAD, PIN.trim(), BASH.as_bytes())
            .map(|_| ())
            .map_err(|e| format!("lunet-lsof: {e}"))?;
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = rootfs;
    }
    Ok(())
}

fn ensure_x11_echo_binary(rootfs: &Path, host: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let dest = rootfs.join(X11_ECHO_BIN.trim_start_matches('/'));
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("x11-echo bin dir: {e}"))?;
    }
    // Copy with this process's credentials so guest exec is not a bind of a
    // run-as-created host inode (SELinux runas_app vs untrusted_app).
    // Reject empty/truncated sources: std::fs::copy of a 0-byte file is Ok
    // and bash then "executes" it as an empty script (exit 0, no ready).
    const MIN_ECHO_BYTES: u64 = 1_000_000;
    let fallback = "/data/local/tmp/lunet-x11-text-echo";
    let mut last = String::new();
    let mut copied = false;
    for src in [host, fallback] {
        match std::fs::copy(src, &dest) {
            Ok(n) if n >= MIN_ECHO_BYTES => {
                copied = true;
                break;
            }
            Ok(n) => last = format!("{src}: truncated ({n} bytes)"),
            Err(e) => last = format!("{src}: {e}"),
        }
    }
    if !copied {
        return Err(format!("x11-echo bin copy failed ({last})"));
    }
    let mut perms = std::fs::metadata(&dest)
        .map_err(|e| format!("x11-echo bin meta: {e}"))?
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&dest, perms).map_err(|e| format!("x11-echo bin chmod: {e}"))?;
    Ok(())
}

fn ensure_x11_echo_session(rootfs: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let rel = X11_ECHO_LAUNCHER.trim_start_matches('/');
    let path = rootfs.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("x11-echo dir: {e}"))?;
    }
    const SCRIPT: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../lunet-guest-launcher/guest/lunet-x11-echo-session"
    ));
    std::fs::write(&path, SCRIPT).map_err(|e| format!("x11-echo write: {e}"))?;
    let mut perms = std::fs::metadata(&path)
        .map_err(|e| format!("x11-echo meta: {e}"))?
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).map_err(|e| format!("x11-echo chmod: {e}"))?;
    Ok(())
}

fn ensure_xim_binary(rootfs: &Path, _host: &str) -> Result<(), String> {
    // Official launcher-bundle payload (not a catalog Slot, not an ICD fingerprint).
    // Host files/ and /data/local/tmp copies are not the install source.
    #[cfg(target_os = "android")]
    {
        use std::os::unix::fs::PermissionsExt;
        const PAYLOAD: &[u8] = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../lunet-xim-bridge/dist/lunet-xim-bridge"
        ));
        const PIN: &str = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../lunet-xim-bridge/dist/lunet-xim-bridge.sha256"
        ));
        crate::guest_bridge_elf::guest_bridge_acceptable(PAYLOAD)
            .map_err(|e| format!("embedded xim bridge not static aarch64 musl ELF: {e}"))?;
        let expected = PIN.trim();
        let actual = lunet_lsof::sha256_hex(PAYLOAD);
        if actual != expected {
            return Err(format!(
                "embedded xim bridge sha256 {actual} does not match pin {expected}"
            ));
        }
        let dest = rootfs.join(XIM_BIN.trim_start_matches('/'));
        if dest.is_file() {
            if let Ok(existing) = std::fs::read(&dest) {
                if lunet_lsof::sha256_hex(&existing) == actual {
                    return Ok(());
                }
            }
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("xim bin dir: {e}"))?;
        }
        let tmp = dest.with_extension("partial");
        std::fs::write(&tmp, PAYLOAD).map_err(|e| format!("xim bin write: {e}"))?;
        let mut perms = std::fs::metadata(&tmp)
            .map_err(|e| format!("xim bin meta: {e}"))?
            .permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&tmp, perms).map_err(|e| format!("xim bin chmod: {e}"))?;
        std::fs::rename(&tmp, &dest).map_err(|e| format!("xim bin rename: {e}"))?;
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (rootfs, _host);
    }
    Ok(())
}

fn ensure_xim_session(rootfs: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let rel = XIM_LAUNCHER.trim_start_matches('/');
    let path = rootfs.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("xim dir: {e}"))?;
    }
    const SCRIPT: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../lunet-guest-launcher/guest/lunet-xim-session"
    ));
    let script = SCRIPT.replace('\r', "");
    std::fs::write(&path, script).map_err(|e| format!("xim write: {e}"))?;
    let mut perms = std::fs::metadata(&path)
        .map_err(|e| format!("xim meta: {e}"))?
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).map_err(|e| format!("xim chmod: {e}"))?;
    Ok(())
}

fn ensure_lunet_steam(rootfs: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let rel = steam_session::LAUNCHER_PATH.trim_start_matches('/');
    let path = rootfs.join(rel);
    // Refresh from the embedded repo script whenever content or mode differs; skip redundant
    // disk writes and chmod on warm starts.
    if let Ok(meta) = std::fs::metadata(&path)
        && meta.len() == steam_session::LAUNCHER_SCRIPT.len() as u64
        && (meta.permissions().mode() & 0o777) == 0o755
        && std::fs::read(&path)
            .ok()
            .is_some_and(|existing| existing == steam_session::LAUNCHER_SCRIPT.as_bytes())
    {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("lunet-steam dir: {e}"))?;
    }
    std::fs::write(&path, steam_session::LAUNCHER_SCRIPT)
        .map_err(|e| format!("lunet-steam write: {e}"))?;
    let mut perms = std::fs::metadata(&path)
        .map_err(|e| format!("lunet-steam meta: {e}"))?
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).map_err(|e| format!("lunet-steam chmod: {e}"))?;
    Ok(())
}
