//! Performance overlay samples: frame rate, CPU, dual-SoC GPU load/clock, thermals, and memory.
//!
//! A [`Sample`] is taken every overlay tick; [`Reading::between`] turns two samples into rate
//! metrics and [`Reading::enrich_telemetry`] attaches instantaneous dual-SoC readings (Qualcomm
//! KGSL or Arm Mali/Immortalis devfreq GPU load & clock, MediaTek/Qualcomm thermal zones,
//! `/proc/meminfo`, and compositor `p95_ms`/`p99_ms`/`low1_fps`/`fps_cap` tokens). Sources, all
//! read-only:
//! * frames — the `frames=<n>` counter of the session status line (compositor frame counter),
//!   so FPS is those frames per wall-clock second; optional `dmabuf=<n>` yields a present-path ratio;
//! * CPU — `utime + stime` of every process readable under `/proc` (Android's `/proc` shows an
//!   app only its own uid, i.e. Lunet plus its guest processes), against the wall time and the
//!   CPU count; `/proc/stat` is not readable by apps on current Android;
//! * GPU — Adreno KGSL, Mali devfreq/kbase, or MediaTek GED. Load and frequency may have
//!   different read permissions. A missing counter is never inferred from frame times.
//!
//! `proc_root` / `sys_root` are injectable so all parsers can be host-tested.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

mod gpu;
pub use gpu::{gpu_clock_mhz, gpu_nodes};

static SYS_THERMAL_DENIED: AtomicBool = AtomicBool::new(false);
static SYS_BATTERY_DENIED: AtomicBool = AtomicBool::new(false);

fn is_real_sys(sys_root: &Path) -> bool {
    sys_root == Path::new("/sys")
}

fn read_battery_temp(sys_root: &Path) -> Option<String> {
    let real_sys = is_real_sys(sys_root);
    if real_sys && SYS_BATTERY_DENIED.load(Ordering::Relaxed) {
        return None;
    }
    match fs::read_to_string(sys_root.join("class/power_supply/battery/temp")) {
        Ok(text) => Some(text),
        Err(err) => {
            if real_sys && err.kind() == io::ErrorKind::PermissionDenied {
                SYS_BATTERY_DENIED.store(true, Ordering::Relaxed);
            }
            None
        }
    }
}

/// Kernel clock ticks per second of `/proc/<pid>/stat` (USER_HZ, 100 on Android/Linux).
pub const CLK_TCK: u64 = 100;

/// Raw counters at one moment.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Sample {
    pub at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frames: Option<u64>,
    /// Successfully posted real and synthesized frames, when the compositor reports them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submitted: Option<u64>,
    /// `dmabuf=<n>` from the status line when present (dma-buf presented/copied frames).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dmabuf: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_ticks: Option<u64>,
    /// KGSL `gpubusy` counters (busy, total) for the current sampling window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_counters: Option<(u64, u64)>,
    /// Driver-reported load, already an average.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_percent: Option<u32>,
}

/// What the overlay shows; `None` means unavailable.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reading {
    pub fps: Option<f32>,
    pub cpu_percent: Option<f32>,
    pub gpu_percent: Option<f32>,
    /// At least one candidate denied access and no usable reading was returned for this metric.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub gpu_load_restricted: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub gpu_clock_restricted: bool,
    /// Share of new frames that came from dma-buf in the sample window (`None` if unknown).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dmabuf_ratio: Option<f32>,
    /// Session totals of successfully submitted game-source frames. Synthesized frames are separate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame_copies: Option<FrameCopies>,
    /// Current GPU clock in MHz (KGSL `clock_mhz`/`gpuclk` or Mali devfreq `cur_freq`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_clock_mhz: Option<u32>,
    /// Peak SoC (CPU/GPU) thermal zone temperature in degrees Celsius.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soc_temp_c: Option<f32>,
    /// Battery temperature in degrees Celsius.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub battery_temp_c: Option<f32>,
    /// System used memory (`MemTotal - MemAvailable`) in MiB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_used_mib: Option<u32>,
    /// Compositor rolling 95th-percentile frame time in ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p95_ms: Option<f32>,
    /// Compositor rolling 99th-percentile frame time in ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p99_ms: Option<f32>,
    /// Compositor rolling 1% low FPS (`1000 / p99_ms`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low1_fps: Option<f32>,
    /// Active compositor FPS ceiling when configured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps_cap: Option<u32>,
    /// Android ADPF `PowerManager.getThermalHeadroom(10)` (`0.0` cool .. `1.0+` throttling).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thermal_headroom: Option<f32>,
    /// Android `PowerManager.getCurrentThermalStatus()` (`0` NONE .. `6` SHUTDOWN).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thermal_status: Option<i32>,
    /// Active `Lunet-FG` frame generation multiplier (`2` or `3`) when enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_gen_multiplier: Option<u32>,
    /// Native rendered guest FPS before `Lunet-FG` optical-flow synthesis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_gen_base_fps: Option<f32>,
    /// Displayed output FPS after `Lunet-FG` optical-flow synthesis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_gen_output_fps: Option<f32>,
    /// Average host GPU optical-flow synthesis duration in microseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_gen_synth_us: Option<u32>,
}

/// First `key=<u64>` token in a session status line.
pub fn token_u64(status: &str, key: &str) -> Option<u64> {
    status.split_whitespace().find_map(|w| w.strip_prefix(key)).and_then(|v| v.parse().ok())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameCopies {
    pub total: u64,
    pub direct: u64,
    pub gpu_blit: u64,
    pub cpu: u64,
    pub unknown: u64,
    pub synth: u64,
    pub fallback_reason: Option<String>,
    pub host_export_end: Option<String>,
}

impl FrameCopies {
    fn from_status(line: &str) -> Option<Self> {
        let label = |key| line.split_whitespace().find_map(|w| w.strip_prefix(key))
            .filter(|s| *s != "none").map(str::to_owned);
        let c = Self {
            total: token_u64(line, "copy_total=")?,
            direct: token_u64(line, "copy_direct=")?,
            gpu_blit: token_u64(line, "copy_gpu_blit=")?,
            cpu: token_u64(line, "copy_cpu=")?,
            unknown: token_u64(line, "copy_unknown=")?,
            synth: token_u64(line, "copy_synth=")?,
            fallback_reason: label("copy_reason="),
            host_export_end: label("hexp_end="),
        };
        (c.direct.checked_add(c.gpu_blit)?.checked_add(c.cpu)?.checked_add(c.unknown)? == c.total)
            .then_some(c)
    }
}

/// First `key=<f32>` token in a session status line (finite, non-negative).
pub fn token_f32(status: &str, key: &str) -> Option<f32> {
    status
        .split_whitespace()
        .find_map(|w| w.strip_prefix(key))
        .and_then(|v| v.parse::<f32>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
}

/// `p95_ms=<f>` from a session status line.
pub fn p95_ms_from_status(status: &str) -> Option<f32> {
    token_f32(status, "p95_ms=")
}

/// `p99_ms=<f>` from a session status line.
pub fn p99_ms_from_status(status: &str) -> Option<f32> {
    token_f32(status, "p99_ms=")
}

/// `low1_fps=<f>` from a session status line.
pub fn low1_fps_from_status(status: &str) -> Option<f32> {
    token_f32(status, "low1_fps=")
}

/// `fps_cap=<n>` from a session status line.
pub fn fps_cap_from_status(status: &str) -> Option<u32> {
    token_u64(status, "fps_cap=").and_then(|v| u32::try_from(v).ok())
}

/// `fg_mult=<n>` from a session status line (`2` or `3`).
pub fn fg_mult_from_status(status: &str) -> Option<u32> {
    token_u64(status, "fg_mult=")
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&m| m >= 2)
}

/// `fg_base=<f>` from a session status line.
pub fn fg_base_fps_from_status(status: &str) -> Option<f32> {
    token_f32(status, "fg_base=")
}

/// `fg_out=<f>` from a session status line.
pub fn fg_out_fps_from_status(status: &str) -> Option<f32> {
    token_f32(status, "fg_out=")
}

/// `fg_us=<n>` from a session status line.
pub fn fg_synth_us_from_status(status: &str) -> Option<u32> {
    token_u64(status, "fg_us=").and_then(|v| u32::try_from(v).ok())
}

/// `frames=<n>` from a session status line.
pub fn frames_from_status(status: &str) -> Option<u64> {
    token_u64(status, "frames=")
}

/// `dmabuf=<n>` from a session status line.
pub fn dmabuf_from_status(status: &str) -> Option<u64> {
    token_u64(status, "dmabuf=")
}

/// `replaced=<n>` from a session status line.
pub fn replaced_from_status(status: &str) -> Option<u64> {
    token_u64(status, "replaced=")
}

/// `copy_us=<n>` last copy_surface duration (microseconds).
pub fn copy_us_from_status(status: &str) -> Option<u64> {
    token_u64(status, "copy_us=")
}

/// `present_us=<n>` last presenter duration (microseconds).
pub fn present_us_from_status(status: &str) -> Option<u64> {
    token_u64(status, "present_us=")
}

/// `fw=<n>` last copied frame width.
pub fn fw_from_status(status: &str) -> Option<u64> {
    token_u64(status, "fw=")
}

/// `fh=<n>` last copied frame height.
pub fn fh_from_status(status: &str) -> Option<u64> {
    token_u64(status, "fh=")
}

/// `utime + stime` (fields 14 and 15) of a `/proc/<pid>/stat` line; the command name may hold
/// spaces and parentheses, so fields are counted after the last `)`.
pub fn proc_stat_ticks(line: &str) -> Option<u64> {
    let rest = &line[line.rfind(')')? + 1..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // After ")" the first field is the state (field 3), so utime (14) is index 11.
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    utime.checked_add(stime)
}

/// Sum of [`proc_stat_ticks`] over every readable numeric entry of `proc_root`.
pub fn cpu_ticks(proc_root: &Path) -> Option<u64> {
    let entries = fs::read_dir(proc_root).ok()?;
    let mut total = 0u64;
    let mut any = false;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_str().is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
            continue;
        }
        if let Some(ticks) = fs::read_to_string(entry.path().join("stat")).ok().and_then(|l| proc_stat_ticks(&l)) {
            total = total.saturating_add(ticks);
            any = true;
        }
    }
    any.then_some(total)
}

/// `gpu_busy_percentage` text (`"37 %"` or `"37"`).
pub fn parse_busy_percentage(text: &str) -> Option<u32> {
    text.trim().trim_end_matches('%').trim().parse().ok().filter(|v| *v <= 100)
}

/// `gpubusy` text: `busy total`.
pub fn parse_gpubusy(text: &str) -> Option<(u64, u64)> {
    let mut it = text.split_whitespace().map(|v| v.parse::<u64>().ok());
    let busy = it.next()??;
    let total = it.next()??;
    (busy <= total).then_some((busy, total))
}

/// Mali devfreq `load` text (`"73@850000000Hz"`, `"73@850000000"`, or `"73"`).
pub fn parse_devfreq_load(text: &str) -> Option<u32> {
    let head = text.trim().split('@').next()?;
    parse_busy_percentage(head)
}

/// Frequency text from sysfs (`clock_mhz`, `gpuclk`, or devfreq `cur_freq`) normalized to MHz.
pub fn parse_freq_mhz(text: &str) -> Option<u32> {
    let raw: u64 = text.trim().parse().ok()?;
    if raw == 0 {
        return None;
    }
    let mhz = if raw >= 100_000_000 {
        raw / 1_000_000
    } else if raw >= 100_000 {
        raw / 1_000
    } else {
        raw
    };
    u32::try_from(mhz).ok().filter(|&v| (1..=5_000).contains(&v))
}

/// Thermal zone temperature text (millidegrees or whole degrees) in Celsius.
pub fn parse_thermal_c(text: &str) -> Option<f32> {
    let raw: i64 = text.trim().parse().ok()?;
    let celsius = if raw.abs() > 1_000 { raw as f32 / 1000.0 } else { raw as f32 };
    (-20.0..=130.0).contains(&celsius).then_some(celsius)
}

fn is_gpu_devfreq_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("mali")
        || lower.contains("gpu")
        || lower.contains("13000000")
        || lower.contains("panthor")
        || lower.contains("kgsl")
}

fn is_soc_thermal_zone(kind: &str) -> bool {
    // Reject hardware trip-point / mitigation / step / alarm pseudo-zones (e.g. Qualcomm SM8850
    // `cpu-hw-trip-0` / `cpu-hw-trip-1` fixed at 95000 m°C).
    if kind.contains("trip")
        || kind.contains("step")
        || kind.contains("limit")
        || kind.contains("alarm")
        || kind.contains("mitig")
        || kind.contains("thresh")
        || kind.contains("crit")
        || kind.contains("virtual")
    {
        return false;
    }
    kind.contains("mtktscpu")
        || kind.contains("mtktsgpu")
        || kind.contains("soc")
        || kind.contains("cpu")
        || kind.contains("gpu")
        || kind.contains("tsens")
        || kind.contains("big")
        || kind.contains("little")
        || kind.contains("ap_ntc")
}

/// Read `(peak_soc_temp_c, battery_temp_c)` from Linux thermal zones and battery power_supply.
/// Covers both MediaTek Dimensity (`mtktscpu`/`mtktsgpu`/`soc_max`) and Qualcomm Snapdragon
/// (`cpuss`/`gpuss`/`tsens`/`socd`) naming conventions.
pub fn thermal_temps_c(sys_root: &Path) -> (Option<f32>, Option<f32>) {
    let real_sys = is_real_sys(sys_root);
    let mut soc_max: Option<f32> = None;
    let mut batt: Option<f32> = None;
    if !(real_sys && SYS_THERMAL_DENIED.load(Ordering::Relaxed)) {
        match fs::read_dir(sys_root.join("class/thermal")) {
            Ok(entries) => {
                let mut zone_ok = false;
                let mut zone_denied = false;
                for entry in entries.flatten() {
                    if !entry.file_name().to_str().is_some_and(|n| n.starts_with("thermal_zone")) {
                        continue;
                    }
                    let dir = entry.path();
                    let kind_raw = match fs::read_to_string(dir.join("type")) {
                        Ok(s) => s,
                        Err(e) => {
                            if e.kind() == io::ErrorKind::PermissionDenied {
                                zone_denied = true;
                            }
                            continue;
                        }
                    };
                    let kind = kind_raw.trim().to_ascii_lowercase();
                    let temp = match fs::read_to_string(dir.join("temp")) {
                        Ok(t) => match parse_thermal_c(&t) {
                            Some(v) => {
                                zone_ok = true;
                                v
                            }
                            None => continue,
                        },
                        Err(e) => {
                            if e.kind() == io::ErrorKind::PermissionDenied {
                                zone_denied = true;
                            }
                            continue;
                        }
                    };
                    if kind.contains("battery") || kind.contains("bms") || kind.contains("batt") {
                        batt = Some(batt.map_or(temp, |prev| prev.max(temp)));
                    } else if is_soc_thermal_zone(&kind) {
                        soc_max = Some(soc_max.map_or(temp, |prev| prev.max(temp)));
                    }
                }
                if real_sys && zone_denied && !zone_ok {
                    SYS_THERMAL_DENIED.store(true, Ordering::Relaxed);
                }
            }
            Err(err) if real_sys && err.kind() == io::ErrorKind::PermissionDenied => {
                SYS_THERMAL_DENIED.store(true, Ordering::Relaxed);
            }
            Err(_) => {}
        }
    }
    if batt.is_none()
        && let Some(raw) = read_battery_temp(sys_root)
        && let Ok(tenths) = raw.trim().parse::<i64>()
    {
        let c = tenths as f32 / 10.0;
        if (-20.0..=100.0).contains(&c) {
            batt = Some(c);
        }
    }
    (soc_max, batt)
}

/// System used memory (`MemTotal - MemAvailable`) in MiB from `<proc_root>/meminfo`.
pub fn mem_used_mib(proc_root: &Path) -> Option<u32> {
    let text = fs::read_to_string(proc_root.join("meminfo")).ok()?;
    let mut total_kb = None;
    let mut avail_kb = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kb = rest.split_whitespace().next().and_then(|v| v.parse::<u64>().ok());
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kb = rest.split_whitespace().next().and_then(|v| v.parse::<u64>().ok());
        }
    }
    let used_mib = total_kb?.saturating_sub(avail_kb?) / 1024;
    u32::try_from(used_mib).ok()
}

/// Take a sample now.
pub fn sample(proc_root: &Path, sys_root: &Path, at_ms: u64, status: Option<&str>) -> Sample {
    let (gpu_percent, gpu_counters) = gpu_nodes(sys_root);
    Sample {
        at_ms,
        frames: status.and_then(frames_from_status),
        submitted: status.and_then(FrameCopies::from_status).and_then(|c| c.total.checked_add(c.synth)),
        dmabuf: status.and_then(dmabuf_from_status),
        cpu_ticks: cpu_ticks(proc_root),
        gpu_counters,
        gpu_percent,
    }
}

impl Reading {
    /// Both percent and KGSL's reset-on-read pair describe a window even on the first poll.
    pub fn from_gpu_sample(cur: &Sample) -> Self {
        let gpu_percent = cur.gpu_percent.map(|p| p as f32).or_else(|| {
            let (busy, total) = cur.gpu_counters?;
            (total > 0 && busy <= total).then(|| busy as f32 * 100.0 / total as f32)
        });
        Self { gpu_percent, ..Self::default() }
    }

    /// Rates between `prev` and `cur` on `cpus` CPUs. A zero or negative interval gives no
    /// value at all; a counter that went backwards (a new session, a restarted process) gives
    /// `None` for that value.
    pub fn between(prev: &Sample, cur: &Sample, cpus: u32) -> Self {
        let Some(elapsed_ms) = cur.at_ms.checked_sub(prev.at_ms).filter(|&ms| ms > 0) else {
            return Self::default();
        };
        let (start, end) = match (prev.submitted, cur.submitted) {
            (None, None) => (prev.frames, cur.frames),
            posted => posted,
        };
        let fps = match (start, end) {
            (Some(a), Some(b)) if b >= a => Some((b - a) as f32 * 1000.0 / elapsed_ms as f32),
            _ => None,
        };
        let dmabuf_ratio = match (prev.dmabuf, cur.dmabuf, prev.frames, cur.frames) {
            (Some(da), Some(db), Some(fa), Some(fb)) if fb > fa && db >= da => {
                Some((db - da) as f32 / (fb - fa) as f32)
            }
            _ => None,
        };
        let cpu_percent = match (prev.cpu_ticks, cur.cpu_ticks) {
            (Some(a), Some(b)) if b >= a && cpus > 0 => {
                let used_ms = (b - a) as f32 * 1000.0 / CLK_TCK as f32;
                Some((used_ms * 100.0 / (elapsed_ms as f32 * cpus as f32)).min(100.0))
            }
            _ => None,
        };
        Self { fps, cpu_percent, dmabuf_ratio, ..Self::from_gpu_sample(cur) }
    }

    /// Populate instantaneous dual-SoC hardware telemetry (GPU clock, SoC/battery thermals,
    /// memory usage) and compositor percentile tokens (`p95_ms`, `p99_ms`, `low1_fps`, `fps_cap`).
    pub fn enrich_telemetry(&mut self, proc_root: &Path, sys_root: &Path, status: Option<&str>) {
        gpu::enrich(self, sys_root);
        let (soc, batt) = thermal_temps_c(sys_root);
        self.soc_temp_c = soc;
        self.battery_temp_c = batt;
        self.mem_used_mib = mem_used_mib(proc_root);
        if let Some(line) = status {
            self.frame_copies = FrameCopies::from_status(line);
            self.p95_ms = p95_ms_from_status(line);
            self.p99_ms = p99_ms_from_status(line);
            self.low1_fps = low1_fps_from_status(line);
            self.fps_cap = fps_cap_from_status(line);
            self.frame_gen_multiplier = fg_mult_from_status(line);
            self.frame_gen_base_fps = fg_base_fps_from_status(line);
            self.frame_gen_output_fps = fg_out_fps_from_status(line);
            self.frame_gen_synth_us = fg_synth_us_from_status(line);
        }
    }

    /// Merge Android SDK telemetry (`BatteryManager.EXTRA_TEMPERATURE`, ADPF thermal headroom and
    /// `PowerManager.getCurrentThermalStatus`) when SELinux blocks `/sys/class/thermal` and
    /// `/sys/class/power_supply/battery/temp` on Android 14+ untrusted_app processes.
    pub fn apply_android_thermals(
        &mut self,
        battery_temp_c: Option<f32>,
        thermal_headroom: Option<f32>,
        thermal_status: Option<i32>,
    ) {
        if self.battery_temp_c.is_none()
            && let Some(c) = battery_temp_c.filter(|v| v.is_finite() && (-20.0..=100.0).contains(v))
        {
            self.battery_temp_c = Some(c);
        }
        if let Some(hr) = thermal_headroom.filter(|v| v.is_finite() && (0.0..=2.5).contains(v)) {
            self.thermal_headroom = Some(hr);
        }
        if let Some(st) = thermal_status.filter(|v| (0..=6).contains(v)) {
            self.thermal_status = Some(st);
        }
    }
}

#[cfg(test)]
mod frame_copy_tests {
    use super::*;

    #[test]
    fn frame_copy_totals_require_a_complete_consistent_denominator() {
        let line = "frames=80 dmabuf=80 copy_direct=4 copy_gpu_blit=3 copy_cpu=1 copy_unknown=2 copy_synth=70 copy_reason=format_mismatch hexp_end=eof";
        assert!(FrameCopies::from_status("frames=80 dmabuf=80").is_none());
        assert!(FrameCopies::from_status(&format!("{line} copy_total=80")).is_none());
        let counts = FrameCopies::from_status(&format!("{line} copy_total=10")).unwrap();
        assert_eq!((counts.direct, counts.unknown, counts.synth), (4, 2, 70));
        assert_eq!(counts.fallback_reason.as_deref(), Some("format_mismatch"));
        assert_eq!(counts.host_export_end.as_deref(), Some("eof"));
    }

    #[test]
    fn fps_uses_successful_posts_when_available_and_never_mixes_counter_kinds() {
        let a = Sample { at_ms: 100, frames: Some(200), submitted: Some(100), ..Sample::default() };
        let b = Sample { at_ms: 1100, frames: Some(320), submitted: Some(140), ..Sample::default() };
        assert_eq!(Reading::between(&a, &b, 1).fps, Some(40.0));
        let legacy = Sample { submitted: None, ..a };
        assert_eq!(Reading::between(&legacy, &b, 1).fps, None);
    }
}
