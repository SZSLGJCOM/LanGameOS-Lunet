//! Guest launch budgets derived from host memory and CPU frequency clusters.
//! Android owns the live ADPF sampling and cap hysteresis.

/// Parse `MemTotal` (MiB) from Linux `/proc/meminfo` text.
pub fn parse_meminfo_total_mib(content: &str) -> Option<u64> {
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            let kib: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return (kib >= 1024).then_some(kib / 1024);
        }
    }
    None
}

/// Recommended conservative UMA VRAM budget (MiB) for DXVK (`dxgi.maxDeviceMemory`,
/// `dxgi.maxSharedMemory`, `d3d9.maxAvailableMemory`) on shared-memory Android phones.
///
/// Mobile Vulkan drivers (PanVK / Turnip) advertise almost all system RAM as device-local heap,
/// which causes Unity / UE / indie texture streamers to over-commit until Android's `lmkd` kills
/// the session. Budgeting ~35% of physical RAM (rounded to 256 MiB, clamped to `1536..=6144` MiB)
/// keeps headroom for Android, Steam/CEF, FEX JIT caches and Wine without rejecting allocations.
pub fn recommended_dxvk_vram_budget_mib(total_ram_mib: u64) -> Option<u64> {
    if total_ram_mib < 2048 {
        return None;
    }
    let raw = (total_ram_mib * 35) / 100;
    let rounded = (raw / 256) * 256;
    Some(rounded.clamp(1536, 6144))
}

/// Conservative UMA VRAM budget `(device_mib, shared_mib)` for Mali VendorBridge
/// (`LUNET_VK_BRIDGE=1`), where BC1-BC7 textures decompress to uncompressed RGBA8 (~4-8x
/// physical RAM amplification). Reporting ~7% device / ~5% shared RAM (e.g. `768 / 512` MiB
/// on 12 GB phones) prevents UE4/UE5 and Unity texture streamers from exhausting UMA RAM and
/// tripping Android `lmkd`.
pub fn recommended_vk_bridge_vram_budget_mib(total_ram_mib: u64) -> Option<(u64, u64)> {
    if total_ram_mib < 2048 {
        return None;
    }
    let dev = (((total_ram_mib * 7) / 100) / 128) * 128;
    let shared = (((total_ram_mib * 5) / 100) / 128) * 128;
    Some((dev.clamp(512, 1024), shared.clamp(384, 512)))
}

/// UMA VRAM budget `(device_mib, shared_mib)` for native Mali PanVK D3D12 (VKD3D-Proton 3.1 +
/// DXVK 3.x), where PanVK advertises ~8.4 GiB device-local heap on 12 GB phones and OEM GPU
/// monitors (e.g. MIUI `MIUIScout`) SIGKILL over-allocating apps while `<= 768 MiB` starves
/// D3D12 resource pools. Reporting `1536 / 1024` MiB on 12 GB phones keeps headroom without
/// thrashing D3D12 allocators.
pub fn recommended_mali_panvk_d3d12_vram_budget_mib(total_ram_mib: u64) -> Option<(u64, u64)> {
    if total_ram_mib < 2048 {
        return None;
    }
    let dev = (((total_ram_mib * 14) / 100) / 256) * 256;
    let shared = (((total_ram_mib * 9) / 100) / 256) * 256;
    Some((dev.clamp(1024, 2048), shared.clamp(768, 1536)))
}

/// Reserve space for Android, Steam and the guest in PanVK's reported heap budget.
/// Positive headroom would raise the reported limit even under memory pressure.
pub fn recommended_panvk_mem_budget_mib(total_ram_mib: u64) -> Option<(u64, u64)> {
    if total_ram_mib < 4096 {
        return None;
    }
    let reserve = (((total_ram_mib * 39) / 100) / 256) * 256;
    Some((reserve.clamp(2560, 5120), 0))
}

/// Minimum allocation and total MiB routed to the DMA heap on Mali.
/// Keep large allocations split across the DMA heap and the driver's private pool.
pub fn recommended_mali_dmaheap_budget_mib(total_ram_mib: u64) -> Option<(u64, u64)> {
    if total_ram_mib >= 10_000 {
        Some((16, 2250))
    } else if total_ram_mib >= 7_000 {
        Some((16, 1400))
    } else {
        None
    }
}

/// Classification of one CPU cluster derived from `cpuinfo_max_freq`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CpuCluster {
    pub max_freq_khz: u64,
    pub cores: Vec<u32>,
}

/// Heterogeneous CPU topology parsed from Linux cpufreq sysfs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CpuTopology {
    /// Clusters ordered from fastest (Prime/Big) to slowest (Little).
    pub clusters: Vec<CpuCluster>,
}

impl CpuTopology {
    /// Build a topology from `(cpu_index, max_freq_khz)` pairs.
    pub fn from_core_freqs(pairs: &[(u32, u64)]) -> Self {
        let mut by_freq: std::collections::BTreeMap<u64, Vec<u32>> =
            std::collections::BTreeMap::new();
        for &(cpu, khz) in pairs {
            if khz > 0 {
                by_freq.entry(khz).or_default().push(cpu);
            }
        }
        let clusters = by_freq
            .into_iter()
            .rev()
            .map(|(max_freq_khz, mut cores)| {
                cores.sort_unstable();
                cores.dedup();
                CpuCluster {
                    max_freq_khz,
                    cores,
                }
            })
            .collect();
        Self { clusters }
    }

    pub fn total_cores(&self) -> usize {
        core_count(&self.clusters)
    }

    // A small frequency spread is insufficient evidence of an efficiency cluster.
    // Keep all cores in that case, including on all-big designs.
    fn fast_clusters(&self) -> &[CpuCluster] {
        let Some((slowest, faster)) = self.clusters.split_last() else {
            return &[];
        };
        let top = self.clusters[0].max_freq_khz;
        if slowest.max_freq_khz.saturating_mul(10) < top.saturating_mul(7)
            && core_count(faster) >= 4
        {
            faster
        } else {
            &self.clusters
        }
    }

    /// Leave the slowest cluster to Android when at least four faster cores remain.
    pub fn performance_cores(&self) -> Vec<u32> {
        core_ids(self.fast_clusters(), self.clusters.len())
    }

    /// Battery mode can spare the prime cluster if three middle cores remain.
    pub fn cool_performance_cores(&self) -> Vec<u32> {
        let fast = self.fast_clusters();
        if fast.len() < self.clusters.len() && core_count(&fast[1..]) >= 3 {
            return core_ids(&fast[1..], self.clusters.len());
        }
        core_ids(fast, self.clusters.len())
    }

    /// Format a `WINE_CPU_TOPOLOGY` value (`"<count>:<c0>,<c1>,..."`) for the given core list.
    pub fn format_wine_cpu_topology(cores: &[u32]) -> Option<String> {
        if cores.is_empty() {
            return None;
        }
        let list = cores
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        Some(format!("{}:{list}", cores.len()))
    }

    /// Bitmask for `sched_setaffinity` / `taskset` (cores 0..64).
    pub fn affinity_mask(cores: &[u32]) -> Option<u64> {
        let mut mask = 0u64;
        for &c in cores {
            if c < 64 {
                mask |= 1u64 << c;
            }
        }
        (mask != 0).then_some(mask)
    }

    /// Leave cores available for gameplay and presentation during shader compilation.
    pub fn recommended_dxvk_compiler_threads(&self) -> usize {
        (core_count(self.fast_clusters()) / 2).clamp(2, 4)
    }
}

fn core_count(clusters: &[CpuCluster]) -> usize {
    clusters.iter().map(|c| c.cores.len()).sum()
}

fn core_ids(clusters: &[CpuCluster], total_clusters: usize) -> Vec<u32> {
    let mut ids: Vec<_> = clusters.iter().flat_map(|c| &c.cores).copied().collect();
    // Preserve the order of the full Wine topology. Subsets use ascending CPU IDs.
    if clusters.len() < total_clusters {
        ids.sort_unstable();
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_topology_handles_big_little_and_all_big_core_socs() {
        // Classic 1+3+4 (e.g. Snapdragon 8 Gen 2 / Dimensity 9000).
        let big_little = CpuTopology::from_core_freqs(&[
            (0, 1_800_000),
            (1, 1_800_000),
            (2, 1_800_000),
            (3, 1_800_000),
            (4, 2_850_000),
            (5, 2_850_000),
            (6, 2_850_000),
            (7, 3_200_000),
        ]);
        assert_eq!(big_little.clusters.len(), 3);
        assert_eq!(big_little.performance_cores(), vec![4, 5, 6, 7]);
        assert_eq!(
            CpuTopology::format_wine_cpu_topology(&big_little.performance_cores()).as_deref(),
            Some("4:4,5,6,7")
        );
        assert_eq!(CpuTopology::affinity_mask(&[4, 5, 6, 7]), Some(0b1111_0000));

        // All-big-core (e.g. Dimensity 9400: 1x X925 + 3x X4 + 4x A720 @ 2.4+ GHz).
        let all_big = CpuTopology::from_core_freqs(&[
            (0, 2_400_000),
            (1, 2_400_000),
            (2, 2_400_000),
            (3, 2_400_000),
            (4, 3_300_000),
            (5, 3_300_000),
            (6, 3_300_000),
            (7, 3_400_000),
        ]);
        // At or above the 70% cutoff Wine retains the whole topology.
        assert_eq!(all_big.performance_cores(), [7, 4, 5, 6, 0, 1, 2, 3]);
        assert_eq!(big_little.recommended_dxvk_compiler_threads(), 2);
        assert_eq!(all_big.recommended_dxvk_compiler_threads(), 4);
        assert_eq!(CpuTopology::default().recommended_dxvk_compiler_threads(), 2);
    }

    #[test]
    fn uma_vram_budget_scales_conservatively_across_android_ram_tiers() {
        assert_eq!(recommended_dxvk_vram_budget_mib(1024), None);
        assert_eq!(recommended_dxvk_vram_budget_mib(4096), Some(1536));
        assert_eq!(recommended_dxvk_vram_budget_mib(6144), Some(2048));
        assert_eq!(recommended_dxvk_vram_budget_mib(8192), Some(2816));
        assert_eq!(recommended_dxvk_vram_budget_mib(12288), Some(4096));
        assert_eq!(recommended_dxvk_vram_budget_mib(16384), Some(5632));
        assert_eq!(recommended_dxvk_vram_budget_mib(24576), Some(6144));
        assert_eq!(
            parse_meminfo_total_mib("MemTotal:       11845632 kB\nMemFree: 500000 kB\n"),
            Some(11568)
        );
        assert_eq!(parse_meminfo_total_mib("MemFree: 500 kB\n"), None);
    }

    #[test]
    fn vk_bridge_vram_budget_scales_conservatively() {
        assert_eq!(recommended_vk_bridge_vram_budget_mib(1024), None);
        assert_eq!(recommended_vk_bridge_vram_budget_mib(8192), Some((512, 384)));
        assert_eq!(recommended_vk_bridge_vram_budget_mib(11444), Some((768, 512)));
        assert_eq!(recommended_vk_bridge_vram_budget_mib(16384), Some((1024, 512)));
    }

    #[test]
    fn mali_panvk_d3d12_vram_budget_scales_across_ram_tiers() {
        assert_eq!(recommended_mali_panvk_d3d12_vram_budget_mib(1024), None);
        assert_eq!(recommended_mali_panvk_d3d12_vram_budget_mib(8192), Some((1024, 768)));
        assert_eq!(recommended_mali_panvk_d3d12_vram_budget_mib(11444), Some((1536, 1024)));
        assert_eq!(recommended_mali_panvk_d3d12_vram_budget_mib(12288), Some((1536, 1024)));
        assert_eq!(recommended_mali_panvk_d3d12_vram_budget_mib(16384), Some((2048, 1280)));
    }

    #[test]
    fn cool_performance_cores_offloads_prime_core_on_three_cluster_socs() {
        let freqs = [
            (0, 1_800_000),
            (1, 1_800_000),
            (2, 1_800_000),
            (3, 1_800_000),
            (4, 2_850_000),
            (5, 2_850_000),
            (6, 2_850_000),
            (7, 3_050_000),
        ];
        let topo = CpuTopology::from_core_freqs(&freqs);
        assert_eq!(topo.performance_cores(), vec![4, 5, 6, 7]);
        assert_eq!(topo.cool_performance_cores(), vec![4, 5, 6]);

        let all_big = [
            (0, 2_400_000),
            (1, 2_400_000),
            (2, 2_400_000),
            (3, 2_400_000),
            (4, 2_850_000),
            (5, 2_850_000),
            (6, 2_850_000),
            (7, 3_250_000),
        ];
        let big_topo = CpuTopology::from_core_freqs(&all_big);
        let mut big_cores = big_topo.cool_performance_cores();
        big_cores.sort_unstable();
        assert_eq!(big_cores, vec![0, 1, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn recommended_panvk_mem_budget_scales_with_device_ram() {
        assert_eq!(recommended_panvk_mem_budget_mib(3072), None);
        assert_eq!(recommended_panvk_mem_budget_mib(8_192), Some((3_072, 0)));
        // Redmi K50 Pro (~11980 MiB usable / 12 GiB nominal) matches 4608/0 honest reserve.
        assert_eq!(recommended_panvk_mem_budget_mib(11_980), Some((4_608, 0)));
        assert_eq!(recommended_panvk_mem_budget_mib(12_288), Some((4_608, 0)));
        assert_eq!(recommended_panvk_mem_budget_mib(16_384), Some((5_120, 0)));
    }

    #[test]
    fn recommended_mali_dmaheap_budget_scales_with_device_ram() {
        assert_eq!(recommended_mali_dmaheap_budget_mib(6_144), None);
        assert_eq!(recommended_mali_dmaheap_budget_mib(7_680), Some((16, 1400)));
        assert_eq!(recommended_mali_dmaheap_budget_mib(11_980), Some((16, 2250)));
        assert_eq!(recommended_mali_dmaheap_budget_mib(16_384), Some((16, 2250)));
    }
}
