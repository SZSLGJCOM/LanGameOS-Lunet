//! Boot-time diagnostics for CPS-1 titles (PC movement, VRAM, Z80, framebuffer, MMIO).

use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};

pub(crate) const MAX_DISTINCT_MMIO_ADDRESSES: usize = 256;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MmioProbeState {
    pub reads: BTreeMap<u32, u32>,
    pub writes: BTreeMap<u32, u32>,
    pub untracked_reads: u32,
    pub untracked_writes: u32,
}

impl MmioProbeState {
    pub(crate) fn copy_from(&mut self, source: &Self) {
        copy_address_counts(&mut self.reads, &source.reads);
        copy_address_counts(&mut self.writes, &source.writes);
        self.untracked_reads = source.untracked_reads;
        self.untracked_writes = source.untracked_writes;
    }

    pub fn record_read(&mut self, address: u32) {
        record_address(&mut self.reads, &mut self.untracked_reads, address);
    }

    pub fn record_write(&mut self, address: u32) {
        record_address(&mut self.writes, &mut self.untracked_writes, address);
    }

    pub fn clear(&mut self) {
        self.reads.clear();
        self.writes.clear();
        self.untracked_reads = 0;
        self.untracked_writes = 0;
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.reads.len() > MAX_DISTINCT_MMIO_ADDRESSES
            || self.writes.len() > MAX_DISTINCT_MMIO_ADDRESSES
        {
            return Err("CPS save state has too many MMIO probe addresses".to_string());
        }
        Ok(())
    }

    pub fn top_reads(&self, limit: usize) -> Vec<(u32, u32)> {
        let mut entries: Vec<(u32, u32)> = self.reads.iter().map(|(&k, &v)| (k, v)).collect();
        entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        entries.truncate(limit);
        entries
    }

    pub fn top_writes(&self, limit: usize) -> Vec<(u32, u32)> {
        let mut entries: Vec<(u32, u32)> = self.writes.iter().map(|(&k, &v)| (k, v)).collect();
        entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        entries.truncate(limit);
        entries
    }

    pub fn total_reads(&self) -> u32 {
        saturating_total(self.reads.values().copied(), self.untracked_reads)
    }

    pub fn total_writes(&self) -> u32 {
        saturating_total(self.writes.values().copied(), self.untracked_writes)
    }

    /// Compact diagnostic line for headless soak / unit tests (no ROM required).
    pub fn format_report(&self, read_limit: usize, write_limit: usize) -> String {
        fn fmt_tops(entries: &[(u32, u32)]) -> String {
            let parts: Vec<String> = entries
                .iter()
                .map(|(addr, count)| format!("0x{addr:08x}:{count}"))
                .collect();
            format!("[{}]", parts.join(", "))
        }
        format!(
            "mmio_reads={} mmio_writes={} mmio_untracked={}/{} top_reads={} top_writes={}",
            self.total_reads(),
            self.total_writes(),
            self.untracked_reads,
            self.untracked_writes,
            fmt_tops(&self.top_reads(read_limit)),
            fmt_tops(&self.top_writes(write_limit))
        )
    }
}

fn copy_address_counts(target: &mut BTreeMap<u32, u32>, source: &BTreeMap<u32, u32>) {
    target.retain(|address, _| source.contains_key(address));
    for (&address, &count) in source {
        if let Some(target_count) = target.get_mut(&address) {
            *target_count = count;
        } else {
            target.insert(address, count);
        }
    }
}

fn record_address(map: &mut BTreeMap<u32, u32>, untracked: &mut u32, address: u32) {
    if let Some(count) = map.get_mut(&address) {
        *count = count.saturating_add(1);
    } else if map.len() < MAX_DISTINCT_MMIO_ADDRESSES {
        map.insert(address, 1);
    } else {
        *untracked = untracked.saturating_add(1);
    }
}

fn saturating_total(counts: impl Iterator<Item = u32>, untracked: u32) -> u32 {
    counts.fold(untracked, u32::saturating_add)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mmio_probe_aggregates_and_sorts_by_count_then_address() {
        let mut probe = MmioProbeState::default();
        probe.record_read(0x400000);
        probe.record_read(0x400002);
        probe.record_read(0x400000);
        probe.record_write(0x400010);
        probe.record_write(0x400010);
        probe.record_write(0x400008);

        assert_eq!(probe.total_reads(), 3);
        assert_eq!(probe.total_writes(), 3);
        assert_eq!(probe.top_reads(8), vec![(0x400000, 2), (0x400002, 1)]);
        // Equal counts: lower address first.
        assert_eq!(probe.top_writes(8), vec![(0x400010, 2), (0x400008, 1)]);
        let report = probe.format_report(2, 2);
        assert!(report.contains("mmio_reads=3"));
        assert!(
            report.contains("0x00400000"),
            "expected zero-padded top_reads addr, got {report}"
        );
    }

    #[test]
    fn mmio_probe_copy_reconciles_keys_and_counters_exactly() {
        let mut source = MmioProbeState::default();
        source.record_read(0x100);
        source.record_read(0x100);
        source.record_write(0x200);
        source.untracked_reads = 7;

        let mut target = MmioProbeState::default();
        target.record_read(0x100);
        target.record_read(0x300);
        target.record_write(0x400);
        target.untracked_writes = 9;
        target.copy_from(&source);

        assert_eq!(target.reads, source.reads);
        assert_eq!(target.writes, source.writes);
        assert_eq!(target.untracked_reads, source.untracked_reads);
        assert_eq!(target.untracked_writes, source.untracked_writes);
    }

    #[test]
    fn mmio_probe_serialization_is_independent_of_insertion_order() {
        const MAX_PROBE_BYTES: usize = 64 * 1024;
        let mut ascending = MmioProbeState::default();
        let mut descending = MmioProbeState::default();
        for address in [0x400000, 0x400002, 0x400010, 0xff8000] {
            ascending.record_read(address);
            ascending.record_write(address + 1);
        }
        for address in [0xff8000, 0x400010, 0x400002, 0x400000] {
            descending.record_read(address);
            descending.record_write(address + 1);
        }

        assert_eq!(
            crate::serde_helpers::encode_bounded::<MAX_PROBE_BYTES, _>(&ascending).unwrap(),
            crate::serde_helpers::encode_bounded::<MAX_PROBE_BYTES, _>(&descending).unwrap()
        );
    }

    #[test]
    fn mmio_probe_bounds_distinct_addresses_and_preserves_saturating_totals() {
        let mut probe = MmioProbeState::default();
        for address in 0..MAX_DISTINCT_MMIO_ADDRESSES as u32 + 7 {
            probe.record_read(address);
            probe.record_write(address + 0x1000);
        }

        assert_eq!(probe.reads.len(), MAX_DISTINCT_MMIO_ADDRESSES);
        assert_eq!(probe.writes.len(), MAX_DISTINCT_MMIO_ADDRESSES);
        assert_eq!(probe.untracked_reads, 7);
        assert_eq!(probe.untracked_writes, 7);
        assert_eq!(probe.total_reads(), MAX_DISTINCT_MMIO_ADDRESSES as u32 + 7);
        assert_eq!(probe.total_writes(), MAX_DISTINCT_MMIO_ADDRESSES as u32 + 7);

        probe.record_read(0);
        assert_eq!(probe.reads[&0], 2);
        probe.reads.insert(0, u32::MAX);
        probe.untracked_reads = u32::MAX;
        probe.record_read(0);
        assert_eq!(probe.reads[&0], u32::MAX);
        assert_eq!(probe.total_reads(), u32::MAX);

        probe.clear();
        assert!(probe.reads.is_empty());
        assert!(probe.writes.is_empty());
        assert_eq!(probe.untracked_reads, 0);
        assert_eq!(probe.untracked_writes, 0);
        assert_eq!(probe.total_reads(), 0);
        assert_eq!(probe.total_writes(), 0);
    }

    #[test]
    fn mmio_probe_validation_rejects_oversized_deserialized_maps() {
        let mut probe = MmioProbeState::default();
        for address in 0..=MAX_DISTINCT_MMIO_ADDRESSES as u32 {
            probe.reads.insert(address, 1);
        }

        assert!(
            probe
                .validate()
                .unwrap_err()
                .contains("too many MMIO probe addresses")
        );
    }

    #[test]
    fn build_probe_copies_mmio_totals_and_tops() {
        let mut mmio = MmioProbeState::default();
        mmio.record_read(0x123456);
        mmio.record_write(0x654321);
        mmio.record_write(0x654321);
        mmio.untracked_reads = 3;
        mmio.untracked_writes = 4;

        let mut recorder = BootProbeRecorder::default();
        recorder.observe_pc(0x200);
        recorder.observe_pc(0x204);
        recorder.record_sound_latch();

        let fb = [0u8; 16];
        let probe = build_probe(BootProbeSnapshot {
            recorder: &recorder,
            mmio: &mmio,
            layout_id: Some("synthetic"),
            board: Some("cps1"),
            frame: 3,
            pc: 0x204,
            vram_nonzero_bytes: 0,
            z80_pc: 0x100,
            sound: SoundProbeSnapshot::default(),
            framebuffer: &fb,
        });
        assert_eq!(probe.unknown_mmio_reads, 4);
        assert_eq!(probe.unknown_mmio_writes, 6);
        assert_eq!(probe.untracked_mmio_reads, 3);
        assert_eq!(probe.untracked_mmio_writes, 4);
        assert_eq!(probe.top_mmio_reads, vec![(0x123456, 1)]);
        assert_eq!(probe.top_mmio_writes, vec![(0x654321, 2)]);
        assert!(probe.pc_changed);
        assert!(probe.format_summary().contains("mmio_reads=4"));
        assert!(probe.format_summary().contains("mmio_untracked=3/4"));
    }

    #[test]
    fn framebuffer_stats_reject_a_uniform_backdrop_as_visual_progress() {
        let uniform = [10u8, 20, 30, 255].repeat(4);
        let uniform_probe = build_probe(BootProbeSnapshot {
            recorder: &BootProbeRecorder::default(),
            mmio: &MmioProbeState::default(),
            layout_id: None,
            board: None,
            frame: 0,
            pc: 0,
            vram_nonzero_bytes: 0,
            z80_pc: 0,
            sound: SoundProbeSnapshot::default(),
            framebuffer: &uniform,
        });
        assert_eq!(uniform_probe.framebuffer_distinct_colors, 1);
        assert_eq!(uniform_probe.framebuffer_non_dominant_pixels, 0);

        let varied = [
            10, 20, 30, 255, 10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255,
        ];
        let varied_probe = build_probe(BootProbeSnapshot {
            recorder: &BootProbeRecorder::default(),
            mmio: &MmioProbeState::default(),
            layout_id: None,
            board: None,
            frame: 0,
            pc: 0,
            vram_nonzero_bytes: 0,
            z80_pc: 0,
            sound: SoundProbeSnapshot::default(),
            framebuffer: &varied,
        });
        assert_eq!(varied_probe.framebuffer_distinct_colors, 3);
        assert_eq!(varied_probe.framebuffer_non_dominant_pixels, 2);
        assert!(varied_probe.format_summary().contains("fb_colors=3"));
        assert!(varied_probe.format_summary().contains("fb_varied=2"));
    }

    #[test]
    fn format_summary_is_stable_for_identical_probes() {
        let mut mmio = MmioProbeState::default();
        mmio.record_read(0x400000);
        mmio.record_read(0x400002);
        mmio.record_write(0x400010);
        let mut recorder = BootProbeRecorder::default();
        recorder.observe_pc(0x200);
        recorder.observe_pc(0x200);
        recorder.observe_pc(0x204);
        let fb = [10u8, 20, 30, 255, 0, 0, 0, 255];
        let a = build_probe(BootProbeSnapshot {
            recorder: &recorder,
            mmio: &mmio,
            layout_id: Some("sf2"),
            board: Some("cps1"),
            frame: 9,
            pc: 0x204,
            vram_nonzero_bytes: 12,
            z80_pc: 0xABCD,
            sound: SoundProbeSnapshot::default(),
            framebuffer: &fb,
        });
        let b = build_probe(BootProbeSnapshot {
            recorder: &recorder,
            mmio: &mmio,
            layout_id: Some("sf2"),
            board: Some("cps1"),
            frame: 9,
            pc: 0x204,
            vram_nonzero_bytes: 12,
            z80_pc: 0xABCD,
            sound: SoundProbeSnapshot::default(),
            framebuffer: &fb,
        });
        assert_eq!(a.format_summary(), b.format_summary());
        let summary = a.format_summary();
        assert!(summary.contains("frame=9"));
        assert!(summary.contains("pc=0x0204"));
        assert!(summary.contains("stuck=1"));
        assert!(summary.contains("moved=1")); // 0x200 → 0x204
        assert!(summary.contains("moves=1"));
        assert!(summary.contains("top_mmio_reads: [0x00400000:1, 0x00400002:1]"));
        assert!(summary.contains("top_mmio_writes: [0x00400010:1]"));
        // Hash line must be hex-stable (same fb → same hash).
        let hash_line = summary.lines().nth(1).unwrap();
        assert!(hash_line.contains(&format!("fb_hash={:016x}", a.framebuffer_hash)));
    }

    #[test]
    fn format_summary_reports_stuck_without_pc_change() {
        let mut recorder = BootProbeRecorder::default();
        recorder.observe_pc(0x0400);
        recorder.observe_pc(0x0400);
        recorder.observe_pc(0x0400);
        recorder.observe_pc(0x0400);
        let probe = build_probe(BootProbeSnapshot {
            recorder: &recorder,
            mmio: &MmioProbeState::default(),
            layout_id: None,
            board: None,
            frame: 4,
            pc: 0x0400,
            vram_nonzero_bytes: 0,
            z80_pc: 0,
            sound: SoundProbeSnapshot::default(),
            framebuffer: &[0u8; 4],
        });
        assert!(!probe.pc_changed);
        assert_eq!(probe.max_stuck_frames, 3);
        let summary = probe.format_summary();
        assert!(summary.contains("stuck=3"));
        assert!(summary.contains("moved=0"));
        assert!(summary.contains("moves=0"));
        assert!(summary.contains("range=0x0400..=0x0400"));
    }

    #[test]
    fn multi_frame_pc_move_sequence_counts_transitions() {
        let mut recorder = BootProbeRecorder::default();
        // 100 → 104 → 104 → 108 → 200: three moves, one stuck beat.
        for pc in [0x100u32, 0x104, 0x104, 0x108, 0x200] {
            recorder.observe_pc(pc);
        }
        assert!(recorder.pc_changed());
        assert_eq!(recorder.pc_move_count(), 3);
        assert_eq!(recorder.max_stuck_frames(), 1);
        let probe = build_probe(BootProbeSnapshot {
            recorder: &recorder,
            mmio: &MmioProbeState::default(),
            layout_id: Some("synthetic"),
            board: Some("cps1"),
            frame: 5,
            pc: 0x200,
            vram_nonzero_bytes: 0,
            z80_pc: 0,
            sound: SoundProbeSnapshot::default(),
            framebuffer: &[0u8; 4],
        });
        assert_eq!(probe.pc_move_count, 3);
        let summary = probe.format_summary();
        assert!(summary.contains("moved=1"));
        assert!(summary.contains("moves=3"));
        assert!(summary.contains("stuck=1"));
        assert!(summary.contains("range=0x0100..=0x0200"));
    }

    #[test]
    fn format_summary_includes_z80_pc_and_sound_latch_counts() {
        let mut recorder = BootProbeRecorder::default();
        recorder.observe_pc(0x0200);
        recorder.record_sound_latch();
        recorder.record_sound_latch();
        recorder.record_sound_latch2();
        let probe = build_probe(BootProbeSnapshot {
            recorder: &recorder,
            mmio: &MmioProbeState::default(),
            layout_id: Some("synthetic"),
            board: Some("cps1"),
            frame: 4,
            pc: 0x0200,
            vram_nonzero_bytes: 0,
            z80_pc: 0x0ABC,
            sound: SoundProbeSnapshot {
                sound_latch_consumptions: 2,
                sound_latch2_consumptions: 1,
                ym_irq_assertions: 3,
                oki_active_voices: 2,
            },
            framebuffer: &[0u8; 4],
        });
        let summary = probe.format_summary();
        assert!(summary.contains("z80_pc=0x0abc"));
        assert!(summary.contains("sound_latch=2/1"));
        assert!(summary.contains("sound_consumed=2/1"));
        assert!(summary.contains("ym_irq=3"));
        assert!(summary.contains("oki_active=2"));
        assert_eq!(probe.z80_pc, 0x0ABC);
        assert_eq!(probe.sound_latch_count, 2);
        assert_eq!(probe.sound_latch2_count, 1);
        assert_eq!(probe.sound_latch_consumptions, 2);
        assert_eq!(probe.sound_latch2_consumptions, 1);
    }

    #[test]
    fn boot_probe_validation_rejects_inconsistent_maximum_state() {
        let recorder = BootProbeRecorder {
            pc_min: u32::MAX,
            pc_max: u32::MAX,
            pc_seen: false,
            stuck_frames: u32::MAX,
            max_stuck_frames: u32::MAX,
            pc_move_count: u32::MAX,
            last_pc: Some(u32::MAX),
            sound_latch_count: u32::MAX,
            sound_latch2_count: u32::MAX,
        };

        assert!(
            recorder
                .validate()
                .unwrap_err()
                .contains("boot probe PC presence")
        );
    }

    #[test]
    fn boot_probe_runtime_counters_saturate_without_panicking_or_wrapping() {
        let mut recorder = BootProbeRecorder::default();
        recorder.observe_pc(0x0200);
        recorder.observe_pc(0x0204);
        recorder.stuck_frames = u32::MAX;
        recorder.max_stuck_frames = u32::MAX;
        recorder.pc_move_count = u32::MAX;
        recorder.sound_latch_count = u32::MAX;
        recorder.sound_latch2_count = u32::MAX;

        recorder.observe_pc(0x0204);
        recorder.record_sound_latch();
        recorder.record_sound_latch2();
        assert_eq!(recorder.stuck_frames, u32::MAX);
        assert_eq!(recorder.max_stuck_frames(), u32::MAX);
        assert_eq!(recorder.sound_latch_count(), u32::MAX);
        assert_eq!(recorder.sound_latch2_count(), u32::MAX);

        recorder.observe_pc(0x0208);
        assert_eq!(recorder.pc_move_count(), u32::MAX);
        assert_eq!(recorder.stuck_frames, 0);
        recorder.validate().unwrap();
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BootProbeRecorder {
    pc_min: u32,
    pc_max: u32,
    pc_seen: bool,
    stuck_frames: u32,
    max_stuck_frames: u32,
    /// Frame-to-frame PC transitions (excludes the first observe).
    pc_move_count: u32,
    last_pc: Option<u32>,
    sound_latch_count: u32,
    sound_latch2_count: u32,
}

impl BootProbeRecorder {
    pub(crate) fn validate(&self) -> Result<(), String> {
        match (self.pc_seen, self.last_pc) {
            (false, None) => {
                if self.pc_min != 0
                    || self.pc_max != 0
                    || self.stuck_frames != 0
                    || self.max_stuck_frames != 0
                    || self.pc_move_count != 0
                {
                    return Err(
                        "CPS save state has boot probe counters without an observed PC".to_string(),
                    );
                }
            }
            (false, Some(_)) | (true, None) => {
                return Err("CPS save state has inconsistent boot probe PC presence".to_string());
            }
            (true, Some(last_pc)) => {
                if self.pc_min > self.pc_max || !(self.pc_min..=self.pc_max).contains(&last_pc) {
                    return Err("CPS save state has an invalid boot probe PC range".to_string());
                }
                if self.stuck_frames > self.max_stuck_frames {
                    return Err(
                        "CPS save state has an invalid boot probe stuck-frame count".to_string()
                    );
                }
                if (self.pc_min != self.pc_max) != (self.pc_move_count != 0) {
                    return Err(
                        "CPS save state has inconsistent boot probe PC movement".to_string()
                    );
                }
            }
        }
        Ok(())
    }

    pub fn observe_pc(&mut self, pc: u32) {
        if !self.pc_seen {
            self.pc_min = pc;
            self.pc_max = pc;
            self.pc_seen = true;
        } else {
            self.pc_min = self.pc_min.min(pc);
            self.pc_max = self.pc_max.max(pc);
        }

        if self.last_pc == Some(pc) {
            self.stuck_frames = self.stuck_frames.saturating_add(1);
            self.max_stuck_frames = self.max_stuck_frames.max(self.stuck_frames);
        } else {
            if self.last_pc.is_some() {
                self.pc_move_count = self.pc_move_count.saturating_add(1);
            }
            self.stuck_frames = 0;
        }
        self.last_pc = Some(pc);
    }

    pub fn record_sound_latch(&mut self) {
        self.sound_latch_count = self.sound_latch_count.saturating_add(1);
    }

    pub fn record_sound_latch2(&mut self) {
        self.sound_latch2_count = self.sound_latch2_count.saturating_add(1);
    }

    pub fn pc_changed(&self) -> bool {
        self.pc_seen && self.pc_min != self.pc_max
    }

    pub fn max_stuck_frames(&self) -> u32 {
        self.max_stuck_frames
    }

    pub fn pc_move_count(&self) -> u32 {
        self.pc_move_count
    }

    pub fn sound_latch_count(&self) -> u32 {
        self.sound_latch_count
    }

    pub fn sound_latch2_count(&self) -> u32 {
        self.sound_latch2_count
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CpsBootProbe {
    pub frame: u64,
    pub pc: u32,
    pub pc_min: u32,
    pub pc_max: u32,
    pub pc_changed: bool,
    pub max_stuck_frames: u32,
    pub pc_move_count: u32,
    pub vram_nonzero_bytes: u64,
    pub sound_latch_count: u32,
    pub sound_latch2_count: u32,
    pub sound_latch_consumptions: u64,
    pub sound_latch2_consumptions: u64,
    pub ym_irq_assertions: u64,
    pub oki_active_voices: usize,
    pub z80_pc: u16,
    pub framebuffer_nonzero_pixels: usize,
    pub framebuffer_distinct_colors: usize,
    pub framebuffer_non_dominant_pixels: usize,
    pub framebuffer_hash: u64,
    pub unknown_mmio_reads: u32,
    pub unknown_mmio_writes: u32,
    pub untracked_mmio_reads: u32,
    pub untracked_mmio_writes: u32,
    pub top_mmio_reads: Vec<(u32, u32)>,
    pub top_mmio_writes: Vec<(u32, u32)>,
    pub layout_id: Option<String>,
    pub board: Option<String>,
    /// CPS-B layer snapshot (bits 0–2 scroll, bit 3 OBJ, bits 4–5 stars).
    pub layer_enable: u8,
    /// Guest writes to the layout-specific CPS-B layer-control register.
    pub layer_enable_writes: u32,
}

pub fn framebuffer_nonzero_pixels(framebuffer: &[u8]) -> usize {
    framebuffer
        .chunks(4)
        .filter(|px| px[0] > 8 || px[1] > 8 || px[2] > 8)
        .count()
}

pub fn framebuffer_hash(framebuffer: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    framebuffer.hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn framebuffer_color_stats(framebuffer: &[u8]) -> (usize, usize) {
    let mut counts = HashMap::<u32, usize>::new();
    let mut pixels = 0usize;
    let mut dominant = 0usize;
    for pixel in framebuffer.as_chunks::<4>().0 {
        let rgb = u32::from_be_bytes([0, pixel[0], pixel[1], pixel[2]]);
        let count = counts.entry(rgb).or_default();
        *count += 1;
        dominant = dominant.max(*count);
        pixels += 1;
    }
    (counts.len(), pixels.saturating_sub(dominant))
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct SoundProbeSnapshot {
    pub(crate) sound_latch_consumptions: u64,
    pub(crate) sound_latch2_consumptions: u64,
    pub(crate) ym_irq_assertions: u64,
    pub(crate) oki_active_voices: usize,
}

pub(crate) struct BootProbeSnapshot<'a> {
    pub(crate) recorder: &'a BootProbeRecorder,
    pub(crate) mmio: &'a MmioProbeState,
    pub(crate) layout_id: Option<&'a str>,
    pub(crate) board: Option<&'a str>,
    pub(crate) frame: u64,
    pub(crate) pc: u32,
    pub(crate) vram_nonzero_bytes: u64,
    pub(crate) z80_pc: u16,
    pub(crate) sound: SoundProbeSnapshot,
    pub(crate) framebuffer: &'a [u8],
}

pub(crate) fn build_probe(snapshot: BootProbeSnapshot<'_>) -> CpsBootProbe {
    let BootProbeSnapshot {
        recorder,
        mmio,
        layout_id,
        board,
        frame,
        pc,
        vram_nonzero_bytes,
        z80_pc,
        sound,
        framebuffer,
    } = snapshot;
    let (framebuffer_distinct_colors, framebuffer_non_dominant_pixels) =
        framebuffer_color_stats(framebuffer);
    CpsBootProbe {
        frame,
        pc,
        pc_min: recorder.pc_min,
        pc_max: recorder.pc_max,
        pc_changed: recorder.pc_changed(),
        max_stuck_frames: recorder.max_stuck_frames(),
        pc_move_count: recorder.pc_move_count(),
        vram_nonzero_bytes,
        sound_latch_count: recorder.sound_latch_count(),
        sound_latch2_count: recorder.sound_latch2_count(),
        sound_latch_consumptions: sound.sound_latch_consumptions,
        sound_latch2_consumptions: sound.sound_latch2_consumptions,
        ym_irq_assertions: sound.ym_irq_assertions,
        oki_active_voices: sound.oki_active_voices,
        z80_pc,
        framebuffer_nonzero_pixels: framebuffer_nonzero_pixels(framebuffer),
        framebuffer_distinct_colors,
        framebuffer_non_dominant_pixels,
        framebuffer_hash: framebuffer_hash(framebuffer),
        unknown_mmio_reads: mmio.total_reads(),
        unknown_mmio_writes: mmio.total_writes(),
        untracked_mmio_reads: mmio.untracked_reads,
        untracked_mmio_writes: mmio.untracked_writes,
        top_mmio_reads: mmio.top_reads(8),
        top_mmio_writes: mmio.top_writes(8),
        layout_id: layout_id.map(str::to_string),
        board: board.map(str::to_string),
        layer_enable: 0x0F,
        layer_enable_writes: 0,
    }
}

impl CpsBootProbe {
    pub fn format_summary(&self) -> String {
        fn fmt_tops(entries: &[(u32, u32)]) -> String {
            let parts: Vec<String> = entries
                .iter()
                .map(|(addr, count)| format!("0x{addr:08x}:{count}"))
                .collect();
            format!("[{}]", parts.join(", "))
        }
        let mut lines = vec![
            format!(
                "frame={} pc={:#06x} range={:#06x}..={:#06x} stuck={} moved={} moves={} vram={} z80_pc={:#06x}",
                self.frame,
                self.pc,
                self.pc_min,
                self.pc_max,
                self.max_stuck_frames,
                u8::from(self.pc_changed),
                self.pc_move_count,
                self.vram_nonzero_bytes,
                self.z80_pc
            ),
            format!(
                "fb_pixels={} fb_colors={} fb_varied={} fb_hash={:016x} sound_latch={}/{} sound_consumed={}/{} ym_irq={} oki_active={}",
                self.framebuffer_nonzero_pixels,
                self.framebuffer_distinct_colors,
                self.framebuffer_non_dominant_pixels,
                self.framebuffer_hash,
                self.sound_latch_count,
                self.sound_latch2_count,
                self.sound_latch_consumptions,
                self.sound_latch2_consumptions,
                self.ym_irq_assertions,
                self.oki_active_voices
            ),
            format!(
                "layout={:?} board={:?} mmio_reads={} mmio_writes={} mmio_untracked={}/{} layer_enable={:#04x} layer_enable_writes={}",
                self.layout_id,
                self.board,
                self.unknown_mmio_reads,
                self.unknown_mmio_writes,
                self.untracked_mmio_reads,
                self.untracked_mmio_writes,
                self.layer_enable,
                self.layer_enable_writes
            ),
        ];
        if !self.top_mmio_reads.is_empty() {
            lines.push(format!(
                "top_mmio_reads: {}",
                fmt_tops(&self.top_mmio_reads)
            ));
        }
        if !self.top_mmio_writes.is_empty() {
            lines.push(format!(
                "top_mmio_writes: {}",
                fmt_tops(&self.top_mmio_writes)
            ));
        }
        lines.join("\n")
    }
}
