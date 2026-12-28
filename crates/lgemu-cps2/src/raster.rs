//! CPS-B-21 raster counters and interrupt event timing.
//!
//! The board clocks two vertical counters at each scanline boundary and uses
//! a third counter to delay IRQ4 in two-pixel units. CPU execution remains
//! instruction-granular, but the event schedule itself uses exact integer
//! hardware geometry and therefore has no frame-to-frame drift.

pub(crate) const CPS2_SCANLINES_PER_FRAME: u16 = 262;
pub(crate) const CPS2_MAIN_CPU_CYCLES_PER_SCANLINE: u32 = 1_024;
pub(crate) const CPS2_VBLANK_SCANLINE: u16 = 240;

const RASTER_VERTICAL_COUNTER_MASK: u16 = 0x01ff;
const RASTER_HORIZONTAL_COUNTER_MASK: u16 = 0x00ff;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Cps2RasterScanlineEvents {
    pub(crate) vblank_irq2: bool,
    pub(crate) raster_irq4_delay_cycles: Option<u32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Cps2RasterTiming {
    counter: [u16; 3],
    reload: [u16; 3],
    scanline: u16,
    main_cpu_cycle_in_scanline: u16,
}

impl Default for Cps2RasterTiming {
    fn default() -> Self {
        Self {
            counter: [0; 3],
            reload: [
                RASTER_VERTICAL_COUNTER_MASK,
                RASTER_VERTICAL_COUNTER_MASK,
                0,
            ],
            scanline: 0,
            main_cpu_cycle_in_scanline: 0,
        }
    }
}

impl Cps2RasterTiming {
    pub(crate) fn valid_state(&self) -> bool {
        self.scanline < CPS2_SCANLINES_PER_FRAME
            && u32::from(self.main_cpu_cycle_in_scanline) <= CPS2_MAIN_CPU_CYCLES_PER_SCANLINE
            && [self.counter, self.reload]
                .iter()
                .all(|v| v[0] <= 511 && v[1] <= 511 && v[2] <= 255)
    }

    pub(crate) fn begin_scanline(&mut self, scanline: u16) -> Cps2RasterScanlineEvents {
        debug_assert!(scanline < CPS2_SCANLINES_PER_FRAME);
        self.scanline = scanline;
        self.main_cpu_cycle_in_scanline = 0;

        let mut raster_irq_pending = false;
        for index in 0..2 {
            self.counter[index] = if scanline == 0 {
                self.reload[index]
            } else {
                self.counter[index].wrapping_sub(1) & RASTER_VERTICAL_COUNTER_MASK
            };
            raster_irq_pending |= self.counter[index] == 0;
        }

        self.counter[2] = self.reload[2];
        Cps2RasterScanlineEvents {
            vblank_irq2: scanline == CPS2_VBLANK_SCANLINE,
            raster_irq4_delay_cycles: raster_irq_pending.then(|| u32::from(self.counter[2]) * 4),
        }
    }

    pub(crate) fn set_main_cpu_cycle_in_scanline(&mut self, cycle: u32) {
        debug_assert!(cycle <= CPS2_MAIN_CPU_CYCLES_PER_SCANLINE);
        self.main_cpu_cycle_in_scanline = cycle as u16;
    }

    pub(crate) fn read_cps_b_word(&self, byte_offset: u32, stored: u16) -> Option<u16> {
        match byte_offset {
            0x0e => {
                let elapsed_two_pixel_units = self.main_cpu_cycle_in_scanline / 4;
                let remaining = self.counter[2].wrapping_sub(elapsed_two_pixel_units);
                Some(((remaining << 1) & 0x01fe) | (stored & 1))
            }
            0x10 => Some(self.counter[0] & RASTER_VERTICAL_COUNTER_MASK),
            0x12 => Some(self.counter[1] & RASTER_VERTICAL_COUNTER_MASK),
            _ => None,
        }
    }

    pub(crate) fn write_cps_b_word(&mut self, byte_offset: u32, value: u16) {
        match byte_offset {
            0x0e => self.reload[2] = (value >> 1) & RASTER_HORIZONTAL_COUNTER_MASK,
            0x10 | 0x12 => {
                let index = ((byte_offset - 0x10) / 2) as usize;
                self.reload[index] = value & RASTER_VERTICAL_COUNTER_MASK;
                if value & 0x8000 != 0 {
                    self.counter[index] = self.reload[index];
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_scanline_geometry_schedules_vblank_without_default_raster_irq() {
        let mut raster = Cps2RasterTiming::default();
        let mut vblank_lines = Vec::new();
        let mut raster_lines = Vec::new();

        for scanline in 0..CPS2_SCANLINES_PER_FRAME {
            let events = raster.begin_scanline(scanline);
            if events.vblank_irq2 {
                vblank_lines.push(scanline);
            }
            if events.raster_irq4_delay_cycles.is_some() {
                raster_lines.push(scanline);
            }
        }

        assert_eq!(vblank_lines, vec![CPS2_VBLANK_SCANLINE]);
        assert!(raster_lines.is_empty());
        assert_eq!(
            u32::from(CPS2_SCANLINES_PER_FRAME) * CPS2_MAIN_CPU_CYCLES_PER_SCANLINE,
            268_288
        );
    }

    #[test]
    fn vertical_match_and_horizontal_delay_follow_cps_b_reload_registers() {
        let mut raster = Cps2RasterTiming::default();
        raster.write_cps_b_word(0x0e, 0x0006); // three two-pixel units
        raster.write_cps_b_word(0x10, 0x8002); // reload and manually arm counter 0

        assert_eq!(raster.begin_scanline(0).raster_irq4_delay_cycles, None);
        assert_eq!(raster.read_cps_b_word(0x10, 0xffff), Some(2));
        assert_eq!(raster.begin_scanline(1).raster_irq4_delay_cycles, None);
        assert_eq!(raster.begin_scanline(2).raster_irq4_delay_cycles, Some(12));

        raster.set_main_cpu_cycle_in_scanline(4);
        assert_eq!(raster.read_cps_b_word(0x0e, 1), Some(5));
    }

    #[test]
    fn manual_reload_and_counter_reads_are_independent_for_both_vertical_counters() {
        let mut raster = Cps2RasterTiming::default();
        raster.write_cps_b_word(0x10, 0x8123);
        raster.write_cps_b_word(0x12, 0x8045);

        assert_eq!(raster.read_cps_b_word(0x10, 0), Some(0x123));
        assert_eq!(raster.read_cps_b_word(0x12, 0), Some(0x045));

        raster.begin_scanline(1);
        assert_eq!(raster.read_cps_b_word(0x10, 0), Some(0x122));
        assert_eq!(raster.read_cps_b_word(0x12, 0), Some(0x044));
    }
}
