//! Guest-side ximecho paint helpers: opaque TrueColor pixels and sample checks.
//!
//! X11 white_pixel on a 32-bit visual is often 0x00FFFFFF. Xwayland then
//! commits WL_SHM_FORMAT_ARGB8888, so RGB is present but alpha is 0 and the
//! compositor can present a black window. Unused visual bits (typically the
//! high 8) must be set so the fill is opaque.

pub fn channel_field(mask: u32, value: u8) -> u32 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let bits = mask.count_ones();
    let max = (1u32 << bits) - 1;
    ((u32::from(value) * max) / 255) << shift
}

/// Build a TrueColor pixel and, at depth 32, set unused bits (alpha/X) to 1.
pub fn opaque_pixel(depth: u8, red_mask: u32, green_mask: u32, blue_mask: u32, r: u8, g: u8, b: u8) -> u32 {
    let rgb = channel_field(red_mask, r)
        | channel_field(green_mask, g)
        | channel_field(blue_mask, b);
    let _ = depth;
    let unused = !(red_mask | green_mask | blue_mask);
    // Xwayland often reports depth 24 while committing WL_SHM_FORMAT_ARGB8888.
    // GetImage then returns the RGB fill with padding/alpha 0, and the
    // compositor presents a transparent (host-black) window.
    if unused != 0 {
        rgb | unused
    } else {
        rgb
    }
}

/// True if a GetImage ZPixmap sample looks like an opaque bright fill.
pub fn sample_is_bright_opaque(px: &[u8]) -> bool {
    if px.len() < 4 {
        return false;
    }
    let b = px[0];
    let g = px[1];
    let r = px[2];
    let a = px[3];
    a > 200 && (u16::from(r) + u16::from(g) + u16::from(b)) > 400
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: u32 = 0x00FF_0000;
    const G: u32 = 0x0000_FF00;
    const B: u32 = 0x0000_00FF;

    #[test]
    fn depth32_white_is_opaque() {
        assert_eq!(opaque_pixel(32, R, G, B, 255, 255, 255), 0xFFFF_FFFF);
        assert_eq!(opaque_pixel(24, R, G, B, 255, 255, 255), 0xFFFF_FFFF);
    }

    #[test]
    fn depth32_yellow_sets_alpha_bits() {
        assert_eq!(opaque_pixel(32, R, G, B, 255, 255, 0), 0xFFFF_FF00);
        assert_eq!(opaque_pixel(24, R, G, B, 255, 220, 0), 0xFFFF_DC00);
        assert_ne!(opaque_pixel(24, R, G, B, 255, 255, 0), 0x00FF_FF00);
    }

    #[test]
    fn getimage_bgra_yellow_is_bright_opaque() {
        assert!(sample_is_bright_opaque(&[0x00, 0xFF, 0xFF, 0xFF]));
        assert!(!sample_is_bright_opaque(&[0x00, 0xFF, 0xFF, 0x00]));
        assert!(!sample_is_bright_opaque(&[0x00, 0x00, 0x00, 0xFF]));
    }
}
