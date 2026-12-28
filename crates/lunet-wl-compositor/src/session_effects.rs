//! The guest worker changes these settings during startup and teardown. JNI
//! accepts live changes only while the matching session is active.
use crate::cas_sharpen::{
    self, SHARPEN_ENV, UPSCALE_ENV, UpscaleMode, parse_sharpen_strength, parse_upscale_mode,
};
use crate::framegen_policy::{self, FRAME_GEN_ENV, FrameGenMode, parse_frame_gen_mode};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

// One load gives the requested mode and its thermal constraint, including
// while Android edits the mode and the compositor consumes a new budget.
const THERMAL_LIMIT: u8 = 1 << 7;
static FILTER: AtomicU64 = AtomicU64::new(u64::MAX);
static GENERATION: AtomicU8 = AtomicU8::new(u8::MAX);

// Keep the mode and original f32 precision together so a frame cannot mix presets.
fn filter(mode: UpscaleMode, strength: f32) -> u64 {
    ((mode as u64) << 32) | u64::from(strength.to_bits())
}

pub fn current_filter() -> (UpscaleMode, f32) {
    match FILTER.load(Relaxed) {
        u64::MAX => (
            cas_sharpen::upscale_mode_from_env(),
            cas_sharpen::sharpen_strength_from_env(),
        ),
        raw => (
            UpscaleMode::from_native((raw >> 32) as i32),
            f32::from_bits(raw as u32),
        ),
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct GenerationPolicy {
    pub mode: FrameGenMode,
    pub thermal_limited: bool,
}

impl GenerationPolicy {
    fn from_raw(raw: u8) -> Self {
        if raw == u8::MAX {
            return Self {
                mode: framegen_policy::frame_gen_mode_from_env(),
                thermal_limited: false,
            };
        }
        let thermal_limited = raw & THERMAL_LIMIT != 0;
        let requested = FrameGenMode::from_native(i32::from(raw & !THERMAL_LIMIT));
        let mode = match requested {
            FrameGenMode::Adaptive if thermal_limited => FrameGenMode::Off,
            other => other,
        };
        Self {
            mode,
            thermal_limited,
        }
    }
}

pub(crate) fn generation_policy() -> GenerationPolicy {
    GenerationPolicy::from_raw(GENERATION.load(Relaxed))
}

pub fn current_generation() -> FrameGenMode {
    generation_policy().mode
}

pub fn update_filter(mode: UpscaleMode, sharpen_pct: i32) -> bool {
    let next = filter(mode, sharpen_pct.clamp(0, 100) as f32 / 100.0);
    FILTER
        .try_update(Relaxed, Relaxed, |value| {
            (value != u64::MAX).then_some(next)
        })
        .is_ok()
}

fn change_generation(change: impl Fn(u8) -> u8) -> bool {
    let Ok(previous) = GENERATION.try_update(Relaxed, Relaxed, |raw| {
        (raw != u8::MAX).then(|| change(raw))
    }) else {
        return false;
    };
    let before = GenerationPolicy::from_raw(previous);
    let after = GenerationPolicy::from_raw(change(previous));
    if !after.mode.is_enabled()
        && (before.mode.is_enabled() || (!before.thermal_limited && after.thermal_limited))
    {
        // Invalidate the probe before the next direct submission. Release the
        // worker's images without resetting cumulative session counters.
        #[cfg(any(test, target_os = "android"))]
        crate::adaptive_scanout::reset();
        #[cfg(target_os = "android")]
        crate::android::framegen::retire_targets();
    }
    true
}

pub fn update_generation(mode: FrameGenMode) -> bool {
    change_generation(|raw| (raw & THERMAL_LIMIT) | mode as u8)
}

/// The guest worker owns one set of live effects. Even an unconfigured game may
/// change these from the session menu, so it must also clear them on exit.
#[must_use]
pub struct SessionEffects(());

impl SessionEffects {
    pub fn set_thermal_limit(&self, limited: bool) {
        change_generation(|raw| {
            if limited {
                raw | THERMAL_LIMIT
            } else {
                raw & !THERMAL_LIMIT
            }
        });
    }

    pub fn activate(env: &[(String, String)]) -> Self {
        // Resolve the launch environment once. A later game override wins.
        let value = |key: &str| {
            env.iter()
                .rev()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())
        };
        let sharpen = value(SHARPEN_ENV).map_or_else(cas_sharpen::sharpen_strength_from_env, |v| {
            parse_sharpen_strength(Some(v))
        });
        let upscale = value(UPSCALE_ENV).map_or_else(cas_sharpen::upscale_mode_from_env, |v| {
            parse_upscale_mode(Some(v))
        });
        let generation = value(FRAME_GEN_ENV)
            .map_or_else(framegen_policy::frame_gen_mode_from_env, |v| {
                parse_frame_gen_mode(Some(v))
            });
        FILTER.store(filter(upscale, sharpen), Relaxed);
        GENERATION.store(generation as u8, Relaxed);
        Self(())
    }
}

impl Drop for SessionEffects {
    fn drop(&mut self) {
        GENERATION.store(u8::MAX, Relaxed);
        FILTER.store(u64::MAX, Relaxed);
        framegen_policy::reset_stats();
    }
}

// Both this test and the presentation-rate test modify process-wide telemetry.
#[cfg(test)]
pub(crate) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    fn current() -> (f32, UpscaleMode, FrameGenMode) {
        let (mode, strength) = current_filter();
        (strength, mode, current_generation())
    }

    #[test]
    fn settings_and_live_edits_end_with_the_guest_even_without_a_game_profile() {
        let _serial = TEST_LOCK.lock().unwrap();
        let defaults = current();
        let configured = [
            (UPSCALE_ENV.to_owned(), "off".to_owned()),
            (SHARPEN_ENV.to_owned(), "medium".to_owned()),
            (UPSCALE_ENV.to_owned(), "fsr1".to_owned()),
            (FRAME_GEN_ENV.to_owned(), "auto".to_owned()),
        ];
        {
            let _guest = SessionEffects::activate(&configured);
            assert_eq!(current(), (0.55, UpscaleMode::Fsr1, FrameGenMode::Adaptive));
        }
        assert_eq!(current(), defaults);

        let live = if defaults.0 == 1.0 { 0.0 } else { 1.0 };
        {
            let _guest = SessionEffects::activate(&[]);
            assert_eq!(current(), defaults);
            assert!(update_filter(UpscaleMode::Fsr1, 45));
            assert_eq!(current_filter(), (UpscaleMode::Fsr1, 0.45));
            assert!(update_filter(
                UpscaleMode::Cas,
                if live > 0.0 { 101 } else { -1 }
            ));
            assert!(update_generation(FrameGenMode::X2));
            assert_eq!(current(), (live, UpscaleMode::Cas, FrameGenMode::X2));
        }
        assert_eq!(current(), defaults);
        assert!(!update_filter(UpscaleMode::Fsr1, 45));
        assert!(!update_generation(FrameGenMode::Adaptive));
        assert_eq!(current(), defaults);

        let _next = SessionEffects::activate(&[]);
        assert_eq!(current(), defaults);
    }
}
