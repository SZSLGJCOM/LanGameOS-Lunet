//! MVS LSPC timing registers: video control, display-position timer, and
//! interrupt acknowledge.
//!
//! Register semantics follow the board reference documented in MAME's
//! `neogeo_v.cpp` / `neogeo.cpp` (BSD-3-Clause, Bryan McPhail, Ernesto Corvi,
//! Andrew Prime, Zsolt Vasvari et al.): register 3 (`0x3c0006`) reads the
//! vertical counter and auto-animation phase and writes the animation speed
//! and timer control; registers 4/5 load the 32-bit display counter; register
//! 6 acknowledges interrupts. The timer counts 6 MHz pixel clocks.

use serde::{Deserialize, Serialize};

/// Pixel clocks per scanline (`NEOGEO_HTOTAL`).
pub const MVS_PIXELS_PER_SCANLINE: u32 = 0x180;
/// Scanlines per frame (`NEOGEO_VTOTAL`).
pub const MVS_SCANLINES_PER_FRAME: u16 = 0x108;
/// First visible scanline (`NEOGEO_VBEND`).
pub const MVS_FIRST_VISIBLE_SCANLINE: u16 = 0x010;
/// First vertical-blank scanline (`NEOGEO_VBSTART`).
pub const MVS_VBLANK_START_SCANLINE: u16 = 0x0f0;

/// Interrupt priority level of the vertical-blank interrupt.
pub const MVS_VBLANK_IRQ_LEVEL: u8 = 1;
/// Interrupt priority level of the display-position (raster) interrupt.
pub const MVS_TIMER_IRQ_LEVEL: u8 = 2;
/// Interrupt priority level of the cold-boot interrupt.
pub const MVS_COLD_BOOT_IRQ_LEVEL: u8 = 3;

const IRQ2_ENABLE: u8 = 0x10;
const IRQ2_LOAD_RELATIVE: u8 = 0x20;
const IRQ2_AUTOLOAD_VBLANK: u8 = 0x40;
const IRQ2_AUTOLOAD_REPEAT: u8 = 0x80;

/// Volatile LSPC timing state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeoGeoMvsLspc {
    auto_animation_speed: u8,
    auto_animation_disabled: bool,
    auto_animation_counter: u8,
    auto_animation_frame_counter: u8,
    timer_control: u8,
    display_counter: u32,
    /// Pixel clocks until the display-position timer fires, if armed.
    timer_remaining: Option<u64>,
    vblank_pending: bool,
    timer_pending: bool,
    cold_boot_pending: bool,
    scanline: u16,
}

impl Default for NeoGeoMvsLspc {
    fn default() -> Self {
        Self {
            auto_animation_speed: 0,
            auto_animation_disabled: false,
            auto_animation_counter: 0,
            auto_animation_frame_counter: 0,
            timer_control: 0,
            display_counter: 0,
            timer_remaining: None,
            vblank_pending: false,
            timer_pending: false,
            // The board starts with IRQ3 asserted until the BIOS acknowledges it.
            cold_boot_pending: true,
            scanline: 0,
        }
    }
}

impl NeoGeoMvsLspc {
    /// Register 3 read: `AAAA AAAA A??? BCCC` (vertical counter, PAL flag,
    /// auto-animation phase). The counter chain runs 0xf8..=0x1ff.
    pub fn video_control(&self) -> u16 {
        let mut counter = self.scanline + 0x100;
        if counter >= 0x200 {
            counter -= MVS_SCANLINES_PER_FRAME;
        }
        (counter << 7) | u16::from(self.auto_animation_counter & 0x07)
    }

    pub(crate) fn write_video_control(&mut self, value: u16) {
        self.auto_animation_speed = (value >> 8) as u8;
        self.auto_animation_disabled = value & 0x0008 != 0;
        self.timer_control = (value & 0x00f0) as u8;
    }

    pub(crate) fn write_display_counter_high(&mut self, value: u16) {
        self.display_counter = (self.display_counter & 0x0000_ffff) | (u32::from(value) << 16);
    }

    pub(crate) fn write_display_counter_low(&mut self, value: u16) {
        self.display_counter = (self.display_counter & 0xffff_0000) | u32::from(value);
        if self.timer_control & IRQ2_LOAD_RELATIVE != 0 {
            self.reload_timer();
        }
    }

    pub(crate) fn acknowledge(&mut self, value: u16) {
        if value & 0x01 != 0 {
            self.cold_boot_pending = false;
        }
        if value & 0x02 != 0 {
            self.timer_pending = false;
        }
        if value & 0x04 != 0 {
            self.vblank_pending = false;
        }
    }

    /// Highest asserted interrupt level, or zero when no line is asserted.
    pub fn pending_irq_level(&self) -> u8 {
        if self.cold_boot_pending {
            MVS_COLD_BOOT_IRQ_LEVEL
        } else if self.timer_pending {
            MVS_TIMER_IRQ_LEVEL
        } else if self.vblank_pending {
            MVS_VBLANK_IRQ_LEVEL
        } else {
            0
        }
    }

    pub const fn scanline(&self) -> u16 {
        self.scanline
    }

    pub const fn auto_animation_counter(&self) -> u8 {
        self.auto_animation_counter
    }

    pub const fn auto_animation_disabled(&self) -> bool {
        self.auto_animation_disabled
    }

    pub const fn display_counter(&self) -> u32 {
        self.display_counter
    }

    pub(crate) fn set_scanline(&mut self, scanline: u16) {
        self.scanline = scanline % MVS_SCANLINES_PER_FRAME;
    }

    /// Vertical-blank start: assert IRQ1, step auto-animation, and reload the
    /// display timer when its vblank autoload bit is set.
    pub(crate) fn enter_vblank(&mut self) {
        self.vblank_pending = true;
        if self.auto_animation_frame_counter == 0 {
            self.auto_animation_frame_counter = self.auto_animation_speed;
            self.auto_animation_counter = self.auto_animation_counter.wrapping_add(1);
        } else {
            self.auto_animation_frame_counter -= 1;
        }
        if self.timer_control & IRQ2_AUTOLOAD_VBLANK != 0 {
            self.reload_timer();
        }
    }

    /// Advances the display-position timer by `pixels` pixel clocks.
    pub(crate) fn advance_pixels(&mut self, pixels: u64) {
        let mut budget = pixels;
        while let Some(remaining) = self.timer_remaining {
            if remaining > budget {
                self.timer_remaining = Some(remaining - budget);
                return;
            }
            budget -= remaining;
            self.timer_remaining = None;
            if self.timer_control & IRQ2_ENABLE != 0 {
                self.timer_pending = true;
            }
            if self.timer_control & IRQ2_AUTOLOAD_REPEAT != 0 {
                self.reload_timer();
            }
        }
    }

    fn reload_timer(&mut self) {
        self.timer_remaining = Some(u64::from(self.display_counter) + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cold_boot_irq_is_asserted_until_acknowledged() {
        let mut lspc = NeoGeoMvsLspc::default();
        assert_eq!(lspc.pending_irq_level(), MVS_COLD_BOOT_IRQ_LEVEL);
        lspc.acknowledge(0x0001);
        assert_eq!(lspc.pending_irq_level(), 0);
    }

    #[test]
    fn video_control_reports_counter_chain_and_animation_phase() {
        let mut lspc = NeoGeoMvsLspc::default();
        lspc.set_scanline(0);
        assert_eq!(lspc.video_control() >> 7, 0x100);
        lspc.set_scanline(0xff);
        assert_eq!(lspc.video_control() >> 7, 0x1ff);
        lspc.set_scanline(0x100);
        assert_eq!(lspc.video_control() >> 7, 0x200 - 0x108);
        lspc.enter_vblank();
        assert_eq!(lspc.video_control() & 7, 1);
    }

    #[test]
    fn auto_animation_waits_speed_frames_between_steps() {
        let mut lspc = NeoGeoMvsLspc::default();
        lspc.acknowledge(0x0007);
        lspc.write_video_control(0x0200);
        lspc.enter_vblank();
        assert_eq!(lspc.auto_animation_counter(), 1);
        lspc.enter_vblank();
        lspc.enter_vblank();
        assert_eq!(lspc.auto_animation_counter(), 1);
        lspc.enter_vblank();
        assert_eq!(lspc.auto_animation_counter(), 2);
        assert_eq!(lspc.pending_irq_level(), MVS_VBLANK_IRQ_LEVEL);
        lspc.acknowledge(0x0004);
        assert_eq!(lspc.pending_irq_level(), 0);
    }

    #[test]
    fn relative_load_fires_after_counter_plus_one_pixels_and_repeats() {
        let mut lspc = NeoGeoMvsLspc::default();
        lspc.acknowledge(0x0001);
        lspc.write_video_control(u16::from(
            IRQ2_ENABLE | IRQ2_LOAD_RELATIVE | IRQ2_AUTOLOAD_REPEAT,
        ));
        lspc.write_display_counter_high(0);
        lspc.write_display_counter_low(383);
        lspc.advance_pixels(383);
        assert_eq!(lspc.pending_irq_level(), 0);
        lspc.advance_pixels(1);
        assert_eq!(lspc.pending_irq_level(), MVS_TIMER_IRQ_LEVEL);
        lspc.acknowledge(0x0002);
        lspc.advance_pixels(384);
        assert_eq!(lspc.pending_irq_level(), MVS_TIMER_IRQ_LEVEL);
    }

    #[test]
    fn disabled_timer_expires_without_asserting_irq2() {
        let mut lspc = NeoGeoMvsLspc::default();
        lspc.acknowledge(0x0001);
        lspc.write_video_control(u16::from(IRQ2_LOAD_RELATIVE));
        lspc.write_display_counter_low(10);
        lspc.advance_pixels(100);
        assert_eq!(lspc.pending_irq_level(), 0);
    }

    #[test]
    fn vblank_autoload_arms_the_timer() {
        let mut lspc = NeoGeoMvsLspc::default();
        lspc.acknowledge(0x0001);
        lspc.write_display_counter_low(4);
        lspc.write_video_control(u16::from(IRQ2_ENABLE | IRQ2_AUTOLOAD_VBLANK));
        lspc.advance_pixels(1_000);
        assert_eq!(lspc.pending_irq_level(), 0);
        lspc.enter_vblank();
        lspc.acknowledge(0x0004);
        lspc.advance_pixels(5);
        assert_eq!(lspc.pending_irq_level(), MVS_TIMER_IRQ_LEVEL);
    }
}
