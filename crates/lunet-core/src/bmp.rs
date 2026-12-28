//! Minimal BMP reader for the Wine cube CPU-readback frame.
//!
//! `cube_offscreen.exe` reads its last rendered frame back to system memory and writes it as a
//! 32-bit top-down `BI_RGB` BMP (`main_offscreen.cpp::lunetWriteBmp`). This decoder turns that file
//! into a tightly packed RGBA buffer the Android present path can blit into an `ANativeWindow`.
//! Only the exact shape the probe emits is supported (24/32-bit uncompressed, either row order);
//! anything else is rejected rather than guessed at.

/// A decoded frame: tightly packed `width * height * 4` RGBA bytes, top row first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BmpError {
    TooShort,
    BadMagic,
    UnsupportedHeader(u32),
    UnsupportedBpp(u16),
    Compressed(u32),
    ZeroDimension,
    Truncated,
    TooLarge,
}

impl core::fmt::Display for BmpError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::TooShort => write!(f, "BMP shorter than its headers"),
            Self::BadMagic => write!(f, "not a BM bitmap"),
            Self::UnsupportedHeader(n) => write!(f, "unsupported DIB header size {n}"),
            Self::UnsupportedBpp(n) => write!(f, "unsupported bit depth {n}"),
            Self::Compressed(n) => write!(f, "unsupported compression {n}"),
            Self::ZeroDimension => write!(f, "zero width or height"),
            Self::Truncated => write!(f, "pixel data truncated"),
            Self::TooLarge => write!(f, "image dimensions out of range"),
        }
    }
}

const MAX_DIM: i32 = 16_384;

fn u16le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}
fn u32le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}
fn i32le(b: &[u8], off: usize) -> i32 {
    i32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

/// Decode an uncompressed 24- or 32-bit BMP into top-down RGBA.
pub fn decode(data: &[u8]) -> Result<RgbaImage, BmpError> {
    if data.len() < 54 {
        return Err(BmpError::TooShort);
    }
    if data[0] != b'B' || data[1] != b'M' {
        return Err(BmpError::BadMagic);
    }
    let data_offset = u32le(data, 10) as usize;
    let header_size = u32le(data, 14);
    // BITMAPINFOHEADER (40) and its forward-compatible extensions share the first 16 bytes.
    if header_size < 40 {
        return Err(BmpError::UnsupportedHeader(header_size));
    }
    let width = i32le(data, 18);
    let raw_height = i32le(data, 22);
    let bpp = u16le(data, 28);
    let compression = u32le(data, 30);
    if compression != 0 {
        return Err(BmpError::Compressed(compression));
    }
    if bpp != 24 && bpp != 32 {
        return Err(BmpError::UnsupportedBpp(bpp));
    }
    if width <= 0 || raw_height == 0 {
        return Err(BmpError::ZeroDimension);
    }
    let top_down = raw_height < 0;
    let height = raw_height.unsigned_abs() as i64;
    let width64 = width as i64;
    if width > MAX_DIM || raw_height.abs() > MAX_DIM {
        return Err(BmpError::TooLarge);
    }
    let bytes_pp = (bpp / 8) as i64;
    // BMP rows are padded to a 4-byte boundary.
    let row_stride = ((width64 * bytes_pp + 3) / 4) * 4;
    let needed = data_offset as i64 + row_stride * height;
    if (data.len() as i64) < needed {
        return Err(BmpError::Truncated);
    }
    let w = width as u32;
    let h = height as u32;
    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
    for dst_row in 0..height {
        // Top-down files store the top row first; bottom-up store it last.
        let src_row = if top_down {
            dst_row
        } else {
            height - 1 - dst_row
        };
        let src_base = data_offset as i64 + src_row * row_stride;
        let dst_base = (dst_row as usize) * (w as usize) * 4;
        for x in 0..width64 {
            let s = (src_base + x * bytes_pp) as usize;
            let d = dst_base + (x as usize) * 4;
            // BMP stores BGR(A); emit RGBA.
            rgba[d] = data[s + 2];
            rgba[d + 1] = data[s + 1];
            rgba[d + 2] = data[s];
            rgba[d + 3] = if bytes_pp == 4 { data[s + 3] } else { 0xFF };
        }
    }
    Ok(RgbaImage {
        width: w,
        height: h,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(width: i32, height: i32, bpp: u16, body: &[u8]) -> Vec<u8> {
        let mut v = vec![0u8; 54];
        v[0] = b'B';
        v[1] = b'M';
        v[10..14].copy_from_slice(&54u32.to_le_bytes());
        v[14..18].copy_from_slice(&40u32.to_le_bytes());
        v[18..22].copy_from_slice(&width.to_le_bytes());
        v[22..26].copy_from_slice(&height.to_le_bytes());
        v[26..28].copy_from_slice(&1u16.to_le_bytes());
        v[28..30].copy_from_slice(&bpp.to_le_bytes());
        v[30..34].copy_from_slice(&0u32.to_le_bytes());
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn rejects_non_bmp_and_short() {
        assert_eq!(decode(&[0u8; 10]), Err(BmpError::TooShort));
        let mut good = build(1, 1, 32, &[1, 2, 3, 4]);
        good[0] = b'X';
        assert_eq!(decode(&good), Err(BmpError::BadMagic));
    }

    #[test]
    fn rejects_compressed_and_odd_bpp() {
        let mut c = build(1, 1, 32, &[0, 0, 0, 0]);
        c[30..34].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(decode(&c), Err(BmpError::Compressed(1)));
        let c16 = build(1, 1, 16, &[0, 0]);
        assert_eq!(decode(&c16), Err(BmpError::UnsupportedBpp(16)));
    }

    #[test]
    fn top_down_32bit_bgra_to_rgba() {
        // top-down 2x2; pixel bytes are B,G,R,A
        let body = vec![
            10, 20, 30, 255, 11, 21, 31, 255, // row 0: (30,20,10) (31,21,11)
            12, 22, 32, 128, 13, 23, 33, 64, // row 1
        ];
        let img = decode(&build(2, -2, 32, &body)).unwrap();
        assert_eq!((img.width, img.height), (2, 2));
        assert_eq!(&img.rgba[0..4], &[30, 20, 10, 255]);
        assert_eq!(&img.rgba[4..8], &[31, 21, 11, 255]);
        assert_eq!(&img.rgba[8..12], &[32, 22, 12, 128]);
    }

    #[test]
    fn bottom_up_is_flipped_to_top_first() {
        // bottom-up 1x2: file stores bottom row first
        let body = vec![
            1, 1, 1, 255, // stored first = bottom row
            9, 9, 9, 255, // stored second = top row
        ];
        let img = decode(&build(1, 2, 32, &body)).unwrap();
        // top row should be the 9s
        assert_eq!(&img.rgba[0..4], &[9, 9, 9, 255]);
        assert_eq!(&img.rgba[4..8], &[1, 1, 1, 255]);
    }

    #[test]
    fn bottom_up_24bit_row_padding() {
        // 24-bit 1x1: row = 3 bytes padded to 4
        let body = vec![7, 8, 9, 0];
        let img = decode(&build(1, 1, 24, &body)).unwrap();
        assert_eq!(&img.rgba[0..4], &[9, 8, 7, 255]);
    }

    #[test]
    fn truncated_body_is_rejected() {
        let short = build(4, -4, 32, &[0u8; 10]);
        assert_eq!(decode(&short), Err(BmpError::Truncated));
    }
}
