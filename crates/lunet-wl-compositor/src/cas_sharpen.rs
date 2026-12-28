//! Pure configuration and uniform math for single-pass GLES2 Contrast Adaptive Sharpening (CAS).
//!
//! Opt-in via `LUNET_PRESENT_SHARPEN` (default `0.0` = disabled, zero extra texture fetches).
//! When enabled (`0.0 < strength <= 1.0`) and presenting at 1:1 or upscaling (`dst >= src`), the
//! existing GLES2 `shm_program` / `program` draw call runs a lightweight 5-tap contrast-clamped
//! sharpening kernel with zero extra render passes. Automatically suppresses sharpening during
//! downscale (`dst < src`) to avoid aliasing/ringing.

/// Environment variable controlling single-pass present CAS/RCAS sharpening strength (`0.0..=1.0`,
/// or preset tokens `off`, `low`, `medium`/`on`, `high`).
pub const SHARPEN_ENV: &str = "LUNET_PRESENT_SHARPEN";

/// Environment variable controlling present spatial upscaler mode (`off`, `cas`, `fsr1`).
pub const UPSCALE_ENV: &str = "LUNET_PRESENT_UPSCALE";

/// Single-pass GLES2 present spatial upscaler mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum UpscaleMode {
    #[default]
    Off = 0,
    Cas = 1,
    Fsr1 = 2,
}

impl UpscaleMode {
    pub const fn from_native(raw: i32) -> Self {
        match raw {
            1 => Self::Cas,
            2 => Self::Fsr1,
            _ => Self::Off,
        }
    }

    pub fn as_gl_int(self) -> i32 {
        self as i32
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Cas => "cas",
            Self::Fsr1 => "fsr1",
        }
    }
}

/// Parse an optional `LUNET_PRESENT_UPSCALE` value (`off` | `cas` | `fsr1`).
pub fn parse_upscale_mode(raw: Option<&str>) -> UpscaleMode {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return UpscaleMode::Off;
    };
    if s.eq_ignore_ascii_case("fsr1") || s.eq_ignore_ascii_case("fsr") || s == "2" {
        UpscaleMode::Fsr1
    } else if s.eq_ignore_ascii_case("cas") || s == "1" {
        UpscaleMode::Cas
    } else {
        UpscaleMode::Off
    }
}

/// Read [`UPSCALE_ENV`] from the current process environment.
pub fn upscale_mode_from_env() -> UpscaleMode {
    parse_upscale_mode(std::env::var(UPSCALE_ENV).ok().as_deref())
}

/// Parse an optional `LUNET_PRESENT_SHARPEN` value into `[0.0, 1.0]`.
/// Invalid, negative, NaN, or unset values return `0.0` (disabled).
pub fn parse_sharpen_strength(raw: Option<&str>) -> f32 {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return 0.0;
    };
    if s.eq_ignore_ascii_case("off")
        || s.eq_ignore_ascii_case("false")
        || s.eq_ignore_ascii_case("no")
    {
        return 0.0;
    }
    if s.eq_ignore_ascii_case("low") {
        return 0.35;
    }
    if s.eq_ignore_ascii_case("medium")
        || s.eq_ignore_ascii_case("on")
        || s.eq_ignore_ascii_case("true")
        || s.eq_ignore_ascii_case("yes")
    {
        return 0.55;
    }
    if s.eq_ignore_ascii_case("high") {
        return 0.80;
    }
    match s.parse::<f32>() {
        Ok(v) if v.is_finite() && v > 0.0 => v.clamp(0.0, 1.0),
        _ => 0.0,
    }
}

/// Read [`SHARPEN_ENV`] from the current process environment.
pub fn sharpen_strength_from_env() -> f32 {
    parse_sharpen_strength(std::env::var(SHARPEN_ENV).ok().as_deref())
}

/// Compute `(effective_strength, texel_step_x, texel_step_y)` uniforms for a present pass.
///
/// Suppresses sharpening (`0.0`) when disabled, when dimensions are invalid, or when the frame
/// is being downscaled (`dst_w < src_w && dst_h < src_h`).
pub fn effective_cas_uniforms(
    strength: f32,
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> (f32, f32, f32) {
    if !strength.is_finite() || strength <= 0.001 || src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return (0.0, 0.0, 0.0);
    }
    if dst_w < src_w && dst_h < src_h {
        return (0.0, 0.0, 0.0);
    }
    (
        strength.clamp(0.0, 1.0),
        1.0 / (src_w as f32),
        1.0 / (src_h as f32),
    )
}

/// Compute `(gl_mode, sharpen_strength, texel_step_x, texel_step_y)` uniforms for a present pass.
///
/// If `mode == UpscaleMode::Off` and `strength > 0.001` (legacy `LUNET_PRESENT_SHARPEN` usage),
/// upgrades to `UpscaleMode::Cas`. Suppresses upscaling/sharpening when dimensions are invalid or
/// downscaling (`dst_w < src_w && dst_h < src_h`).
pub fn effective_upscale_uniforms(
    mode: UpscaleMode,
    strength: f32,
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> (i32, f32, f32, f32) {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 || (dst_w < src_w && dst_h < src_h) {
        return (0, 0.0, 0.0, 0.0);
    }
    let clean_s = if strength.is_finite() && strength > 0.001 {
        strength.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let effective_mode = match mode {
        UpscaleMode::Off if clean_s > 0.001 => UpscaleMode::Cas,
        UpscaleMode::Off => return (0, 0.0, 0.0, 0.0),
        UpscaleMode::Cas if clean_s <= 0.001 => return (0, 0.0, 0.0, 0.0),
        other => other,
    };
    (
        effective_mode.as_gl_int(),
        clean_s,
        1.0 / (src_w as f32),
        1.0 / (src_h as f32),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_sharpen_strength_defaults_off_and_clamps_values() {
        assert_eq!(parse_sharpen_strength(None), 0.0);
        assert_eq!(parse_sharpen_strength(Some("")), 0.0);
        assert_eq!(parse_sharpen_strength(Some("0")), 0.0);
        assert_eq!(parse_sharpen_strength(Some("off")), 0.0);
        assert_eq!(parse_sharpen_strength(Some("-0.5")), 0.0);
        assert_eq!(parse_sharpen_strength(Some("NaN")), 0.0);
        assert_eq!(parse_sharpen_strength(Some("inf")), 0.0);
        assert_eq!(parse_sharpen_strength(Some("low")), 0.35);
        assert_eq!(parse_sharpen_strength(Some("on")), 0.55);
        assert_eq!(parse_sharpen_strength(Some("MEDIUM")), 0.55);
        assert_eq!(parse_sharpen_strength(Some("high")), 0.80);
        assert_eq!(parse_sharpen_strength(Some("0.42")), 0.42);
        assert_eq!(parse_sharpen_strength(Some("2.5")), 1.0);
    }

    #[test]
    fn effective_cas_uniforms_enables_on_upscale_and_suppresses_downscale() {
        // 800p -> 1440p upscale: active with exact source texel step.
        let (s, tx, ty) = effective_cas_uniforms(0.6, 1280, 800, 2304, 1440);
        assert!((s - 0.6).abs() < 1e-6);
        assert!((tx - (1.0 / 1280.0)).abs() < 1e-7);
        assert!((ty - (1.0 / 800.0)).abs() < 1e-7);

        // 1:1 native present: active.
        let (s1, _, _) = effective_cas_uniforms(0.4, 1280, 720, 1280, 720);
        assert!((s1 - 0.4).abs() < 1e-6);

        // Downscale: suppressed to prevent aliasing.
        assert_eq!(effective_cas_uniforms(0.7, 1920, 1080, 1280, 720), (0.0, 0.0, 0.0));

        // Disabled or invalid dimensions: zeroed.
        assert_eq!(effective_cas_uniforms(0.0, 1280, 720, 2560, 1440), (0.0, 0.0, 0.0));
        assert_eq!(effective_cas_uniforms(0.5, 0, 720, 2560, 1440), (0.0, 0.0, 0.0));
    }

    #[test]
    fn upscale_mode_parsing_and_uniforms() {
        for mode in [UpscaleMode::Off, UpscaleMode::Cas, UpscaleMode::Fsr1] {
            assert_eq!(UpscaleMode::from_native(mode.as_gl_int()), mode);
        }
        assert_eq!(UpscaleMode::from_native(257), UpscaleMode::Off);
        assert_eq!(parse_upscale_mode(None), UpscaleMode::Off);
        assert_eq!(parse_upscale_mode(Some("cas")), UpscaleMode::Cas);
        assert_eq!(parse_upscale_mode(Some("FSR1")), UpscaleMode::Fsr1);
        assert_eq!(parse_upscale_mode(Some("fsr")), UpscaleMode::Fsr1);

        // Legacy sharpen-only promotes Off -> Cas.
        assert_eq!(
            effective_upscale_uniforms(UpscaleMode::Off, 0.55, 1280, 720, 2560, 1440).0,
            UpscaleMode::Cas.as_gl_int()
        );
        // FSR1 active even with strength=0.0 (EASU only) when upscaling.
        let (m, s, tx, ty) = effective_upscale_uniforms(UpscaleMode::Fsr1, 0.0, 1280, 720, 2560, 1440);
        assert_eq!(m, UpscaleMode::Fsr1.as_gl_int());
        assert_eq!(s, 0.0);
        assert!((tx - 1.0 / 1280.0).abs() < 1e-7);
        assert!((ty - 1.0 / 720.0).abs() < 1e-7);
        // Downscale suppresses both FSR1 and CAS.
        assert_eq!(
            effective_upscale_uniforms(UpscaleMode::Fsr1, 0.8, 1920, 1080, 1280, 720),
            (0, 0.0, 0.0, 0.0)
        );
    }
}
