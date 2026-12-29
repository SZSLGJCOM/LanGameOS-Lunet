//! Ask the Steam UI to release cold anonymous pages under memory pressure while
//! a game runs. Back off during heavy swap-in and prefetch on return to Steam.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Real-time signal shared with `scripts/lunet-vfs/liblunet-vfs.c` (`LUNET_MEMGUARD_SIGNAL`).
pub const MEMGUARD_SIGNAL: i32 = 62;

/// Polling cadence inside the guest session event loop.
pub const TICK_INTERVAL_MS: u64 = 2_000;

/// Minimum resident set size (KiB) before a hidden UI process is considered worth paging out.
const MIN_RECLAIM_RSS_KIB: u64 = 16 * 1024;

/// Minimum free swap/zRAM headroom (KiB) required before issuing `MADV_PAGEOUT`.
const MIN_SWAP_FREE_KIB: u64 = 256 * 1024;

/// Keep the original 4 KiB-device threshold, also on 16 KiB kernels.
const THRASH_KIB_PER_SEC: u64 = 10_000;
/// The VFS signal handler rounds smaller requests up to 4 MiB.
const MIN_ADVICE_KIB: u64 = 4 * 1024;

/// Backoff duration (ms) when swap-in thrashing is observed.
const THRASH_BACKOFF_MS: u64 = 15_000;

/// Grace window (ms) after game start before soft-floor pageout begins (hard floor acts immediately).
const GAME_START_GRACE_MS: u64 = 4_000;

/// Rapid available-RAM drop (KiB) over a single tick that triggers early pageout.
const RAPID_DROP_KIB: u64 = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemSnapshot {
    pub total_kib: u64,
    pub avail_kib: u64,
    pub swap_total_kib: u64,
    pub swap_free_kib: u64,
    pub pswpin_pages: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestProc {
    pub pid: i32,
    pub start_ticks: u64,
    pub comm: String,
    pub rss_kib: u64,
    pub is_game: bool,
    pub is_reclaimable_ui: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemGuardOp {
    PageOut,
    WillNeed,
}

impl MemGuardOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PageOut => "pageout",
            Self::WillNeed => "willneed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemGuardAction {
    pub pid: i32,
    pub start_ticks: u64,
    pub comm: String,
    pub op: MemGuardOp,
    pub budget_kib: u64,
    pub rss_kib: u64,
}

/// Parse `MemTotal`, `MemAvailable`, `SwapTotal`, `SwapFree` from `/proc/meminfo` and
/// `pswpin` from `/proc/vmstat`.
pub fn parse_meminfo_and_vmstat(meminfo: &str, vmstat: &str) -> Option<MemSnapshot> {
    let mut total_kib = None;
    let mut avail_kib = None;
    let mut swap_total_kib = 0u64;
    let mut swap_free_kib = 0u64;
    for line in meminfo.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else { continue };
        let Some(val) = parts.next().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        match key {
            "MemTotal:" => total_kib = Some(val),
            "MemAvailable:" => avail_kib = Some(val),
            "SwapTotal:" => swap_total_kib = val,
            "SwapFree:" => swap_free_kib = val,
            _ => {}
        }
    }
    let pswpin_pages = vmstat
        .lines()
        .find_map(|line| line.strip_prefix("pswpin ")?.trim().parse::<u64>().ok())
        .unwrap_or(0);
    Some(MemSnapshot {
        total_kib: total_kib?,
        avail_kib: avail_kib?,
        swap_total_kib,
        swap_free_kib,
        pswpin_pages,
    })
}

/// Parse `VmRSS:` (KiB) from `/proc/<pid>/status`.
pub fn parse_status_vm_rss_kib(status: &str) -> Option<u64> {
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            return rest.split_whitespace().next()?.parse::<u64>().ok();
        }
    }
    None
}

/// Classify a guest process into `(is_game, is_reclaimable_ui)`.
///
/// Only Steam client / CEF processes are eligible for `MADV_PAGEOUT`; active games, Wine,
/// FEX, Xwayland, and host sidecars are never paged out.
pub fn classify_guest_proc(comm: &str, cmdline: &str) -> (bool, bool) {
    let comm_l = comm.trim().to_ascii_lowercase();
    let cmd_l = cmdline.to_ascii_lowercase();

    // NativeDirect runs ld.so --argv0 <guest name> <host binary>. Other
    // arguments can refer to Steam libraries even in an active game.
    let mut args = cmd_l.split('\0');
    let first = args.next().unwrap_or_default();
    let program = if first.ends_with("ld-linux-aarch64.so.1") || first.ends_with("liblunet-native-exec.so") {
        args.find(|arg| *arg == "--argv0").and_then(|_| args.nth(1)).unwrap_or(first)
    } else {
        first
    };
    let is_reclaimable_ui = matches!(comm_l.as_str(), "steam" | "steamwebhelper")
        || program.ends_with("/steamwebhelper")
        || program.ends_with("/steamrtarm64/steam");
    if is_reclaimable_ui {
        return (false, true);
    }

    // Steam's D3D probes start Wine at sign-in. Daemons can outlive the game.
    let helper = |name: &str| matches!(name,
        "fexserver" | "wineserver" | "wineboot" | "wineboot.exe" | "steam.exe"
        | "d3ddriverquery.exe" | "d3ddriverquery64.exe" | "lunet-steam-agent.exe"
        | "services.exe" | "winedevice.exe" | "plugplay.exe" | "svchost.exe"
        | "rpcss.exe" | "explorer.exe" | "tabtip.exe" | "conhost.exe"
    );
    let is_helper_exe = helper(&comm_l) || cmd_l.split('\0').any(|arg| {
        helper(arg.trim_matches('"').rsplit(['/', '\\']).next().unwrap_or_default())
    });

    let is_game = !is_helper_exe
        && (cmd_l.contains(".exe")
            || comm_l.ends_with(".exe")
            || comm_l.starts_with("wine")
            || comm_l.contains("fex")
            || comm_l.contains("box64")
            || cmd_l.contains("lunet-wine")
            || cmd_l.contains("steamapps/common/"));

    (is_game, false)
}

#[derive(Debug, Default)]
struct Reclaim {
    last_ms: u64,
    misses: u8,
}

#[derive(Debug)]
pub struct MemoryGuard {
    page_kib: u64,
    prev_sample: Option<(u64, u64, u64)>, // (now_ms, avail_kib, pswpin_pages)
    thrash_backoff_until_ms: u64,
    game_active_since_ms: Option<u64>,
    game_idle_ticks: u32,
    reclaimed: BTreeMap<(i32, u64), Reclaim>,
}

impl MemoryGuard {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::with_page_bytes(4096).unwrap()
    }

    pub fn with_page_bytes(bytes: u64) -> Option<Self> {
        if !bytes.is_power_of_two() || !(4096..=65536).contains(&bytes) {
            return None;
        }
        Some(Self {
            page_kib: bytes / 1024,
            prev_sample: None,
            thrash_backoff_until_ms: 0,
            game_active_since_ms: None,
            game_idle_ticks: 0,
            reclaimed: BTreeMap::new(),
        })
    }

    /// Advice accepted by the kernel need not change residency. Only adjust a
    /// future budget after an acknowledged operation on the same process.
    pub fn observe_pageout(&mut self, action: &MemGuardAction, after: &GuestProc) {
        if action.op != MemGuardOp::PageOut || after.rss_kib == 0
            || (action.pid, action.start_ticks) != (after.pid, after.start_ticks)
        {
            return;
        }
        if let Some(info) = self.reclaimed.get_mut(&(action.pid, action.start_ticks)) {
            let drop_kib = action.rss_kib.saturating_sub(after.rss_kib);
            info.misses = if drop_kib < MIN_ADVICE_KIB.min(action.budget_kib / 4) {
                info.misses.saturating_add(1)
            } else {
                0
            };
        }
    }

    pub fn dispatch_failed(&mut self, action: &MemGuardAction) {
        if action.op == MemGuardOp::PageOut {
            self.reclaimed.remove(&(action.pid, action.start_ticks));
        }
    }

    /// Evaluate the current memory snapshot and guest process table, returning zero or more
    /// `MADV_PAGEOUT` / `MADV_WILLNEED` actions to dispatch via `liblunet-vfs.so`.
    pub fn tick(
        &mut self,
        now_ms: u64,
        snap: &MemSnapshot,
        procs: &[GuestProc],
    ) -> Vec<MemGuardAction> {
        let mut actions = Vec::new();
        if snap.total_kib < 2 * 1024 * 1024 {
            return actions;
        }

        // Compute available RAM drop and swap-in thrash rate relative to previous tick.
        let mut rapid_drop = false;
        if let Some((prev_ms, prev_avail, prev_pswpin)) = self.prev_sample {
            let dt_ms = now_ms.saturating_sub(prev_ms);
            if dt_ms >= 500 {
                let delta_in = snap.pswpin_pages.saturating_sub(prev_pswpin);
                let kib = delta_in.saturating_mul(self.page_kib);
                if u128::from(kib) * 1_000 > u128::from(THRASH_KIB_PER_SEC) * u128::from(dt_ms) {
                    self.thrash_backoff_until_ms = now_ms.saturating_add(THRASH_BACKOFF_MS);
                }
            }
            if prev_avail.saturating_sub(snap.avail_kib) >= RAPID_DROP_KIB {
                rapid_drop = true;
            }
        }
        self.prev_sample = Some((now_ms, snap.avail_kib, snap.pswpin_pages));

        // Prune exited PIDs from tracking.
        let alive: BTreeSet<_> = procs.iter().map(|p| (p.pid, p.start_ticks)).collect();
        self.reclaimed.retain(|key, _| alive.contains(key));

        let soft_floor_kib = ((snap.total_kib * 26) / 100).clamp(1536 * 1024, 3200 * 1024);
        let hard_floor_kib = ((snap.total_kib * 16) / 100).clamp(1024 * 1024, 2048 * 1024);
        let game_active = procs.iter().any(|p| p.is_game);

        if game_active {
            self.game_idle_ticks = 0;
            let active_since = *self.game_active_since_ms.get_or_insert(now_ms);
            let under_hard = snap.avail_kib < hard_floor_kib;
            let under_soft = snap.avail_kib < soft_floor_kib
                || (rapid_drop && snap.avail_kib < soft_floor_kib.saturating_add(512 * 1024));

            if !under_hard && now_ms.saturating_sub(active_since) < GAME_START_GRACE_MS {
                return actions;
            }
            if !under_soft && !under_hard {
                return actions;
            }
            if now_ms < self.thrash_backoff_until_ms || snap.swap_free_kib < MIN_SWAP_FREE_KIB {
                return actions;
            }

            let cooldown_ms = if under_hard { 6_000 } else { 12_000 };
            let max_targets = if under_hard { 4 } else { 2 };
            let base_budget = if under_hard { 512 * 1024 } else { 256 * 1024 };
            let mut remaining = snap.swap_free_kib.saturating_sub(MIN_SWAP_FREE_KIB);

            let mut candidates: Vec<&GuestProc> = procs
                .iter()
                .filter(|p| p.is_reclaimable_ui && p.rss_kib >= MIN_RECLAIM_RSS_KIB)
                .filter(|p| {
                    self.reclaimed.get(&(p.pid, p.start_ticks)).is_none_or(|info| {
                        let cooldown = if info.misses >= 2 { cooldown_ms * 3 } else { cooldown_ms };
                        now_ms.saturating_sub(info.last_ms) >= cooldown
                    })
                })
                .collect();
            candidates.sort_by(|a, b| b.rss_kib.cmp(&a.rss_kib).then_with(|| a.pid.cmp(&b.pid)));

            for proc in candidates.into_iter().take(max_targets) {
                if remaining < MIN_ADVICE_KIB {
                    break;
                }
                let info = self.reclaimed.entry((proc.pid, proc.start_ticks)).or_default();
                info.last_ms = now_ms;
                let target = if info.misses >= 2 { base_budget / 4 } else { base_budget };
                let budget_kib = remaining.min(proc.rss_kib).min(target);
                remaining -= budget_kib;
                actions.push(MemGuardAction {
                    pid: proc.pid,
                    start_ticks: proc.start_ticks,
                    comm: proc.comm.clone(),
                    op: MemGuardOp::PageOut,
                    budget_kib,
                    rss_kib: proc.rss_kib,
                });
            }
        } else {
            self.game_active_since_ms = None;
            self.game_idle_ticks = self.game_idle_ticks.saturating_add(1);
            // Once the game has stayed exited for 2 ticks (~4 s) and RAM is healthy, warm back
            // previously paged-out Steam/CEF processes so Big Picture resumes smoothly.
            if self.game_idle_ticks >= 2
                && now_ms >= self.thrash_backoff_until_ms
                && !self.reclaimed.is_empty()
                && snap.avail_kib >= (soft_floor_kib * 75) / 100
            {
                let mut restore_pids: Vec<&GuestProc> = procs
                    .iter()
                    .filter(|p| p.is_reclaimable_ui && self.reclaimed.contains_key(&(p.pid, p.start_ticks)))
                    .collect();
                restore_pids.sort_by_key(|p| p.pid);
                for proc in restore_pids {
                    actions.push(MemGuardAction {
                        pid: proc.pid,
                        start_ticks: proc.start_ticks,
                        comm: proc.comm.clone(),
                        op: MemGuardOp::WillNeed,
                        budget_kib: 512 * 1024,
                        rss_kib: proc.rss_kib,
                    });
                }
                self.reclaimed.clear();
            }
        }

        actions
    }
}

/// Write the command file read by `liblunet-vfs.so`'s `LUNET_MEMGUARD_SIGNAL` handler.
pub fn write_cmd_file(runtime_dir: &Path, action: &MemGuardAction) -> std::io::Result<PathBuf> {
    let ack_path = runtime_dir.join(format!("memguard.{}.ack", action.pid));
    let _ = std::fs::remove_file(&ack_path);
    let tmp_path = runtime_dir.join(format!("memguard.{}.cmd.tmp", action.pid));
    let cmd_path = runtime_dir.join(format!("memguard.{}.cmd", action.pid));
    let body = format!("{} {}\n", action.op.as_str(), action.budget_kib);
    std::fs::write(&tmp_path, body)?;
    std::fs::rename(&tmp_path, &cmd_path)?;
    Ok(cmd_path)
}

/// Counts accepted advice ranges only, not physical bytes freed.
pub fn advised_kib(text: &str, op: MemGuardOp) -> Option<u64> {
    let mut parts = text.split_whitespace();
    if parts.next()? != "ok" || parts.next()? != op.as_str() {
        return None;
    }
    let amount = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some(amount)
}

/// Read and remove a previous ack file written by `liblunet-vfs.so`.
pub fn read_and_clear_ack(runtime_dir: &Path, pid: i32) -> Option<String> {
    let ack_path = runtime_dir.join(format!("memguard.{pid}.ack"));
    let text = std::fs::read_to_string(&ack_path).ok()?;
    let _ = std::fs::remove_file(&ack_path);
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

#[cfg(any(target_os = "android", target_os = "linux"))]
pub fn read_system_snapshot() -> Option<MemSnapshot> {
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
    let vmstat = std::fs::read_to_string("/proc/vmstat").unwrap_or_default();
    parse_meminfo_and_vmstat(&meminfo, &vmstat)
}

// Field 22, after the last ')' in comm. Whitespace and ')' are legal in comm.
fn parse_start_ticks(stat: &str) -> Option<u64> {
    stat.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse().ok()
}

pub fn start_ticks(pid: i32) -> Option<u64> {
    parse_start_ticks(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

// An older VFS, or a process still running its constructors, can map the shim without
// installing its handler. Uncaught signal 62 terminates Steam (shell exit 190).
pub fn catches_memguard_signal(status: &str) -> bool {
    status
        .lines()
        .find_map(|line| line.strip_prefix("SigCgt:"))
        .and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok())
        .is_some_and(|mask| mask & (1u64 << (MEMGUARD_SIGNAL - 1)) != 0)
}

pub fn memguard_target_ready(status: &str, maps: &str) -> bool {
    catches_memguard_signal(status) && maps.contains("liblunet-vfs.so")
}

#[cfg(any(target_os = "android", target_os = "linux"))]
pub fn scan_guest_procs() -> Vec<GuestProc> {
    use std::os::unix::fs::MetadataExt;
    let Ok(self_meta) = std::fs::metadata("/proc/self") else {
        return Vec::new();
    };
    let my_uid = self_meta.uid();
    let my_pid = std::process::id() as i32;
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid_str) = name.to_str() else { continue };
        let Ok(pid) = pid_str.parse::<i32>() else { continue };
        if pid <= 1 || pid == my_pid {
            continue;
        }
        let proc_dir = entry.path();
        let Ok(meta) = std::fs::metadata(&proc_dir) else { continue };
        if meta.uid() != my_uid {
            continue;
        }
        let Ok(comm_raw) = std::fs::read_to_string(proc_dir.join("comm")) else {
            continue;
        };
        let comm = comm_raw.trim().to_owned();
        let cmdline_bytes = std::fs::read(proc_dir.join("cmdline")).unwrap_or_default();
        let cmdline = String::from_utf8_lossy(&cmdline_bytes);
        let (is_game, is_reclaimable_ui) = classify_guest_proc(&comm, &cmdline);
        if !is_game && !is_reclaimable_ui {
            continue;
        }
        let Some(start_ticks) = start_ticks(pid) else { continue };
        let status = std::fs::read_to_string(proc_dir.join("status")).unwrap_or_default();
        // Only read a process's full memory map if we are about to signal it.
        if is_reclaimable_ui && !catches_memguard_signal(&status) {
            continue;
        }
        let rss_kib = parse_status_vm_rss_kib(&status).unwrap_or(0);
        out.push(GuestProc {
            pid,
            start_ticks,
            comm,
            rss_kib,
            is_game,
            is_reclaimable_ui,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k50_snap(avail_mib: u64, swap_free_mib: u64, pswpin_pages: u64) -> MemSnapshot {
        MemSnapshot {
            total_kib: 11_980 * 1024,
            avail_kib: avail_mib * 1024,
            swap_total_kib: 8_388 * 1024,
            swap_free_kib: swap_free_mib * 1024,
            pswpin_pages,
        }
    }

    fn sample_procs(game_running: bool) -> Vec<GuestProc> {
        let mut v = vec![
            GuestProc {
                pid: 100,
                start_ticks: 10,
                comm: "steam".into(),
                rss_kib: 300 * 1024,
                is_game: false,
                is_reclaimable_ui: true,
            },
            GuestProc {
                pid: 101,
                start_ticks: 11,
                comm: "steamwebhelper".into(),
                rss_kib: 520 * 1024,
                is_game: false,
                is_reclaimable_ui: true,
            },
            GuestProc {
                pid: 102,
                start_ticks: 12,
                comm: "steamwebhelper".into(),
                rss_kib: 210 * 1024,
                is_game: false,
                is_reclaimable_ui: true,
            },
        ];
        if game_running {
            v.push(GuestProc {
                pid: 200,
                start_ticks: 20,
                comm: "nightreign.exe".into(),
                rss_kib: 3_600 * 1024,
                is_game: true,
                is_reclaimable_ui: false,
            });
        }
        v
    }

    #[test]
    fn parses_proc_meminfo_vmstat_and_status() {
        let meminfo = "\
MemTotal:       12267520 kB
MemFree:          400000 kB
MemAvailable:    2400000 kB
SwapTotal:       8589932 kB
SwapFree:        4100000 kB
";
        let vmstat = "nr_free_pages 100000\npswpin 42190\npswpout 91234\n";
        let snap = parse_meminfo_and_vmstat(meminfo, vmstat).expect("snapshot");
        assert_eq!(snap.total_kib, 12_267_520);
        assert_eq!(snap.avail_kib, 2_400_000);
        assert_eq!(snap.swap_total_kib, 8_589_932);
        assert_eq!(snap.swap_free_kib, 4_100_000);
        assert_eq!(snap.pswpin_pages, 42_190);

        let status = "Name:\tsteamwebhelper\nVmPeak:\t1234567 kB\nVmRSS:\t  543210 kB\n";
        assert_eq!(parse_status_vm_rss_kib(status), Some(543_210));
    }

    #[test]
    fn mapped_vfs_without_a_caught_memguard_signal_is_not_a_target() {
        let maps = "7000-8000 r-xp 00000000 00:01 123 /app/lib/arm64/liblunet-vfs.so\n";
        let armed = "Name:\tsteam\nSigCgt:\t2000000040000000\n";
        assert!(memguard_target_ready(armed, maps));
        assert!(!memguard_target_ready(armed, ""));
        for status in [
            "Name:\tsteam\nSigCgt:\t0000000040000000\n",
            "SigIgn:\t2000000000000000\nSigCgt:\t4000000000000000\n",
            "SigCgt:\tinvalid\n",
            "",
        ] {
            assert!(!memguard_target_ready(status, maps), "{status:?}");
        }
    }

    #[test]
    fn classifies_steam_ui_games_and_wine_daemons() {
        assert_eq!(classify_guest_proc("steam", "/opt/steam/steamrtarm64/steam -gamepadui"), (false, true));
        assert_eq!(
            classify_guest_proc("steamwebhelper", "/opt/steam/ubuntu12_64/steamwebhelper --type=renderer"),
            (false, true)
        );
        assert_eq!(
            classify_guest_proc("nightreign.exe", "Z:\\games\\nightreign.exe"),
            (true, false)
        );
        assert_eq!(
            classify_guest_proc("lunet-steam-age", "C:\\windows\\lunet-steam-agent.exe"),
            (false, false)
        );
        assert_eq!(classify_guest_proc("wineserver", "/opt/wine/bin/wineserver"), (false, false));
    }

    #[test]
    fn steam_probes_and_background_services_do_not_count_as_running_games() {
        for (comm, command) in [
            ("FEXServer", "/opt/lunet/fex/bin/FEXServer\0-f\0"),
            ("wineboot.exe", "C:\\windows\\system32\\wineboot.exe\0--init\0"),
            ("wine", "wine\0/opt/steam/bin/d3ddriverquery64.exe\0"),
            ("steam.exe", "C:\\Program Files (x86)\\Steam\\steam.exe\0"),
        ] {
            assert_eq!(classify_guest_proc(comm, command), (false, false), "{comm}");
        }
    }

    #[test]
    fn classifies_the_native_loader_target_without_matching_library_paths_or_game_arguments() {
        let loader = "/usr/lib/ld-linux-aarch64.so.1\0--library-path\0/opt/steam/steamrtarm64\0--argv0\0";
        let cef = format!("{loader}steamwebhelper\0/data/steam/linuxarm64/steamwebhelper\0--type=renderer\0");
        assert_eq!(classify_guest_proc("ld-linux-aarch6", &cef), (false, true));
        let game = format!("{loader}wine\0/opt/wine/bin/wine\0/game.exe\0/opt/steam/steamrtarm64/steamclient.so\0");
        assert_eq!(classify_guest_proc("wine", &game), (true, false));
        assert_eq!(classify_guest_proc("FEX", "FEX\0/steamapps/common/Platformer/game"), (true, false));
    }

    #[test]
    fn pages_out_largest_steam_procs_under_pressure_and_restores_on_exit() {
        let mut mg = MemoryGuard::new();
        let procs = sample_procs(true);

        // Soft pressure during 4 s launch grace waits before paging out.
        assert!(mg.tick(10_000, &k50_snap(2_600, 4_000, 0), &procs).is_empty());
        assert!(mg.tick(12_000, &k50_snap(2_600, 4_000, 10), &procs).is_empty());

        // Past grace: targets largest 2 UI processes first (520 MiB webhelper, 300 MiB steam).
        let acts = mg.tick(14_000, &k50_snap(2_500, 4_000, 20), &procs);
        assert_eq!(acts.len(), 2);
        assert_eq!(acts[0].pid, 101);
        assert_eq!(acts[0].op, MemGuardOp::PageOut);
        assert_eq!(acts[1].pid, 100);
        assert_eq!(acts[1].op, MemGuardOp::PageOut);

        // Next tick within 12 s cooldown picks remaining webhelper (pid 102) without repeating 101/100.
        let acts2 = mg.tick(16_000, &k50_snap(2_400, 3_800, 30), &procs);
        assert_eq!(acts2.len(), 1);
        assert_eq!(acts2[0].pid, 102);

        // Game exits: first idle tick debounces, second idle tick sends WillNeed to all 3 paged PIDs.
        let idle = sample_procs(false);
        assert!(mg.tick(18_000, &k50_snap(4_500, 5_000, 30), &idle).is_empty());
        let restore = mg.tick(20_000, &k50_snap(4_500, 5_000, 30), &idle);
        assert_eq!(restore.len(), 3);
        assert!(restore.iter().all(|a| a.op == MemGuardOp::WillNeed));

        // Subsequent idle tick is a no-op.
        assert!(mg.tick(22_000, &k50_snap(4_500, 5_000, 30), &idle).is_empty());
    }

    #[test]
    fn hard_pressure_acts_immediately_and_pswpin_thrash_backs_off() {
        let mut mg = MemoryGuard::new();
        let procs = sample_procs(true);

        // Hard floor (< 1916 MiB on 12 GB) acts immediately with up to 4 targets and 512 MiB budget.
        let acts = mg.tick(1_000, &k50_snap(1_400, 4_000, 100), &procs);
        assert_eq!(acts.len(), 3);
        assert_eq!(acts[0].budget_kib, 512 * 1024);

        // Sudden pswpin spike (+10,000 pages in 2 s = 5,000 pages/s > 2,500) pauses pageout for 15 s.
        assert!(mg.tick(3_000, &k50_snap(1_300, 4_000, 10_100), &procs).is_empty());
        assert!(mg.tick(10_000, &k50_snap(1_300, 4_000, 10_110), &procs).is_empty());

        // After 15 s backoff expires (18_000 ms), pageout resumes.
        let resumed = mg.tick(18_000, &k50_snap(1_300, 4_000, 10_120), &procs);
        assert!(!resumed.is_empty());
    }

    #[test]
    fn swap_rate_is_independent_of_page_size_and_counter_reset() {
        assert!(MemoryGuard::with_page_bytes(0).is_none());
        let active = sample_procs(true);
        for bytes in [4_096, 16_384, 65_536] {
            let mut guard = MemoryGuard::with_page_bytes(bytes).unwrap();
            let pages = 24 * 1024 * 1024 / bytes;
            guard.tick(0, &k50_snap(5_000, 3_000, 500), &active);
            assert!(guard.tick(2_000, &k50_snap(1_200, 3_000, pages + 500), &active).is_empty());
            assert!(!guard.tick(17_000, &k50_snap(1_200, 3_000, 0), &active).is_empty());
            let mut guard = MemoryGuard::with_page_bytes(bytes).unwrap();
            guard.tick(0, &k50_snap(5_000, 3_000, 500), &active);
            assert!(!guard.tick(2_000, &k50_snap(1_200, 3_000, pages / 2 + 500), &active).is_empty());
        }
    }

    #[test]
    fn advice_feedback_is_scoped_to_the_process_and_recovers_after_real_rss_change() {
        let mut guard = MemoryGuard::new();
        let mut active = sample_procs(true);
        for t in [1_000, 7_000] {
            let actions = guard.tick(t, &k50_snap(1_400, 4_000, 0), &active);
            assert_eq!(actions[0].pid, 101);
            guard.observe_pageout(&actions[0], &active[1]);
        }
        let retry = guard.tick(13_000, &k50_snap(1_400, 4_000, 0), &active);
        assert!(retry.iter().all(|a| a.pid != 101));
        let reduced = guard.tick(25_000, &k50_snap(1_400, 4_000, 0), &active);
        assert_eq!(reduced[0].budget_kib, 128 * 1024);
        active[1].rss_kib -= 32 * 1024;
        guard.observe_pageout(&reduced[0], &active[1]);
        let retry = guard.tick(31_000, &k50_snap(1_400, 4_000, 0), &active);
        assert_eq!(retry[0].budget_kib, active[1].rss_kib);
        guard.dispatch_failed(&retry[1]);
        let mut idle = sample_procs(false);
        idle[1].start_ticks += 1;
        guard.tick(33_000, &k50_snap(5_000, 4_000, 0), &idle);
        let warm = guard.tick(35_000, &k50_snap(5_000, 4_000, 0), &idle);
        assert_eq!(warm.iter().map(|a| a.pid).collect::<Vec<_>>(), vec![102]);
    }

    #[test]
    fn reject_malformed_ack_and_process_identity() {
        let op = MemGuardOp::PageOut;
        assert_eq!(advised_kib("ok pageout 0", op), Some(0));
        for bad in ["err pageout 22", "ok willneed 10", "ok pageout 5 trailing", "ok pageout -3"] {
            assert_eq!(advised_kib(bad, op), None);
        }
        assert_eq!(parse_start_ticks("9 (a b) c) S 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 775 23"), Some(775));
        assert_eq!(parse_start_ticks("9 (a b) S"), None);
    }

    #[test]
    fn pageout_budget_preserves_the_swap_reserve_across_all_targets() {
        let mut mg = MemoryGuard::new();
        let procs = sample_procs(true);
        let actions = mg.tick(1_000, &k50_snap(1_400, 600, 0), &procs);
        assert!(!actions.is_empty());
        assert!(actions.iter().map(|a| a.budget_kib).sum::<u64>() <= 344 * 1024);
        assert!(actions.iter().all(|a| a.budget_kib <= a.rss_kib));
        let mut mg = MemoryGuard::new();
        assert!(mg.tick(1_000, &k50_snap(1_400, 256, 0), &procs).is_empty());
    }

    #[test]
    fn never_warm_the_client_during_a_swap_storm() {
        let mut mg = MemoryGuard::new();
        let active = sample_procs(true);
        let idle = sample_procs(false);
        assert!(!mg.tick(1_000, &k50_snap(1_200, 3_000, 0), &active).is_empty());
        assert!(mg.tick(3_000, &k50_snap(4_500, 2_500, 100), &idle).is_empty());
        assert!(mg.tick(5_000, &k50_snap(4_500, 2_500, 8_100), &idle).is_empty());
        let warm = mg.tick(20_000, &k50_snap(4_500, 2_500, 8_200), &idle);
        assert_eq!(warm.len(), 3);
        assert!(warm.iter().all(|action| action.op == MemGuardOp::WillNeed));
    }

    #[test]
    fn skips_pageout_when_zram_swap_is_nearly_full() {
        let mut mg = MemoryGuard::new();
        let procs = sample_procs(true);
        assert!(mg.tick(1_000, &k50_snap(1_200, 100, 0), &procs).is_empty());
    }
}
