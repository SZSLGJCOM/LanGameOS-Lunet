//! Display enumeration, virtual-display detection and client resolution/refresh matching.

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayModeSpec {
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayDescriptor {
    /// GDI device name, e.g. `\\.\DISPLAY1`.
    pub device_name: String,
    pub adapter_name: String,
    pub monitor_name: String,
    pub primary: bool,
    pub virtual_display: bool,
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
    pub modes: Vec<DisplayModeSpec>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DisplaySelection {
    Primary,
    VirtualPreferred,
    Named(String),
}

impl DisplaySelection {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("display cannot be empty".to_owned());
        }
        match trimmed.to_ascii_lowercase().as_str() {
            "primary" => Ok(Self::Primary),
            "virtual-preferred" | "virtual" => Ok(Self::VirtualPreferred),
            _ => Ok(Self::Named(trimmed.to_owned())),
        }
    }
}

/// Identifies common virtual display drivers (SudoVDA, IddSampleDriver, Parsec VDD, etc.).
pub fn is_virtual_display_adapter(adapter: &str, monitor_name: &str) -> bool {
    let combined = format!("{adapter} {monitor_name}").to_ascii_lowercase();
    [
        "sudovda",
        "virtual display",
        "indirect display",
        "iddsampledriver",
        "parsec virtual",
        "amyuni",
        "lunet virtual",
        "sunshine",
        "virtual monitor",
    ]
    .iter()
    .any(|marker| combined.contains(marker))
}

/// Chooses the target display matching `selection`, falling back cleanly to primary when a
/// virtual display is absent.
pub fn pick_target_display<'a>(
    displays: &'a [DisplayDescriptor],
    selection: &DisplaySelection,
) -> Option<&'a DisplayDescriptor> {
    if displays.is_empty() {
        return None;
    }
    match selection {
        DisplaySelection::Primary => displays.iter().find(|d| d.primary).or_else(|| displays.first()),
        DisplaySelection::VirtualPreferred => displays
            .iter()
            .find(|d| d.virtual_display)
            .or_else(|| displays.iter().find(|d| d.primary))
            .or_else(|| displays.first()),
        DisplaySelection::Named(name) => displays
            .iter()
            .find(|d| d.device_name.eq_ignore_ascii_case(name))
            .or_else(|| {
                let lower = name.to_ascii_lowercase();
                displays.iter().find(|d| {
                    d.adapter_name.to_ascii_lowercase().contains(&lower)
                        || d.monitor_name.to_ascii_lowercase().contains(&lower)
                })
            }),
    }
}

/// Picks the best supported display mode matching the receiver's requested `(req_w, req_h, req_fps)`.
/// Exact resolution + refresh wins; otherwise prefers exact resolution with closest >= refresh,
/// then closest aspect-ratio-compatible resolution without exceeding client bounds when avoidable.
pub fn pick_best_mode(
    modes: &[DisplayModeSpec],
    req_w: u32,
    req_h: u32,
    req_fps: u16,
) -> Option<DisplayModeSpec> {
    if modes.is_empty() || req_w == 0 || req_h == 0 || req_fps == 0 {
        return None;
    }
    let target_fps = u32::from(req_fps);
    let target_aspect = f64::from(req_w) / f64::from(req_h);
    let target_pixels = u64::from(req_w) * u64::from(req_h);

    modes
        .iter()
        .filter(|m| m.width > 0 && m.height > 0 && m.refresh_hz > 0)
        .min_by_key(|m| {
            let exact_res = i32::from(!(m.width == req_w && m.height == req_h));
            let fits_or_near = i32::from(m.width > req_w && m.height > req_h);
            let aspect = f64::from(m.width) / f64::from(m.height);
            let aspect_diff = ((aspect - target_aspect).abs() * 1000.0).round() as u64;
            let pixels = u64::from(m.width) * u64::from(m.height);
            let pixel_diff = pixels.abs_diff(target_pixels);
            let refresh_penalty = if m.refresh_hz == target_fps {
                0u32
            } else if m.refresh_hz > target_fps {
                // Slight preference for >= target FPS (integer multiples or nearest higher)
                (m.refresh_hz - target_fps).min(1000)
            } else {
                1000 + (target_fps - m.refresh_hz)
            };
            (exact_res, aspect_diff, fits_or_near, pixel_diff, refresh_penalty)
        })
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_displays() -> Vec<DisplayDescriptor> {
        vec![
            DisplayDescriptor {
                device_name: r"\\.\DISPLAY1".to_owned(),
                adapter_name: "NVIDIA GeForce RTX".to_owned(),
                monitor_name: "Generic PnP Monitor".to_owned(),
                primary: true,
                virtual_display: false,
                width: 2560,
                height: 1440,
                refresh_hz: 144,
                modes: vec![
                    DisplayModeSpec { width: 2560, height: 1440, refresh_hz: 144 },
                    DisplayModeSpec { width: 1920, height: 1080, refresh_hz: 60 },
                    DisplayModeSpec { width: 1920, height: 1080, refresh_hz: 120 },
                ],
            },
            DisplayDescriptor {
                device_name: r"\\.\DISPLAY2".to_owned(),
                adapter_name: "SudoMaker Virtual Display Adapter".to_owned(),
                monitor_name: "SudoVDA HDR Monitor".to_owned(),
                primary: false,
                virtual_display: true,
                width: 1920,
                height: 1080,
                refresh_hz: 60,
                modes: vec![
                    DisplayModeSpec { width: 1920, height: 1080, refresh_hz: 60 },
                    DisplayModeSpec { width: 2322, height: 1038, refresh_hz: 120 },
                    DisplayModeSpec { width: 1280, height: 800, refresh_hz: 60 },
                ],
            },
        ]
    }

    #[test]
    fn virtual_preferred_picks_sudovda_and_falls_back_to_primary() {
        let displays = sample_displays();
        assert!(displays[1].virtual_display);
        assert!(!displays[0].virtual_display);
        assert_eq!(
            pick_target_display(&displays, &DisplaySelection::VirtualPreferred)
                .unwrap()
                .device_name,
            r"\\.\DISPLAY2"
        );
        assert_eq!(
            pick_target_display(&displays[..1], &DisplaySelection::VirtualPreferred)
                .unwrap()
                .device_name,
            r"\\.\DISPLAY1"
        );
        assert_eq!(
            pick_target_display(&displays, &DisplaySelection::Named(r"\\.\DISPLAY2".into()))
                .unwrap()
                .device_name,
            r"\\.\DISPLAY2"
        );
    }

    #[test]
    fn pick_best_mode_prefers_exact_phone_resolution_and_refresh() {
        let displays = sample_displays();
        let best = pick_best_mode(&displays[1].modes, 2322, 1038, 120).unwrap();
        assert_eq!(
            best,
            DisplayModeSpec {
                width: 2322,
                height: 1038,
                refresh_hz: 120
            }
        );

        let fallback = pick_best_mode(&displays[0].modes, 1920, 1080, 90).unwrap();
        assert_eq!(fallback, DisplayModeSpec { width: 1920, height: 1080, refresh_hz: 120 });
    }
}
