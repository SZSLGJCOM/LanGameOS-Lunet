//! Child environment defaults for the selected GPU tier, translator and game.

use super::{WINE_ENV, X86Translator, insert_env_if_absent, merge_env};
use lunet_components::game_config::{
    CpuAffinityMode, EAC_OFFLINE_ENV, GameConfig, PerfProfile, TranslatorPreset, merge_dxvk_config,
};
use lunet_components::tier::GpuTier;
use lunet_pc_runtime::perf_governor::{
    CpuTopology, recommended_dxvk_vram_budget_mib,
    recommended_mali_dmaheap_budget_mib, recommended_panvk_mem_budget_mib,
};

pub(super) fn apply(
    env: &mut Vec<(String, String)>,
    tier: GpuTier,
    translator: &X86Translator,
    game: Option<&GameConfig>,
    host_freqs: &[(u32, u64)],
    host_total_ram_mib: Option<u64>,
    can_open_dma_heap: impl FnOnce(&str) -> bool,
) {
    let (cache_size, sysmem) = match tier {
        GpuTier::AdrenoA6xx => ("1G", true),
        GpuTier::AdrenoA7xx => ("2G", true),
        GpuTier::AdrenoA8xx | GpuTier::Mali => ("2G", false),
        GpuTier::Other => ("1G", false),
    };
    insert_env_if_absent(env, "MESA_SHADER_CACHE_MAX_SIZE", cache_size);
    if sysmem && game.and_then(|g| g.turnip_sysmem) != Some(false) {
        insert_env_if_absent(env, "TU_DEBUG", "sysmem");
    }
    if tier == GpuTier::Mali {
        // PanVK's software WSI fallback otherwise reads uncached memory on Mali-G710.
        insert_env_if_absent(env, "PANVK_WSI_SW_CACHED", "1");
        // Steam can start bundled Proton without separate Wine or VKD3D components.
        // Cached kbase imports can expose stale geometry to the GPU during motion.
        const HEAP: &str = "/dev/dma_heap/system-uncached";
        const KEY: &str = "PANVK_KBASE_DMA_HEAP";
        if !env.iter().any(|(key, _)| key == KEY) && can_open_dma_heap(HEAP) {
            env.push((KEY.into(), HEAP.into()));
        }
    }

    let has_wine = env.iter().any(|(k, _)| k == WINE_ENV);
    let topo = CpuTopology::from_core_freqs(host_freqs);
    if has_wine {
        wine(env, game, &topo);
    }
    let workers = topo.recommended_dxvk_compiler_threads();
    if has_wine || env.iter().any(|(k, _)| k == "LUNET_VKD3D_DIR") {
        insert_env_if_absent(env, "VKD3D_SHADER_DEBUG", "none");
        if tier.supports_local_guest() {
            let options = if tier == GpuTier::Mali {
                "no_upload_hvv,no_gpu_upload_heap,recycle_command_pools,small_vram_rebar,nodxr"
            } else {
                "no_upload_hvv"
            };
            insert_env_if_absent(env, "VKD3D_CONFIG", options);
            insert_env_if_absent(env, "VKD3D_WORKER_THREAD_COUNT", workers.to_string());
        }
        if tier == GpuTier::Mali {
            panvk(env, has_wine, host_total_ram_mib);
        }
    }
    if has_wine || env.iter().any(|(k, _)| k == "LUNET_DXVK_DIR") {
        dxvk(env, tier, workers, host_total_ram_mib);
    }
    if matches!(translator, X86Translator::Fex { .. }) {
        fex(env, game.map(|g| g.preset).unwrap_or_default(), &topo);
    }
}

fn wine(env: &mut Vec<(String, String)>, game: Option<&GameConfig>, topo: &CpuTopology) {
    insert_env_if_absent(env, "WINEDEBUG", "-all");
    insert_env_if_absent(env, "WINE_LARGE_ADDRESS_AWARE", "1");
    insert_env_if_absent(env, EAC_OFFLINE_ENV, "1");
    // Limit arena fragmentation in Wine processes with many short-lived threads.
    insert_env_if_absent(env, "MALLOC_ARENA_MAX", "2");
    insert_env_if_absent(env, "MALLOC_MMAP_THRESHOLD_", "131072");
    insert_env_if_absent(env, "MALLOC_TRIM_THRESHOLD_", "131072");

    // Wine and the Vulkan bridge share the same CPU set. Selecting one side
    // automatically can contradict an explicit topology or affinity mask.
    let affinity = game.map(|g| g.cpu_affinity).unwrap_or_default();
    if affinity == CpuAffinityMode::AllCores
        || env
            .iter()
            .any(|(k, _)| matches!(k.as_str(), "WINE_CPU_TOPOLOGY" | "LUNET_WINE_CPU_MASK"))
    {
        return;
    }
    let automatic = affinity == CpuAffinityMode::Auto;
    let cores = if automatic && game.is_some_and(|g| g.perf_profile == PerfProfile::Battery) {
        topo.cool_performance_cores()
    } else {
        topo.performance_cores()
    };
    let Some(value) = CpuTopology::format_wine_cpu_topology(&cores) else {
        return;
    };
    if automatic {
        // Steam can change the topology for a child after selecting the AppID.
        env.push(("LUNET_WINE_AUTO_TOPOLOGY".into(), value.clone()));
    }
    env.push(("WINE_CPU_TOPOLOGY".into(), value));
    if cores.len() < topo.total_cores()
        && let Some(mask) = CpuTopology::affinity_mask(&cores)
    {
        env.push(("LUNET_WINE_CPU_MASK".into(), format!("0x{mask:x}")));
    }
}

fn panvk(env: &mut Vec<(String, String)>, has_wine: bool, host_total_ram_mib: Option<u64>) {
    // The G710 driver lacks the tiled-resource bits used by VKD3D's feature-level check.
    insert_env_if_absent(env, "VKD3D_FEATURE_LEVEL", "12_0");
    insert_env_if_absent(env, "PANVK_KBASE_EVICTABLE", "1");
    // Wine selects the workload after launch. Keep an explicit "lowmem"
    // distinguishable from the identical default until then.
    if !env.iter().any(|(key, _)| key == "PANVK_BC_MODE") {
        env.push(("PANVK_BC_MODE".into(), "lowmem".into()));
        if has_wine {
            env.push(("LUNET_PANVK_BC_AUTO".into(), "1".into()));
        }
    }
    insert_env_if_absent(env, "PANVK_BC_AFRC", "16");
    insert_env_if_absent(env, "PANVK_BC_BC6H", "astc_sf");
    insert_env_if_absent(env, "LUNET_VK_BC_LOWMEM_ALIAS", "2");
    // Set only the initial allocation. The 48-chunk cap caused a tiler OOM and
    // VK_ERROR_DEVICE_LOST on the K50 Pro in RACCOIN. Let kbase grow on demand.
    insert_env_if_absent(env, "PANVK_KBASE_HEAP_CHUNKS", "2");
    insert_env_if_absent(env, "PANVK_KBASE_HEAP_SLOTS", "3");
    insert_env_if_absent(env, "PANVK_KBASE_HEAP_RENEW_INTERVAL", "16");
    insert_env_if_absent(env, "PANVK_KBASE_HEAP_RENEW_WORK", "16384");
    insert_env_if_absent(env, "PANVK_KBASE_HEAP_TERM_MAX", "0");
    insert_env_if_absent(env, "PANVK_CMD_POOL_AUTOTRIM", "1");
    insert_env_if_absent(env, "PANVK_CMD_POOL_AUTOTRIM_WINDOW", "0");
    insert_env_if_absent(env, "PANVK_TLS_SPARSE", "1");
    insert_env_if_absent(env, "PANVK_TLS_FREE_OLD", "1");
    insert_env_if_absent(env, "PANVK_TLS_SHRINK_MS", "1000");
    insert_env_if_absent(env, "PANVK_MEM_BUDGET", "honest");
    insert_env_if_absent(env, "PANVK_MEM_BUDGET_PRESSURE", "1");
    if let Some((reserve_mib, headroom_mib)) =
        host_total_ram_mib.and_then(recommended_panvk_mem_budget_mib)
    {
        insert_env_if_absent(env, "PANVK_MEM_BUDGET_RESERVE_MB", reserve_mib.to_string());
        insert_env_if_absent(
            env,
            "PANVK_MEM_BUDGET_HEADROOM_MB",
            headroom_mib.to_string(),
        );
    }
    if let Some((min_mib, max_mib)) =
        host_total_ram_mib.and_then(recommended_mali_dmaheap_budget_mib)
    {
        insert_env_if_absent(env, "LUNET_VK_DMAHEAP_MIN_MB", min_mib.to_string());
        insert_env_if_absent(env, "LUNET_VK_DMAHEAP_MAX_MB", max_mib.to_string());
    }
}

fn dxvk(
    env: &mut Vec<(String, String)>,
    tier: GpuTier,
    workers: usize,
    host_total_ram_mib: Option<u64>,
) {
    let compiler_threads = workers.to_string();
    let existing_dxvk = env
        .iter()
        .rev()
        .find(|(k, _)| k == "DXVK_CONFIG")
        .map(|(_, v)| v.as_str());
    let vram_mib_str = host_total_ram_mib
        .and_then(recommended_dxvk_vram_budget_mib)
        .map(|mib| mib.to_string());
    let mut dxvk_defaults: Vec<(&str, &str)> = vec![
        ("dxvk.numCompilerThreads", compiler_threads.as_str()),
        ("dxvk.numShaderCompilerThreads", compiler_threads.as_str()),
        ("dxvk.allowFse", "False"),
        ("dxvk.enableGraphicsPipelineLibrary", "Auto"),
        // Match the 3-5 host-export pool buffers for smoother CPU/FEX <-> GPU pipeline
        // overlap without serializing frames on mobile TBDR GPUs.
        ("dxgi.maxFrameLatency", "3"),
    ];
    if tier.supports_local_guest() {
        // Keep tilerMode on DXVK's Auto setting. The compositor paces mobile scanout.
        dxvk_defaults.push(("d3d11.relaxedBarriers", "True"));
        dxvk_defaults.push(("d3d11.relaxedGraphicsBarriers", "True"));
        dxvk_defaults.push(("dxgi.syncInterval", "0"));
        dxvk_defaults.push(("dxvk.enableImplicitResolves", "True"));
        dxvk_defaults.push(("dxvk.enableUnifiedImageLayouts", "True"));
        dxvk_defaults.push(("dxvk.latencySleep", "False"));
    }
    if let Some(ref vram) = vram_mib_str {
        dxvk_defaults.push(("dxgi.maxDeviceMemory", vram.as_str()));
        dxvk_defaults.push(("dxgi.maxSharedMemory", vram.as_str()));
        dxvk_defaults.push(("d3d9.maxAvailableMemory", vram.as_str()));
    }
    let merged_dxvk = merge_dxvk_config(existing_dxvk, &dxvk_defaults);
    merge_env(env, vec![("DXVK_CONFIG".to_owned(), merged_dxvk)]);
    insert_env_if_absent(env, "DXVK_LOG_PATH", "none");
}

fn fex(env: &mut Vec<(String, String)>, preset: TranslatorPreset, topo: &CpuTopology) {
    insert_env_if_absent(env, "FEX_DISABLETELEMETRY", "1");
    insert_env_if_absent(env, "FEX_SILENTLOG", "1");
    if preset == TranslatorPreset::Default {
        for (k, v) in [
            ("FEX_MULTIBLOCK", "1"),
            ("FEX_SMALLTSCSCALE", "1"),
            ("FEX_X87REDUCEDPRECISION", "1"),
            ("FEX_VECTORTSOENABLED", "0"),
            ("FEX_MEMCPYSETTSOENABLED", "0"),
            ("FEX_HALFBARRIERTSOENABLED", "0"),
            ("FEX_MAXINST", "5000"),
            ("FEX_VOLATILEMETADATA", "1"),
            ("FEX_MONOHACKS", "1"),
            ("FEX_DYNAMICL1CACHE", "0"),
        ] {
            insert_env_if_absent(env, k, v);
        }
        if topo.clusters.len() > 1 {
            // Hide heterogeneous big.LITTLE hybrid topology from Windows games on Dimensity
            // and Snapdragon SoCs so game thread schedulers do not mis-classify P/E cores.
            insert_env_if_absent(env, "FEX_HIDEHYBRID", "1");
        }
    }
}
