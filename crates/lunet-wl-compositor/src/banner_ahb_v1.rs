//! Host-side decode of DroidDeck `banner_ahb_v1` (public MIT protocol).
//!
//! Source of truth: https://github.com/Droid-Deck/DroidDeck/blob/22a675a664f0c8a1bfd8ecac292b8971a38555f7/app/src/main/cpp/waylandcomp/protocols/banner-ahb-v1.xml
//! (blob `1560c8f7cb1671fe10040b247b8b88f154b1f662`). Matching implementation:
//! `ahb_swapchain.c` `ahb_attach` / `banner_ahb_v1_send_mode`.
//!
//! This module does not advertise the Wayland global yet: guest Mesa/PanVK
//! Wayland WSI in the pinned tree has no `banner_ahb_v1` client, so a guest
//! process cannot bind it. Opcodes are compiled so a later WSI patch can call
//! the same attach contract (socket + `AHardwareBuffer_sendHandleToUnixSocket`,
//! never a raw plane fd and never invented handle ints).

pub const INTERFACE: &str = "banner_ahb_v1";
pub const VERSION: u32 = 2;
pub const REQ_DESTROY: u32 = 0;
pub const REQ_ATTACH: u32 = 1;
pub const EVT_MODE: u32 = 0;
pub const MODE_SINCE_VERSION: u32 = 2;

/// `attach` body after the `wl_buffer` object and the socket fd.
/// Width/height/stride are pixels; modifier matches the linux-dmabuf wl_buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttachArgs {
    pub width: u32,
    pub height: u32,
    pub stride_px: u32,
    pub modifier_hi: u32,
    pub modifier_lo: u32,
    pub image_count: u32,
}

impl AttachArgs {
    pub fn modifier(&self) -> u64 {
        ((self.modifier_hi as u64) << 32) | u64::from(self.modifier_lo)
    }
}

pub fn decode_attach_args(words: &[u32]) -> Result<AttachArgs, &'static str> {
    if words.len() < 6 {
        return Err("attach payload too short");
    }
    let args = AttachArgs {
        width: words[0],
        height: words[1],
        stride_px: words[2],
        modifier_hi: words[3],
        modifier_lo: words[4],
        image_count: words[5],
    };
    if args.width == 0 || args.height == 0 {
        return Err("attach size empty");
    }
    Ok(args)
}

pub fn encode_mode_event(enabled: bool) -> u32 {
    u32::from(enabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attach_layout_matches_ahb_swapchain_c() {
        let args = decode_attach_args(&[2322, 1038, 2336, 0, 0, 3]).unwrap();
        assert_eq!(args.width, 2322);
        assert_eq!(args.stride_px, 2336);
        assert_eq!(args.modifier(), 0);
        assert_eq!(args.image_count, 3);
        assert_eq!(INTERFACE, "banner_ahb_v1");
        assert_eq!(VERSION, 2);
        assert_eq!(REQ_ATTACH, 1);
        assert_eq!(encode_mode_event(true), 1);
        assert_eq!(encode_mode_event(false), 0);
    }

    #[test]
    fn attach_rejects_short_or_empty() {
        assert!(decode_attach_args(&[1, 2, 3]).is_err());
        assert!(decode_attach_args(&[0, 1080, 1080, 0, 0, 1]).is_err());
    }
}
