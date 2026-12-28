//! One desktop per game launch. Surface replacement changes presentation bounds,
//! never the desktop under a running Wine game or Steam client.

use lunet_components::game_config::{DisplayMode, GameConfig, RESOLUTION_ENV, parse_resolution};
use lunet_pc_runtime::compositor::ScaleMode;
use std::sync::atomic::{AtomicU32, Ordering};

const DEFAULT_DESKTOP: (i32, i32) = (1280, 800);

/// A surface readback takes precedence over the compositor's estimate until cleared.
pub(crate) fn framegen_panel_hz(observed_mhz: u32, compositor_mhz: i32) -> u32 {
    let mhz = if observed_mhz > 0 {
        observed_mhz
    } else {
        compositor_mhz.max(0) as u32
    };
    (mhz.saturating_add(500) / 1000).clamp(1, 240)
}

/// The UI may update the cap more than once before the next dispatch.
/// Publish cap and cause together. A clear (zero) differs from no update.
pub(crate) struct PendingFrameBudget(AtomicU32);

impl PendingFrameBudget {
    const EMPTY: u32 = u32::MAX;
    const THERMAL: u32 = 1 << 31;

    pub fn new() -> Self {
        Self(AtomicU32::new(Self::EMPTY))
    }

    pub fn publish(&self, fps: i32, limited: bool) -> bool {
        use lunet_components::game_config::{MAX_FPS_LIMIT, MIN_FPS_LIMIT};
        let Ok(fps) = u32::try_from(fps) else {
            return false;
        };
        if !(MIN_FPS_LIMIT..=MAX_FPS_LIMIT).contains(&fps) && (fps != 0 || limited) {
            return false;
        }
        self.0.store(
            if limited { fps | Self::THERMAL } else { fps },
            Ordering::Release,
        );
        true
    }

    /// Only the compositor consumes updates. Avoid a write on every input or frame wake.
    pub fn take(&self) -> Option<(Option<u32>, bool)> {
        if self.0.load(Ordering::Acquire) == Self::EMPTY {
            return None;
        }
        let raw = self.0.swap(Self::EMPTY, Ordering::AcqRel);
        let fps = raw & !Self::THERMAL;
        Some(((fps != 0).then_some(fps), raw & Self::THERMAL != 0))
    }
}

pub(crate) struct GuestDisplay {
    pub desktop: (i32, i32),
    pub mode: ScaleMode,
    wine_desktop: bool,
}

impl GuestDisplay {
    pub fn resolve(
        game: Option<&GameConfig>,
        window: (u32, u32),
        explicit: Option<(i32, i32)>,
    ) -> Self {
        let mode = game.map_or(DisplayMode::Smart, GameConfig::effective_display_mode);
        let fixed = game
            .and_then(|g| g.resolution.as_deref())
            .and_then(parse_resolution)
            .map(|(w, h)| (w as i32, h as i32));
        let desktop = explicit.unwrap_or_else(|| {
            if mode == DisplayMode::Smart && window.0 > 0 && window.1 > 0 {
                adaptive_desktop(window, fixed.map_or(720, |(_, h)| h))
            } else {
                fixed.unwrap_or(DEFAULT_DESKTOP)
            }
        });
        Self {
            desktop,
            mode: match mode {
                DisplayMode::Smart | DisplayMode::Fit => ScaleMode::FitLetterbox,
                DisplayMode::Crop => ScaleMode::FillCrop,
                DisplayMode::Stretch => ScaleMode::Stretch,
            },
            // A sized Xwayland output doesn't require an explorer.exe virtual
            // desktop. Keep that wrapper opt-in for games that requested one.
            wine_desktop: fixed.is_some(),
        }
    }

    /// Use the *advertised* (already scaled) Wayland size for all guest clients.
    /// A single pixel of disagreement rejects a fullscreen host-export swapchain.
    pub fn apply_to_env(&self, env: &mut Vec<(String, String)>, (w, h): (i32, i32)) {
        let mut geometry = vec![
            ("BL_WIDTH".to_owned(), w.to_string()),
            ("BL_HEIGHT".to_owned(), h.to_string()),
            ("LUNET_BL_SCALED".to_owned(), "1".to_owned()),
            ("LUNET_GUEST_OUTPUT_WIDTH".to_owned(), w.to_string()),
            ("LUNET_GUEST_OUTPUT_HEIGHT".to_owned(), h.to_string()),
        ];
        if self.wine_desktop {
            geometry.push((RESOLUTION_ENV.to_owned(), format!("{w}x{h}")));
        }
        crate::guest_components::merge_env(env, geometry);
    }
}

fn adaptive_desktop((w, h): (u32, u32), height: i32) -> (i32, i32) {
    // The game session is landscape even when launched during rotation. Round
    // width to an even pixel and respect the Vulkan bridge's 4096 extent limit.
    let (long, short) = (i64::from(w.max(h)), i64::from(w.min(h)));
    let height = i64::from(height);
    let width = (height * long + short) / (2 * short) * 2;
    if width > 4096 {
        (4096, ((4096 * short + long / 2) / long).max(1) as i32)
    } else {
        (width as i32, height as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_latest_complete_budget_crosses_the_dispatch_boundary() {
        let pending = PendingFrameBudget::new();
        assert_eq!(pending.take(), None);
        assert!(pending.publish(60, false));
        assert!(pending.publish(30, true));
        for invalid in [-1, 0, 14, 241] {
            assert!(!pending.publish(invalid, true));
        }
        assert_eq!(pending.take(), Some((Some(30), true)));
        assert_eq!(pending.take(), None);
        assert!(pending.publish(30, false));
        assert_eq!(pending.take(), Some((Some(30), false)));
        assert!(pending.publish(0, false));
        assert_eq!(pending.take(), Some((None, false)));
    }

    #[test]
    fn panel_readback_wins_until_cleared_and_rounds_fractional_refresh() {
        for (readback, guest, hz) in [
            (89_999, 120_000, 90),
            (59_940, 90_000, 60),
            (24_000, 120_000, 24),
            (0, 119_880, 120),
            (0, 89_999, 90),
            (184_999, 45_000, 185),
            (360_000, 60_000, 240),
        ] {
            assert_eq!(framegen_panel_hz(readback, guest), hz);
        }
    }

    #[test]
    fn smart_sizes_follow_the_available_landscape_surface() {
        for (window, resolution, expected) in [
            ((2400, 1080), None, (1600, 720)),
            ((2412, 1080), None, (1608, 720)),
            ((1080, 2400), Some("1600x900"), (2000, 900)),
            ((2400, 1080), Some("1920x1080"), (2400, 1080)),
            ((1920, 1080), None, (1280, 720)),
            ((1920, 1200), None, (1152, 720)),
            ((2560, 1920), Some("1024x768"), (1024, 768)),
            ((2560, 1440), Some("7680x4320"), (4096, 2304)),
            ((0, 0), None, DEFAULT_DESKTOP),
        ] {
            let config = GameConfig {
                display_mode: Some(DisplayMode::Smart),
                resolution: resolution.map(str::to_owned),
                ..GameConfig::default()
            };
            let plan = GuestDisplay::resolve(Some(&config), window, None);
            assert_eq!(plan.desktop, expected);
            assert_eq!(plan.mode, ScaleMode::FitLetterbox);
        }
        let steam = GuestDisplay::resolve(None, (2400, 1080), None);
        assert_eq!(steam.desktop, (1600, 720));
        let mut env = Vec::new();
        steam.apply_to_env(&mut env, steam.desktop);
        assert!(!env.iter().any(|(key, _)| key == RESOLUTION_ENV));
    }

    #[test]
    fn explicit_size_and_saved_fixed_modes_are_not_rewritten() {
        let mut config = GameConfig { resolution: Some("1024x768".into()), ..GameConfig::default() };
        for (mode, expected) in [
            (None, ScaleMode::FitLetterbox),
            (Some(DisplayMode::Fit), ScaleMode::FitLetterbox),
            (Some(DisplayMode::Crop), ScaleMode::FillCrop),
            (Some(DisplayMode::Stretch), ScaleMode::Stretch),
        ] {
            config.display_mode = mode;
            let plan = GuestDisplay::resolve(Some(&config), (2400, 1080), None);
            assert_eq!(plan.desktop, (1024, 768));
            assert_eq!(plan.mode, expected);
        }
        let probe = GuestDisplay::resolve(None, (2400, 1080), Some((1280, 800)));
        assert_eq!(probe.desktop, (1280, 800));
    }

    #[test]
    fn scaled_wine_desktop_and_vulkan_match_xwayland_without_double_scaling() {
        let config = GameConfig {
            display_mode: Some(DisplayMode::Smart),
            resolution: Some("1280x720".into()),
            render_scale: Some(75),
            ..GameConfig::default()
        };
        let plan = GuestDisplay::resolve(Some(&config), (2400, 1080), None);
        assert_eq!(plan.desktop, (1600, 720));
        let mut env = config.env_for(None);
        env.push(("BL_WIDTH".into(), "1280".into()));
        plan.apply_to_env(&mut env, (1200, 540));
        for (key, expected) in [
            ("BL_WIDTH", "1200"), ("BL_HEIGHT", "540"), ("LUNET_BL_SCALED", "1"),
            ("LUNET_GUEST_OUTPUT_WIDTH", "1200"), ("LUNET_GUEST_OUTPUT_HEIGHT", "540"),
            (RESOLUTION_ENV, "1200x540"),
        ] {
            let values: Vec<_> = env.iter().filter(|(k, _)| k == key).map(|(_, v)| v.as_str()).collect();
            assert_eq!(values, [expected], "{key}");
        }
        assert_eq!(config.resolution.as_deref(), Some("1280x720"));
    }
}
