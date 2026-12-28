//! Shared CPS-2 raw raster and CPU timing geometry.
//!
//! These constants keep the bounded main/audio probes on one hardware frame
//! boundary. They do not implement raster effects or make the probes
//! cycle-accurate board runtimes.

const CPS2_PIXEL_CLOCK_HZ: u64 = 8_000_000;
const CPS2_HORIZONTAL_TOTAL: u64 = 512;
const CPS2_VERTICAL_TOTAL: u64 = 262;
const CPS2_RASTER_CLOCKS_PER_FRAME: u64 = CPS2_HORIZONTAL_TOTAL * CPS2_VERTICAL_TOTAL;

pub const CPS2_MAIN_CPU_HZ: u64 = 16_000_000;
pub const CPS2_AUDIO_CPU_HZ: u64 = 8_000_000;
pub const CPS2_MAIN_CPU_CYCLES_PER_FRAME: u32 =
    ((CPS2_MAIN_CPU_HZ / CPS2_PIXEL_CLOCK_HZ) * CPS2_RASTER_CLOCKS_PER_FRAME) as u32;
pub const CPS2_AUDIO_CPU_T_STATES_PER_FRAME: u32 =
    ((CPS2_AUDIO_CPU_HZ / CPS2_PIXEL_CLOCK_HZ) * CPS2_RASTER_CLOCKS_PER_FRAME) as u32;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_raster_geometry_gives_exact_main_and_audio_frame_budgets() {
        assert_eq!(CPS2_RASTER_CLOCKS_PER_FRAME, 512 * 262);
        assert_eq!(CPS2_MAIN_CPU_CYCLES_PER_FRAME, 268_288);
        assert_eq!(CPS2_AUDIO_CPU_T_STATES_PER_FRAME, 134_144);
    }
}
