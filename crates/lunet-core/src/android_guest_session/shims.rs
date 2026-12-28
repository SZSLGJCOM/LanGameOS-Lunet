use super::{GuestProfile, RootfsSource, SessionConfig, WorkerFailure, invalid};
use crate::guest_evdev_shim::{InputHelpers, ShimSource};
use lunet_components::tier::GpuTier;
use lunet_guest_launcher::{Bind, ProotSpec, SessionDirs};
use std::path::Path;

pub(super) fn configure(
    spec: &mut ProotSpec,
    dirs: &SessionDirs,
    config: &SessionConfig,
    tier: Option<GpuTier>,
) -> Result<ShimSource, WorkerFailure> {
    let runtime = Path::new(&dirs.runtime_dir);
    let guest_dir = runtime.parent().unwrap_or(runtime);
    bind_network(spec, dirs, runtime)?;
    let mut input = InputHelpers::select(Path::new(&dirs.native_lib_dir), Path::new(&dirs.rootfs));
    if config.kind.profile() == GuestProfile::Steam && input.incomplete() {
        let failed = |e| invalid(format!("准备手柄输入组件失败：{e}"));
        input
            .fill_from_base(&guest_dir.join("rootfs"), runtime)
            .map_err(failed)?;
        if input.incomplete()
            && let (RootfsSource::Components(components), Some(tier)) = (&config.source, tier)
            && let Some(base) =
                crate::guest_components::input_base_tree(components, tier).map_err(invalid)?
        {
            input.fill_from_base(&base, runtime).map_err(failed)?;
        }
    }
    let evdevd = bind_input(spec, dirs, runtime, guest_dir, input)?;
    bind_audio(spec, dirs, runtime);
    bind_exports(spec, dirs, runtime, guest_dir);
    Ok(evdevd)
}

fn bind_network(
    spec: &mut ProotSpec,
    dirs: &SessionDirs,
    runtime: &Path,
) -> Result<(), WorkerFailure> {
    // Guest DNS: the Android network's servers over the rootfs' (empty) /etc/resolv.conf.
    // The file bind is omitted when Android reports no DNS servers.
    if let Some(text) = crate::guest_dns::resolv_conf(&crate::guest_dns::servers()) {
        let host = runtime.join(crate::guest_dns::RESOLV_CONF_NAME);
        std::fs::write(&host, text).map_err(|e| invalid(format!("resolv.conf: {e}")))?;
        spec.binds.push(Bind {
            host: host.to_string_lossy().into_owned(),
            guest: crate::guest_dns::GUEST_RESOLV_CONF.to_owned(),
        });
    }
    // Guest TLS CA bundle: fresh lunet-rootfs-steamos-aarch64 trees have dangling symlinks from
    // /etc/ssl/certs/ca-certificates.crt -> ../../ca-certificates/extracted/tls-ca-bundle.pem.
    // Synthesize a PEM bundle from Android's read-only system trust store when missing so Steam
    // bootstrapper and HTTPS tools work out of the box without mutating the rootfs tree.
    match crate::guest_ca_certs::ensure_ca_bundle(Path::new(&dirs.rootfs), runtime) {
        Ok(crate::guest_ca_certs::CaBundleOutcome::Synthesized {
            host_path,
            source_dir,
            cert_count,
            reused,
        }) => {
            let host = host_path.to_string_lossy().into_owned();
            for &guest in crate::guest_ca_certs::GUEST_CA_BIND_TARGETS {
                spec.binds.push(Bind {
                    host: host.clone(),
                    guest: guest.to_owned(),
                });
            }
            if !spec.extra_env.iter().any(|(k, _)| k == "SSL_CERT_FILE") {
                spec.extra_env.push((
                    "SSL_CERT_FILE".to_owned(),
                    crate::guest_ca_certs::GUEST_RUNTIME_CA_BUNDLE.to_owned(),
                ));
            }
            if !spec.extra_env.iter().any(|(k, _)| k == "CURL_CA_BUNDLE") {
                spec.extra_env.push((
                    "CURL_CA_BUNDLE".to_owned(),
                    crate::guest_ca_certs::GUEST_RUNTIME_CA_BUNDLE.to_owned(),
                ));
            }
            lunet_wl_compositor::android::log::info(&format!(
                "lunet-guest-ca: synthesized bundle host={host} certs={cert_count} reused={reused} src={:?}",
                source_dir
            ));
        }
        Ok(crate::guest_ca_certs::CaBundleOutcome::RootfsPresent) => {}
        Ok(crate::guest_ca_certs::CaBundleOutcome::Unavailable) => {
            lunet_wl_compositor::android::log::warn(
                "lunet-guest-ca: rootfs CA bundle missing and Android system cacerts unavailable",
            );
        }
        Err(e) => {
            lunet_wl_compositor::android::log::warn(&format!(
                "lunet-guest-ca: failed to synthesize CA bundle ({e}); continuing"
            ));
        }
    }
    Ok(())
}

fn bind_input(
    spec: &mut ProotSpec,
    dirs: &SessionDirs,
    runtime: &Path,
    guest_dir: &Path,
    input: InputHelpers,
) -> Result<ShimSource, WorkerFailure> {
    let InputHelpers {
        shim: evdev_shim,
        daemon: evdevd,
    } = input;
    if let Some((host, guest)) = evdev_shim.bind() {
        spec.binds.push(Bind { host, guest });
    }
    crate::android_diagnostics::record_application(serde_json::json!({
        "event": "guest_evdev_shim",
        "source": evdev_shim.label(),
        "path": crate::guest_evdev_shim::GUEST_PATH,
    }));
    // Stage the x86_64 evdev shim directly inside `runtime` (already bound to `/run/lunet`)
    // instead of adding a nested PRoot `-b` bind under `/run/lunet`, which caused PRoot's
    // glue.c to create a 0-byte mode-0000 stub breaking FEX's `LD_PRELOAD`.
    let (evdev_shim_x86_64, evdev_shim_x86_64_err) =
        match crate::guest_evdev_shim::stage_x86_64_into_runtime(
            guest_dir,
            runtime,
            Path::new(&dirs.rootfs),
        ) {
            Ok(source) => (source, None),
            Err(e) => (ShimSource::Missing, Some(e.to_string())),
        };
    crate::android_diagnostics::record_application(serde_json::json!({
        "event": "guest_evdev_shim_x86_64",
        "source": evdev_shim_x86_64.label(),
        "path": crate::guest_evdev_shim::EVDEV_X86_64_GUEST_PATH,
        "staged_in_runtime": !matches!(evdev_shim_x86_64, ShimSource::Missing),
        "error": evdev_shim_x86_64_err,
    }));
    if let Some((host, guest)) = evdevd.bind() {
        spec.binds.push(Bind { host, guest });
    }
    crate::android_diagnostics::record_application(serde_json::json!({
        "event": "guest_evdevd",
        "source": evdevd.label(),
        "path": crate::guest_evdev_shim::EVDEVD_GUEST_PATH,
    }));
    if spec.input.is_some() && matches!(evdevd, ShimSource::Missing) {
        return Err(invalid(
            "缺少手柄输入组件 lunet-evdevd，请检查应用和 Linux 运行组件".into(),
        ));
    }
    Ok(evdevd)
}

fn bind_audio(spec: &mut ProotSpec, dirs: &SessionDirs, runtime: &Path) {
    let audio_export = crate::guest_evdev_shim::select_audio_export(
        Path::new(&dirs.native_lib_dir),
        Path::new(&dirs.rootfs),
    );
    if let Some((host, guest)) = audio_export.bind() {
        spec.binds.push(Bind { host, guest });
    }
    crate::android_diagnostics::record_application(serde_json::json!({
        "event": "guest_audio_export",
        "source": audio_export.label(),
        "path": crate::guest_evdev_shim::AUDIO_EXPORT_GUEST_PATH,
    }));
    let alsa_plugin = crate::guest_evdev_shim::select_alsa_plugin(
        Path::new(&dirs.native_lib_dir),
        Path::new(&dirs.rootfs),
    );
    if let Some((host, guest)) = alsa_plugin.bind() {
        spec.binds.push(Bind { host, guest });
    }
    let has_audio_env = spec
        .extra_env
        .iter()
        .any(|(k, _)| k == "LUNET_AUDIO_RING" || k == lunet_audio_relay::mixer::AUDIO_SOCK_ENV);
    if !matches!(alsa_plugin, ShimSource::Missing) && has_audio_env {
        const SESSION_ALSA_CONF: &str = "\
pcm.null {
    type null
}
ctl.null {
    type null
}
ctl.!default {
    type null
}
pcm.lunet_ring {
    type lunet
}
pcm.!default {
    type plug
    slave {
        pcm \"lunet_ring\"
        format S16_LE
        rate 48000
        channels 2
    }
    hint {
        show on
        description \"Lunet Direct Audio Ring\"
    }
}
";
        let host_alsa_conf = runtime.join("alsa-guest.conf");
        if std::fs::write(&host_alsa_conf, SESSION_ALSA_CONF).is_ok() {
            if !spec.extra_env.iter().any(|(k, _)| k == "ALSA_PLUGIN_DIR") {
                spec.extra_env
                    .push(("ALSA_PLUGIN_DIR".into(), "/usr/lib/alsa-lib".into()));
            }
            if !spec.extra_env.iter().any(|(k, _)| k == "ALSA_CONFIG_PATH") {
                spec.extra_env.push((
                    "ALSA_CONFIG_PATH".into(),
                    "/run/lunet/alsa-guest.conf".into(),
                ));
            }
        }
    }
    crate::android_diagnostics::record_application(serde_json::json!({
        "event": "guest_alsa_ioplug",
        "source": alsa_plugin.label(),
        "path": crate::guest_evdev_shim::ALSA_PLUGIN_GUEST_PATH,
    }));
}

fn bind_exports(spec: &mut ProotSpec, dirs: &SessionDirs, runtime: &Path, guest_dir: &Path) {
    let ntsync_shim = crate::guest_evdev_shim::select_ntsync_shim(
        Path::new(&dirs.native_lib_dir),
        Path::new(&dirs.rootfs),
    );
    let ntsync_disabled = std::env::var("LUNET_NO_USERSPACE_NTSYNC")
        .ok()
        .is_some_and(|v| v.trim() == "1");
    if !ntsync_disabled && !matches!(ntsync_shim, ShimSource::Missing) {
        if let Some((host, guest)) = ntsync_shim.bind() {
            spec.binds.push(Bind { host, guest });
        }
        // Native ARM64 Wine/wineserver also preloads liblunet-ntsync.so via lunet-wine;
        // enabling spec.ntsync_preload makes it available session-wide for ARM64 processes.
        spec.ntsync_preload = !Path::new("/dev/ntsync").exists();
    }
    crate::android_diagnostics::record_application(serde_json::json!({
        "event": "guest_ntsync_shim",
        "source": ntsync_shim.label(),
        "preload": spec.ntsync_preload,
        "path": crate::guest_evdev_shim::NTSYNC_SHIM_GUEST_PATH,
    }));
    let vk_hexp_layer = crate::guest_evdev_shim::select_vk_hexp_layer(
        Path::new(&dirs.native_lib_dir),
        Path::new(&dirs.rootfs),
    );
    if !matches!(vk_hexp_layer, ShimSource::Missing) {
        if let Some((host, guest)) = vk_hexp_layer.bind() {
            spec.binds.push(Bind { host, guest });
        }
        if crate::guest_evdev_shim::write_vk_hexp_layer_manifest(runtime).is_ok() {
            spec.extra_env.push((
                "VK_ADD_IMPLICIT_LAYER_PATH".into(),
                crate::guest_evdev_shim::VK_LAYERS_GUEST_DIR.into(),
            ));
        }
    }
    crate::android_diagnostics::record_application(serde_json::json!({
        "event": "guest_vk_hexp_layer",
        "source": vk_hexp_layer.label(),
        "path": crate::guest_evdev_shim::VK_HEXP_LAYER_GUEST_PATH,
    }));
    let egl_hexp_shim = crate::guest_evdev_shim::select_egl_hexp_shim(
        Path::new(&dirs.native_lib_dir),
        Path::new(&dirs.rootfs),
    );
    if let Some((host, guest)) = egl_hexp_shim.bind() {
        spec.binds.push(Bind { host, guest });
    }
    crate::android_diagnostics::record_application(serde_json::json!({
        "event": "guest_egl_hexp_shim",
        "source": egl_hexp_shim.label(),
        "path": crate::guest_evdev_shim::EGL_HEXP_SHIM_GUEST_PATH,
    }));
    let steam_bridge = crate::guest_evdev_shim::select_steam_bridge(
        Path::new(&dirs.native_lib_dir),
        Path::new(&dirs.rootfs),
    );
    if let Some((host, guest)) = steam_bridge.bind() {
        spec.binds.push(Bind { host, guest });
    }
    let steamclient64 =
        crate::guest_evdev_shim::stage_steamclient64_into_runtime(guest_dir, runtime)
            .unwrap_or(ShimSource::Missing);
    let steam_agent = crate::guest_evdev_shim::stage_steam_agent_into_runtime(guest_dir, runtime)
        .unwrap_or(ShimSource::Missing);
    crate::android_diagnostics::record_application(serde_json::json!({
        "event": "guest_steam_bridge",
        "daemon": steam_bridge.label(),
        "dll": steamclient64.label(),
        "agent": steam_agent.label(),
    }));
}

pub(super) fn configure_render_node(spec: &mut ProotSpec, dirs: &SessionDirs) {
    // Virtual render node (LUNET_EXP_RENDER_NODE=1). Default off. A node without a
    // VERSION-capable preload can crash Chromium 126, so a missing shim or a
    // prepare error leaves the session on the existing shm path and logs the fallback.
    if lunet_guest_launcher::rendernode::gate_from_env(&spec.extra_env) {
        let fs_root = Path::new(&dirs.runtime_dir).join(lunet_guest_launcher::rendernode::FS_DIR);
        let shim = lunet_guest_launcher::rendernode::select_shim(
            Path::new(&dirs.native_lib_dir),
            Path::new(&dirs.runtime_dir),
            Path::new(&dirs.rootfs),
        );
        if !shim.available() {
            lunet_wl_compositor::android::log::warn(
                "lunet-rendernode: LUNET_EXP_RENDER_NODE=1 but liblunet-rendernode.so is missing; falling back to shm (node not bound)",
            );
        } else if let Err(e) = lunet_guest_launcher::rendernode::prepare(&fs_root) {
            lunet_wl_compositor::android::log::warn(&format!(
                "lunet-rendernode: prepare failed ({e}); falling back to shm (node not bound)"
            ));
        } else {
            spec.binds
                .extend(lunet_guest_launcher::rendernode::binds(&fs_root));
            if let Some((host, guest)) = shim.bind() {
                spec.binds.push(Bind { host, guest });
            }
            spec.rendernode_preload = true;
            lunet_wl_compositor::android::log::info(&format!(
                "lunet-rendernode: enabled source={} binds=p1,p2,p3",
                shim.label()
            ));
        }
    }
}
