//! Pure parts of the guest GPU probe: classify the GL renderer string a guest context reports and
//! check the clear-colour readback, so the device report says which rasterizer really ran.
//!
//! The probe answers one question for the Mali guest GPU stack: does a guest GL context land on
//! Zink over the pinned Vulkan driver (PanVK on Mali) or fall back to llvmpipe/softpipe? A renderer
//! string alone is not proof of correct rendering, so every context also clears to
//! [`CLEAR_RGBA`] and reads the pixel back.

pub mod vk_collect;

/// Clear colour every probed context draws; chosen so each channel differs and none saturates.
pub const CLEAR_RGBA: [f32; 4] = [0.25, 0.5, 0.75, 1.0];
/// Per-channel tolerance for the readback (UNORM8 rounding of [`CLEAR_RGBA`] differs by driver).
pub const READBACK_TOLERANCE: u8 = 2;

/// Which rasterizer a GL renderer string names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlBackend {
    /// Mesa Zink (GL on Vulkan); `device` is the Vulkan device it runs on, when the string names it.
    Zink {
        device: Option<String>,
    },
    Llvmpipe,
    Softpipe,
    /// Any other renderer (a native GL driver, or a string this probe does not know).
    Other,
}

impl GlBackend {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Zink { .. } => "zink",
            Self::Llvmpipe => "llvmpipe",
            Self::Softpipe => "softpipe",
            Self::Other => "other",
        }
    }

    /// True only for a GPU path; software rasterizers are the failure this probe looks for.
    pub fn is_gpu(&self) -> bool {
        matches!(self, Self::Zink { .. } | Self::Other)
    }
}

/// Classify `GL_RENDERER`. Mesa Zink reports `zink Vulkan <ver>(<device> (<driver>))`, e.g.
/// `zink Vulkan 1.4(Mali-G710 MC10 (MESA_PANVK))`; llvmpipe/softpipe report `llvmpipe (LLVM …)` and
/// `softpipe`.
pub fn classify_renderer(renderer: &str) -> GlBackend {
    let lower = renderer.trim().to_ascii_lowercase();
    if lower.starts_with("zink") {
        let device = renderer
            .find('(')
            .zip(renderer.rfind(')'))
            .filter(|(open, close)| open < close)
            .map(|(open, close)| renderer[open + 1..close].trim().to_owned())
            .filter(|d| !d.is_empty());
        return GlBackend::Zink { device };
    }
    if lower.starts_with("llvmpipe") {
        return GlBackend::Llvmpipe;
    }
    if lower.starts_with("softpipe") {
        return GlBackend::Softpipe;
    }
    GlBackend::Other
}

/// [`CLEAR_RGBA`] as the UNORM8 pixel a correct clear produces.
pub fn expected_rgba8() -> [u8; 4] {
    CLEAR_RGBA.map(|c| (c * 255.0).round() as u8)
}

/// Whether a read-back pixel matches [`expected_rgba8`] within [`READBACK_TOLERANCE`].
pub fn readback_ok(pixel: [u8; 4]) -> bool {
    pixel
        .iter()
        .zip(expected_rgba8())
        .all(|(&got, want)| got.abs_diff(want) <= READBACK_TOLERANCE)
}

/// RGB8 of one ZPixmap TrueColor pixel, decoded with the visual's channel masks (Xlib
/// `XImage.red_mask` etc.). `None` when a mask is empty, non-contiguous or wider than 16 bits.
pub fn decode_true_color(pixel: u64, masks: [u64; 3]) -> Option<[u8; 3]> {
    let mut rgb = [0u8; 3];
    for (out, mask) in rgb.iter_mut().zip(masks) {
        if mask == 0 {
            return None;
        }
        let shift = mask.trailing_zeros();
        let bits = (mask >> shift).trailing_ones();
        if bits > 16 || (mask >> shift) >> bits != 0 {
            return None;
        }
        let max = (1u64 << bits) - 1;
        let value = (pixel & mask) >> shift;
        *out = ((value * 255 + max / 2) / max) as u8;
    }
    Some(rgb)
}

/// The first pixel of an XImage row: `bytes` holds `bits_per_pixel / 8` bytes in the image's
/// `byte_order` (`msb_first` for MSBFirst).
pub fn read_pixel(bytes: &[u8], msb_first: bool) -> u64 {
    let fold = |acc: u64, &b: &u8| (acc << 8) | u64::from(b);
    if msb_first {
        bytes.iter().fold(0, fold)
    } else {
        bytes.iter().rev().fold(0, fold)
    }
}

/// Whether the pixel the X server holds for the probe window is [`CLEAR_RGBA`]: the frame really
/// reached the server, not only the client's back buffer.
pub fn present_ok(rgb: [u8; 3]) -> bool {
    let want = expected_rgba8();
    rgb.iter()
        .zip(want)
        .all(|(&got, want)| got.abs_diff(want) <= READBACK_TOLERANCE)
}

/// One report line: `key=value` fields separated by tabs. Tabs and line breaks inside values
/// become spaces so a driver string can never split a record.
pub fn report_line(fields: &[(&str, String)]) -> String {
    fields
        .iter()
        .map(|(k, v)| {
            let v: String = v
                .chars()
                .map(|c| {
                    if matches!(c, '\t' | '\n' | '\r') {
                        ' '
                    } else {
                        c
                    }
                })
                .collect();
            format!("{k}={v}")
        })
        .collect::<Vec<_>>()
        .join("\t")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zink_on_panvk_names_the_vulkan_device() {
        let b = classify_renderer("zink Vulkan 1.4(Mali-G710 MC10 (MESA_PANVK))");
        assert_eq!(
            b,
            GlBackend::Zink {
                device: Some("Mali-G710 MC10 (MESA_PANVK)".into())
            }
        );
        assert!(b.is_gpu());
        assert_eq!(b.name(), "zink");
    }

    #[test]
    fn zink_without_device_still_counts_as_zink() {
        assert_eq!(classify_renderer("zink"), GlBackend::Zink { device: None });
    }

    #[test]
    fn software_rasterizers_are_not_gpu() {
        let llvm = classify_renderer("llvmpipe (LLVM 21.1.6, 128 bits)");
        assert_eq!(llvm, GlBackend::Llvmpipe);
        assert!(!llvm.is_gpu());
        assert_eq!(classify_renderer("softpipe"), GlBackend::Softpipe);
        assert!(!GlBackend::Softpipe.is_gpu());
    }

    #[test]
    fn unknown_renderer_is_other() {
        assert_eq!(classify_renderer("Mali-G710"), GlBackend::Other);
    }

    #[test]
    fn readback_accepts_rounding_and_rejects_wrong_colour() {
        assert_eq!(expected_rgba8(), [64, 128, 191, 255]);
        assert!(readback_ok([64, 128, 191, 255]));
        assert!(readback_ok([63, 127, 192, 255]));
        assert!(!readback_ok([0, 0, 0, 255]));
        assert!(!readback_ok([64, 128, 191, 0]));
    }

    #[test]
    fn true_color_pixels_decode_with_visual_masks() {
        let masks = [0xff_0000, 0x00_ff00, 0x00_00ff];
        assert_eq!(decode_true_color(0x40_80bf, masks), Some([64, 128, 191]));
        assert!(present_ok([64, 128, 191]));
        assert!(!present_ok([0, 0, 0]));
        // RGB565: 5/6/5-bit channels scale to 8 bits.
        assert_eq!(
            decode_true_color(0xffff, [0xf800, 0x07e0, 0x001f]),
            Some([255, 255, 255])
        );
        assert_eq!(decode_true_color(1, [0, 0xff00, 0xff]), None);
        assert_eq!(decode_true_color(1, [0b101, 0xff00, 0xff]), None);
    }

    #[test]
    fn ximage_bytes_follow_the_image_byte_order() {
        assert_eq!(read_pixel(&[0xbf, 0x80, 0x40, 0x00], false), 0x0040_80bf);
        assert_eq!(read_pixel(&[0x00, 0x40, 0x80, 0xbf], true), 0x0040_80bf);
    }

    #[test]
    fn report_line_keeps_one_record_per_line() {
        let line = report_line(&[("api", "egl".into()), ("renderer", "a\tb\nc".into())]);
        assert_eq!(line, "api=egl\trenderer=a b c");
    }
}
