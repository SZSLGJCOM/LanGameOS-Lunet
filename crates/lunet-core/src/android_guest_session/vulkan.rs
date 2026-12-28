use super::graphics::{
    LocalGraphics, VkDriverMode, local_graphics, read_kbase_csf_uapi, stage_sarek,
};
use super::prepare::Components;
use super::sidecars::VkBridgeHostGuard;
use super::{GuestKind, RootfsSource, SessionConfig, WorkerFailure, invalid};
use crate::guest_components;
use crate::guest_evdev_shim::ShimSource;
use lunet_guest_launcher::{Bind, ProotSpec, SessionDirs};
use lunet_pc_runtime::backend::GpuBackend;
use lunet_pc_runtime::gpu::LocalSupport;
use lunet_wl_compositor::socket::SocketPlan;
use std::path::{Path, PathBuf};

fn upsert_env(env: &mut Vec<(String, String)>, key: &str, value: String) {
    env.retain(|(k, _)| k != key);
    env.push((key.to_owned(), value));
}

fn apply_session_wine_media(spec: &mut lunet_guest_launcher::ProotSpec, guest_dir: &Path) {
    use crate::guest_evdev_shim as media;
    let Some((_, wine_guest)) = spec
        .extra_env
        .iter()
        .rev()
        .find(|(key, _)| key == "LUNET_WINE_DIR")
    else {
        return;
    };
    let wine_guest = wine_guest.trim_end_matches('/');
    let Some(tree) = spec
        .binds
        .iter()
        .rev()
        .find(|b| b.guest.trim_end_matches('/') == wine_guest)
    else {
        return;
    };
    match media::stage_wine_media_overlay(guest_dir, Path::new(&tree.host), wine_guest) {
        Ok(binds) if !binds.is_empty() => {
            let paths: Vec<_> = binds.iter().map(|(_, guest)| guest.as_str()).collect();
            lunet_wl_compositor::android::log::info(&format!(
                "lunet-wine-media: active {}",
                paths.join(", ")
            ));
            crate::android_diagnostics::record_application(serde_json::json!({
                "event": "guest_wine_media_overlay", "status": "active",
                "binds": paths.len(), "guest_paths": paths,
            }));
            spec.binds
                .extend(binds.into_iter().map(|(host, guest)| Bind { host, guest }));
        }
        Ok(_) => {}
        Err(e) => lunet_wl_compositor::android::log::warn(&format!(
            "lunet-wine-media: overlay unpack skipped ({e})"
        )),
    }
}

fn is_turnip_icd_bind(binds: &[Bind]) -> bool {
    binds.iter().any(|b| {
        if b.guest != "/opt/lunet/vulkan" {
            return false;
        }
        let lower = b.host.to_ascii_lowercase();
        lower.contains("turnip") || lower.contains("freedreno")
    })
}

fn should_activate_vendor_bridge(
    mode: VkDriverMode,
    native_selected: bool,
    bridge_ready: bool,
) -> bool {
    match mode {
        VkDriverMode::VendorBridge => true,
        VkDriverMode::Panvk => false,
        VkDriverMode::Auto => !native_selected && bridge_ready,
    }
}

/// Appends `bridge_manifest` after any existing Vulkan ICD manifests (such as PanVK Vulkan 1.4).
///
/// Khronos Vulkan Loader (`loader_icd_scan` -> `inst->icd_terms`) prepends ICDs in LIFO order,
/// so `<fallback_icd>:<bridge_manifest>` places VendorBridge FIRST as `GPU0` for Vulkan 1.1
/// DXVK-Sarek while keeping `<fallback_icd>` first for single-path probes (`lunet-gl-gate` /
/// `lunet-gpu-probe`) and letting Vulkan 1.3+ callers (Mesa Zink, VKD3D-Proton) fall through
/// cleanly when VendorBridge returns `VK_ERROR_INCOMPATIBLE_DRIVER`.
fn compose_dual_icd_value(bridge_manifest: &str, existing_icd: Option<&str>) -> (String, bool) {
    let mut entries = Vec::new();
    if let Some(raw) = existing_icd {
        for part in raw.split(':') {
            let trimmed = part.trim();
            if trimmed.is_empty()
                || trimmed == "/dev/null"
                || trimmed == bridge_manifest
                || entries.iter().any(|e| e == trimmed)
            {
                continue;
            }
            entries.push(trimmed.to_owned());
        }
    }
    let has_fallback = !entries.is_empty();
    entries.push(bridge_manifest.to_owned());
    (entries.join(":"), has_fallback)
}

pub(super) fn apply_components(
    config: &SessionConfig,
    dirs: &SessionDirs,
    spec: &mut ProotSpec,
    graphics: Option<&LocalGraphics>,
    mut component_env: Vec<(String, String)>,
) -> Result<(), WorkerFailure> {
    let runtime = Path::new(&dirs.runtime_dir);
    if matches!(
        config.kind,
        GuestKind::Steam { .. } | GuestKind::X11Echo { .. }
    ) {
        // GL gate (lunet-gl-gate, sourced by the session script): the shipped probe decides Zink
        // vs llvmpipe in-guest.
        let probe = crate::guest_evdev_shim::select_gpu_probe(
            Path::new(&dirs.native_lib_dir),
            Path::new(&dirs.rootfs),
        );
        if let Some((host, guest)) = probe.bind() {
            spec.binds.push(Bind { host, guest });
        }
        // The pinned entry may be named just icd.json. Request collection for
        // this manifest only, before a bridge or engineering override is applied.
        if graphics.is_some_and(|gpu| gpu.collect_turnip)
            && let Some((_, icd)) = component_env
                .iter()
                .find(|(key, _)| key == "VK_DRIVER_FILES")
        {
            spec.extra_env
                .push(("LUNET_TURNIP_COLLECT_ICD".into(), icd.clone()));
        }
        // FEX's GL thunk (x86 programs -> host libGL -> Zink) needs ThunksDB.json at its data dir.
        let fex_data = crate::guest_gl::fex_data_bind(
            spec.binds
                .iter()
                .map(|b| (b.host.as_str(), b.guest.as_str())),
        );
        crate::android_diagnostics::record_application(serde_json::json!({
            "event": "guest_gl_gate_setup",
            "session": if matches!(config.kind, GuestKind::Steam { .. }) { "steam" } else { "x11echo" },
            "probe": probe.label(),
            "path": crate::guest_evdev_shim::GPU_PROBE_GUEST_PATH,
            "mode": crate::guest_gl::guest_gl_mode(
                std::env::var(crate::guest_gl::GUEST_GL_ENV).ok().as_deref(),
            ),
            "fex_data": fex_data.is_some(),
            "decision_log": "/run/lunet/gl-gate.jsonl",
        }));
        if let Some((host, guest)) = fex_data {
            spec.binds.push(Bind { host, guest });
        }
    }
    if matches!(config.kind, GuestKind::WineApp(_) | GuestKind::D3d11 { .. }) {
        // An x86 Wine under FEX reaches Vulkan (DXVK / VKD3D-Proton) only through FEX's Vulkan
        // thunk, which `lunet-wine` turns on when ThunksDB.json is at FEX's data dir. No GL gate
        // runs in these sessions, so only that bind is added.
        let fex_data = crate::guest_gl::fex_data_bind(
            spec.binds
                .iter()
                .map(|b| (b.host.as_str(), b.guest.as_str())),
        );
        crate::android_diagnostics::record_application(serde_json::json!({
            "event": "wine_fex_data",
            "session": config.kind.name(),
            "fex_data": fex_data.is_some(),
        }));
        if let Some((host, guest)) = fex_data {
            spec.binds.push(Bind { host, guest });
        }
    }
    let icd_apply = lunet_pc_runtime::driver_plan::apply_engineering_vk_icd(
        &mut component_env,
        Path::new(&dirs.runtime_dir),
    );
    let icd_line = lunet_pc_runtime::driver_plan::describe_engineering_vk_icd_apply(
        &icd_apply,
        &component_env,
    );
    lunet_wl_compositor::android::log::info(&icd_line);
    crate::android_diagnostics::record_application(serde_json::json!({
        "event": "apply_engineering_vk_icd",
        "detail": icd_line,
        "vk_icd_filenames": component_env
            .iter()
            .find(|(key, _)| key == "VK_ICD_FILENAMES")
            .map(|(_, value)| value.as_str()),
        "applied": icd_apply.as_ref().ok().copied(),
    }));
    icd_apply.map_err(invalid)?;
    // Only advertise the measured guest capability on a tested automatic PanVK
    // route. Query the native CSF version separately: negotiation can clamp a
    // newer kernel to the requested minor. The Wine shim scopes it to DXVK.
    if matches!(config.kind, GuestKind::Steam { .. } | GuestKind::WineApp(_))
        && let Some(gpu) = graphics
        && matches!(gpu.decision.backend, Some(GpuBackend::PanVk { .. }))
        && gpu.decision.support == LocalSupport::Tested
        && let Some((_, manifest)) = component_env.iter().find(|(k, _)| k == "VK_DRIVER_FILES")
        && crate::android_panvk_probe::unity_dxvk_tuning_supported(
            runtime,
            spec.binds
                .iter()
                .find(|b| b.guest == "/opt/lunet/vulkan")
                .map(|b| Path::new(&b.host)),
            manifest,
            gpu.panvk_gpu_id,
            read_kbase_csf_uapi((0, 0)),
        )
    {
        component_env.push(("LUNET_PANVK_UNITY_DXVK".into(), "1".into()));
    }
    spec.extra_env
        .extend(crate::components_api::launcher_env(component_env));
    if let Some(pair) =
        lunet_input_ring::pad_diag::guest_env_pair(std::env::var_os("LUNET_PAD_DIAG").as_deref())
    {
        spec.extra_env.push(pair);
    }
    Ok(())
}

pub(super) fn configure(
    config: &SessionConfig,
    dirs: &SessionDirs,
    spec: &mut ProotSpec,
    plan: &SocketPlan,
    components: &mut Components,
    user_explicit_dxvk_config: bool,
) -> Result<(Option<VkBridgeHostGuard>, bool), WorkerFailure> {
    let runtime = Path::new(&dirs.runtime_dir);
    let guest_dir = runtime.parent().unwrap_or(runtime);
    let mut graphics = components.graphics.take();
    // A forced bridge bypasses the automatic probe. Bundle launches probe here,
    // while component launches reuse their title-specific selection.
    let vk_driver_mode = VkDriverMode::resolve(&spec.extra_env, runtime);
    let comp_root = match &config.source {
        RootfsSource::Components(c) => Some(PathBuf::from(&c.root)),
        RootfsSource::Bundle { .. } => guest_dir.parent().map(|p| p.join("components")),
    };
    if graphics.is_none()
        && matches!(config.source, RootfsSource::Bundle { .. })
        && vk_driver_mode == VkDriverMode::Auto
    {
        let probed = local_graphics(
            None,
            Some(Path::new(&dirs.native_lib_dir)),
            comp_root.as_deref(),
            Some(guest_dir),
            None,
        );
        probed.check_launch(config).map_err(invalid)?;
        graphics = Some(probed);
    }
    let selected = graphics.as_ref().and_then(|g| g.decision.backend);
    let native_selected = selected.is_some_and(|backend| backend != GpuBackend::VendorBridge);
    let sarek_dir = graphics.and_then(|g| g.sarek).or_else(|| {
        (vk_driver_mode == VkDriverMode::VendorBridge)
            .then(|| stage_sarek(guest_dir, comp_root.as_deref()))
            .flatten()
    });
    let bridge_ready = selected == Some(GpuBackend::VendorBridge) && sarek_dir.is_some();
    let mut vk_bridge_host: Option<VkBridgeHostGuard> = None;
    let mut native_panvk_d3d12 = false;
    if should_activate_vendor_bridge(vk_driver_mode, native_selected, bridge_ready) {
        let (guard, vk_icd) = start_bridge(config, dirs, spec, plan, comp_root.as_deref())?;
        let host_pid = guard.pid();
        let (icd_list, has_fallback_icd) = bind_bridge_icd(spec, &vk_icd);
        let original_dxvk_dir = spec
            .extra_env
            .iter()
            .rev()
            .find(|(k, _)| k == "LUNET_DXVK_DIR")
            .map(|(_, v)| v.clone());
        let (launch_target_is_d3d12, d3d12_app_count) =
            configure_d3d12(config, spec, original_dxvk_dir.as_deref());
        let mut dxvk_sarek_bound = false;
        if launch_target_is_d3d12 && !has_fallback_icd {
            return Err(invalid(
                "这个游戏需要支持 Direct3D 12 的 Vulkan 驱动，当前仅有 Vulkan 1.1 厂商桥。".into(),
            ));
        }
        if crate::components_api::allow_sarek_overlay(
            components.game.as_ref(),
            original_dxvk_dir.as_deref(),
            launch_target_is_d3d12,
        ) && let Some(ref sarek_dir) = sarek_dir
        {
            bind_sarek(spec, sarek_dir, user_explicit_dxvk_config);
            if let Some(trial) = components.game_trial.as_mut() {
                trial.used_sarek_overlay();
            }
            dxvk_sarek_bound = true;
        }
        if let Some(total_ram_mib) = guest_components::read_host_total_ram_mib() {
            if dxvk_sarek_bound {
                guest_components::tighten_dxvk_vram_for_vk_bridge(
                    &mut spec.extra_env,
                    total_ram_mib,
                    user_explicit_dxvk_config,
                );
            } else {
                guest_components::tighten_dxvk_vram_for_mali_panvk(
                    &mut spec.extra_env,
                    total_ram_mib,
                    user_explicit_dxvk_config,
                );
            }
        }
        for key in [
            "LUNET_VK_MAX_VRAM_MB",
            "LUNET_VK_DMAHEAP_MIN_MB",
            "LUNET_VK_DMAHEAP_MAX_MB",
            "LUNET_VK_BC_LOWMEM_ALIAS",
        ] {
            if let Ok(v) = std::env::var(key) {
                let trimmed = v.trim();
                if !trimmed.is_empty() {
                    upsert_env(&mut spec.extra_env, key, trimmed.to_owned());
                }
            }
        }
        let active_dxvk_vram = spec
            .extra_env
            .iter()
            .rev()
            .find(|(k, _)| k == "DXVK_CONFIG")
            .map(|(_, v)| v.as_str())
            .unwrap_or("");
        lunet_wl_compositor::android::log::info(&format!(
            "lunet-vk-bridge: active mode={} dual_icd={has_fallback_icd} host_pid={host_pid} dxvk_sarek={dxvk_sarek_bound} d3d12_target={launch_target_is_d3d12} d3d12_apps={} icd={icd_list} dxvk_cfg=\"{active_dxvk_vram}\"",
            vk_driver_mode.label(),
            d3d12_app_count,
        ));
        crate::android_diagnostics::record_application(serde_json::json!({
            "event": "guest_vk_bridge",
            "mode": vk_driver_mode.label(),
            "dual_icd": has_fallback_icd,
            "fallback_turnip": has_fallback_icd && is_turnip_icd_bind(&spec.binds),
            "host_pid": host_pid,
            "dxvk_sarek": dxvk_sarek_bound,
            "icd": icd_list,
        }));
        vk_bridge_host = Some(guard);
    } else if (vk_driver_mode == VkDriverMode::Panvk
        || matches!(selected, Some(GpuBackend::PanVk { .. })))
        && let Some(tier) = components.tier
    {
        use guest_components::DxgiTarget;
        let target = match (&config.kind, &config.source) {
            (GuestKind::WineApp(app), _) => Some(DxgiTarget::Wine(app)),
            (GuestKind::Steam { host_steam_dir }, RootfsSource::Components(c)) => {
                c.game.as_deref().map(|app_id| DxgiTarget::Steam {
                    root: Path::new(host_steam_dir),
                    app_id,
                })
            }
            _ => None,
        };
        if let Some(target) = target
            && let Some(total_ram_mib) = guest_components::read_host_total_ram_mib()
        {
            native_panvk_d3d12 = guest_components::apply_native_panvk_dxgi_budget(
                &mut spec.extra_env,
                tier,
                target,
                user_explicit_dxvk_config,
                total_ram_mib,
            );
        }
    }
    apply_session_wine_media(spec, guest_dir);
    Ok((vk_bridge_host, native_panvk_d3d12))
}

fn start_bridge(
    config: &SessionConfig,
    dirs: &SessionDirs,
    spec: &ProotSpec,
    plan: &SocketPlan,
    comp_root: Option<&Path>,
) -> Result<(VkBridgeHostGuard, ShimSource), WorkerFailure> {
    let runtime = Path::new(&dirs.runtime_dir);
    let vk_icd = crate::guest_evdev_shim::select_vk_bridge_icd(
        Path::new(&dirs.native_lib_dir),
        Path::new(&dirs.rootfs),
    );
    let vk_host = crate::guest_evdev_shim::find_vk_bridge_host(Path::new(&dirs.native_lib_dir));
    let verbose = spec
        .extra_env
        .iter()
        .any(|(k, v)| k == "LUNET_VK_BRIDGE_VERBOSE" && v.trim() == "1")
        || std::env::var("LUNET_VK_BRIDGE_VERBOSE").ok().as_deref() == Some("1");
    let vk_pipeline_cache = comp_root.map(|root| {
        let game_id = match &config.source {
            RootfsSource::Components(c) => c.game.as_deref(),
            RootfsSource::Bundle { .. } => None,
        }
        .or_else(|| {
            spec.extra_env
                .iter()
                .rev()
                .find(|(k, _)| k == "SteamAppId")
                .map(|(_, v)| v.as_str())
        })
        .filter(|id| {
            !id.is_empty()
                && id.len() <= 64
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        });
        let scope = match game_id {
            Some(id) => format!("game-{id}"),
            None => "shared".to_owned(),
        };
        root.join("caches")
            .join("vk-bridge")
            .join(scope)
            .join("mali-vk-pipeline.cache")
    });
    let vk_host_cpu_mask = spec
        .extra_env
        .iter()
        .rev()
        .find(|(k, _)| k == "LUNET_WINE_CPU_MASK")
        .map(|(_, v)| v.as_str());
    let host_bin = vk_host
        .filter(|_| !matches!(vk_icd, ShimSource::Missing))
        .ok_or_else(|| invalid("缺少 Vulkan 厂商桥主机或驱动文件。".into()))?;
    let guard = VkBridgeHostGuard::spawn(
        &host_bin,
        runtime,
        &plan.host_export_path(),
        vk_pipeline_cache.as_deref(),
        vk_host_cpu_mask,
        verbose,
    )
    .map_err(|e| invalid(format!("Vulkan 厂商桥启动失败：{e}")))?;
    crate::guest_evdev_shim::write_vk_bridge_icd_manifest(runtime)
        .map_err(|e| invalid(format!("Vulkan 厂商桥清单写入失败：{e}")))?;
    Ok((guard, vk_icd))
}

fn bind_bridge_icd(spec: &mut ProotSpec, vk_icd: &ShimSource) -> (String, bool) {
    let existing_icd = spec
        .extra_env
        .iter()
        .rev()
        .find(|(k, _)| k == "VK_ICD_FILENAMES" || k == "VK_DRIVER_FILES")
        .map(|(_, v)| v.as_str());
    let (icd_list, has_fallback_icd) = compose_dual_icd_value(
        crate::guest_evdev_shim::VK_BRIDGE_ICD_GUEST_MANIFEST,
        existing_icd,
    );
    if let Some((host, guest)) = vk_icd.bind() {
        spec.binds.push(Bind { host, guest });
    }
    upsert_env(&mut spec.extra_env, "VK_ICD_FILENAMES", icd_list.clone());
    upsert_env(&mut spec.extra_env, "VK_DRIVER_FILES", icd_list.clone());
    upsert_env(
        &mut spec.extra_env,
        "LUNET_VK_BRIDGE_SOCKET",
        crate::guest_evdev_shim::VK_BRIDGE_GUEST_SOCK.to_owned(),
    );
    upsert_env(&mut spec.extra_env, "LUNET_VK_BRIDGE", "1".to_owned());
    if has_fallback_icd {
        // Mesa Zink and VKD3D can select the second ICD for newer Vulkan features.
        upsert_env(
            &mut spec.extra_env,
            "LUNET_VK_BRIDGE_HAS_FALLBACK_ICD",
            "1".to_owned(),
        );
    } else {
        // Single-ICD fallback (no Vulkan 1.4 ICD on device): keep Mesa
        // EGL/WGL probes on swrast/llvmpipe so Mesa 26.x Zink does not
        // deadlock explorer.exe on a Vulkan 1.1-only driver.
        upsert_env(
            &mut spec.extra_env,
            "MESA_LOADER_DRIVER_OVERRIDE",
            "swrast".to_owned(),
        );
        upsert_env(&mut spec.extra_env, "GALLIUM_DRIVER", "llvmpipe".to_owned());
        upsert_env(&mut spec.extra_env, "LIBGL_ALWAYS_SOFTWARE", "1".to_owned());
        // Single-ICD 1.1 VendorBridge cannot host Chromium Skia Vulkan;
        // avoid forcing angle-vulkan when no Vulkan 1.4 fallback ICD exists.
        if spec
            .extra_env
            .iter()
            .any(|(k, v)| k == "LUNET_STEAM_CEF_GL" && v == "angle-vulkan")
        {
            upsert_env(
                &mut spec.extra_env,
                "LUNET_STEAM_CEF_GL",
                "angle-gles".to_owned(),
            );
        }
    }
    (icd_list, has_fallback_icd)
}

// VKD3D-Proton requires the modern DXGI swapchain even when other games use Sarek.
fn configure_d3d12(
    config: &SessionConfig,
    spec: &mut ProotSpec,
    original_dxvk_dir: Option<&str>,
) -> (bool, usize) {
    let Some(modern) = original_dxvk_dir else {
        return (false, 0);
    };
    if !spec.extra_env.iter().any(|(k, _)| k == "LUNET_VKD3D_DIR") {
        return (false, 0);
    }
    let host_steam_dir: Option<&Path> = match &config.kind {
        GuestKind::Steam { host_steam_dir } => Some(Path::new(host_steam_dir)),
        _ => config.direct_steam_dir.as_deref().map(Path::new),
    };
    let d3d12_app_ids = host_steam_dir
        .map(lunet_components::d3d12_detect::detect_d3d12_steam_app_ids)
        .unwrap_or_default();
    upsert_env(
        &mut spec.extra_env,
        "LUNET_DXVK_MODERN_DIR",
        modern.to_owned(),
    );
    if !d3d12_app_ids.is_empty() {
        upsert_env(
            &mut spec.extra_env,
            "LUNET_D3D12_APPIDS",
            format!(",{},", d3d12_app_ids.join(",")),
        );
    }
    let launch_target_is_d3d12 = match &config.kind {
        GuestKind::WineApp(app) => lunet_components::d3d12_detect::pe_imports_d3d12(
            &Path::new(&app.host_dir).join(&app.exe),
        ),
        _ => match &config.source {
            RootfsSource::Components(c) => c
                .game
                .as_deref()
                .is_some_and(|id| d3d12_app_ids.iter().any(|x| x == id)),
            RootfsSource::Bundle { .. } => false,
        },
    };
    (launch_target_is_d3d12, d3d12_app_ids.len())
}

fn bind_sarek(spec: &mut ProotSpec, sarek_dir: &Path, user_explicit_dxvk_config: bool) {
    spec.binds.push(Bind {
        host: sarek_dir.to_string_lossy().into_owned(),
        guest: "/opt/lunet/dxvk-sarek".to_owned(),
    });
    upsert_env(
        &mut spec.extra_env,
        "LUNET_DXVK_DIR",
        "/opt/lunet/dxvk-sarek".to_owned(),
    );
    upsert_env(&mut spec.extra_env, "LUNET_DXVK_FORCE_SYNC", "1".to_owned());
    if !user_explicit_dxvk_config
        && !spec
            .extra_env
            .iter()
            .any(|(k, v)| k == "DXVK_SHADER_COMPILATION_METHOD" || (k == "DXVK_ASYNC" && v == "0"))
    {
        upsert_env(
            &mut spec.extra_env,
            "DXVK_SHADER_COMPILATION_METHOD",
            "dyasync".to_owned(),
        );
        let existing_dxvk = spec
            .extra_env
            .iter()
            .rev()
            .find(|(k, _)| k == "DXVK_CONFIG")
            .map(|(_, v)| v.as_str());
        let merged_sarek = lunet_components::game_config::merge_dxvk_config(
            existing_dxvk,
            &[
                ("dxvk.shaderCompilationMethod", "dyasync"),
                ("dxgi.numBackBuffers", "4"),
                ("dxgi.tearFree", "False"),
            ],
        );
        upsert_env(&mut spec.extra_env, "DXVK_CONFIG", merged_sarek);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Bind, VkDriverMode, compose_dual_icd_value, is_turnip_icd_bind,
        should_activate_vendor_bridge,
    };

    #[test]
    fn dual_icd_and_auto_driver_selection() {
        let bridge = crate::guest_evdev_shim::VK_BRIDGE_ICD_GUEST_MANIFEST;
        assert_eq!(
            compose_dual_icd_value(bridge, Some("/opt/lunet/vulkan/icd.json")),
            (format!("/opt/lunet/vulkan/icd.json:{bridge}"), true)
        );
        assert_eq!(
            compose_dual_icd_value(bridge, None),
            (bridge.to_owned(), false)
        );
        assert_eq!(
            compose_dual_icd_value(bridge, Some("/dev/null")),
            (bridge.to_owned(), false)
        );
        assert_eq!(
            compose_dual_icd_value(
                bridge,
                Some(&format!("{bridge}:/opt/lunet/vulkan/icd.json"))
            ),
            (format!("/opt/lunet/vulkan/icd.json:{bridge}"), true)
        );

        // Auto activates Dual-ICD VendorBridge on non-Turnip GPUs when DXVK-Sarek is staged,
        // preserves native Turnip on Adreno, and respects explicit overrides.
        assert!(should_activate_vendor_bridge(
            VkDriverMode::Auto,
            false,
            true
        ));
        assert!(!should_activate_vendor_bridge(
            VkDriverMode::Auto,
            true,
            true
        ));
        assert!(!should_activate_vendor_bridge(
            VkDriverMode::Auto,
            false,
            false
        ));
        assert!(should_activate_vendor_bridge(
            VkDriverMode::VendorBridge,
            true,
            false
        ));
        assert!(!should_activate_vendor_bridge(
            VkDriverMode::Panvk,
            false,
            true
        ));

        let panvk_binds = vec![Bind {
            host: "/data/user/0/com.langame.lunet/files/components/trees/lunet-panvk-glibc-v26.3.1-3/abc".into(),
            guest: "/opt/lunet/vulkan".into(),
        }];
        assert!(!is_turnip_icd_bind(&panvk_binds));
        let turnip_binds = vec![Bind {
            host: "/data/user/0/com.langame.lunet/files/components/trees/lunet-turnip-glibc/abc"
                .into(),
            guest: "/opt/lunet/vulkan".into(),
        }];
        assert!(is_turnip_icd_bind(&turnip_binds));
    }
}
