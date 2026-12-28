//! CPU colour conversion for the system-memory encode path:
//! - BGRA8 -> NV12 (BT.709 limited range)
//! - scRGB RGBA16F -> P010 (BT.2020 ST.2084 PQ, 10-bit HDR10) or tone-mapped NV12 (BT.709 SDR)
//! - RGB10A2 -> P010 (BT.2020 ST.2084 PQ) or tone-mapped NV12 (BT.709 SDR)
//!
//! Row accessors let conversion read either a pitched GPU mapping or synthetic input
//! without making the padding between rows part of a pixel slice.

/// Largest even size that fits `max` while keeping the source aspect ratio. Never upscales.
pub fn fit_even(source: (u32, u32), max: (u32, u32)) -> (u32, u32) {
    let (sw, sh) = (u64::from(source.0.max(2)), u64::from(source.1.max(2)));
    let (mw, mh) = (u64::from(max.0.max(2)), u64::from(max.1.max(2)));
    let (w, h) = if sw <= mw && sh <= mh {
        (sw, sh)
    } else if sw * mh >= sh * mw {
        (mw, sh * mw / sw)
    } else {
        (sw * mh / sh, mh)
    };
    ((w as u32 & !1).max(2), (h as u32 & !1).max(2))
}

#[inline]
fn luma(b: i32, g: i32, r: i32) -> u8 {
    (((47 * r + 157 * g + 16 * b + 128) >> 8) + 16) as u8
}

/// Area weights for one axis. Compute the fractional footprint in integer
/// coordinates once per row/column, including the partial pixels at both ends.
struct AreaWeights {
    offsets: Vec<usize>,
    taps: Vec<(usize, f32)>,
}

impl AreaWeights {
    fn new(source: usize, dest: usize, stride: usize) -> Self {
        let mut offsets = Vec::with_capacity(dest + 1);
        let mut taps = Vec::with_capacity(source + dest);
        for i in 0..dest {
            offsets.push(taps.len());
            let left = i * source;
            let right = left + source;
            for sample in left / dest..right.div_ceil(dest) {
                let overlap = right.min((sample + 1) * dest) - left.max(sample * dest);
                taps.push((sample * stride, overlap as f32 / source as f32));
            }
        }
        offsets.push(taps.len());
        Self { offsets, taps }
    }

    #[inline]
    fn span(&self, index: usize) -> &[(usize, f32)] {
        &self.taps[self.offsets[index]..self.offsets[index + 1]]
    }
}

/// Filter in the source RGB domain before tone mapping or subsampling chroma.
/// Only the horizontal and vertical coefficients are stored, never an RGB frame.
fn rgb_sampler<'a>(
    row: impl Fn(usize) -> &'a [u8],
    source_size: (usize, usize),
    bytes_per_pixel: usize,
    dst: (usize, usize),
    read: impl Fn(&[u8], usize) -> (f32, f32, f32),
) -> impl Fn(usize, usize) -> (f32, f32, f32) {
    let weights = (source_size != dst).then(|| {
        (
            AreaWeights::new(source_size.0, dst.0, bytes_per_pixel),
            AreaWeights::new(source_size.1, dst.1, 1),
        )
    });
    move |x, y| {
        let Some((cols, rows)) = &weights else {
            return read(row(y), x * bytes_per_pixel);
        };
        let mut rgb = (0.0, 0.0, 0.0);
        let columns = cols.span(x);
        for &(line, wy) in rows.span(y) {
            let pixels = row(line);
            for &(col, wx) in columns {
                let weight = wx * wy;
                let (r, g, b) = read(pixels, col);
                rgb.0 += r * weight;
                rgb.1 += g * weight;
                rgb.2 += b * weight;
            }
        }
        rgb
    }
}

fn write_nv12(
    (dw, dh): (usize, usize),
    output: &mut Vec<u8>,
    sample: impl Fn(usize, usize) -> (i32, i32, i32),
) {
    assert!(
        dw % 2 == 0 && dh % 2 == 0 && dw > 0 && dh > 0,
        "even NV12 size"
    );
    output.resize(dw * dh * 3 / 2, 0);
    let (luma_plane, chroma_plane) = output.split_at_mut(dw * dh);
    for row_pair in 0..dh / 2 {
        for column_pair in 0..dw / 2 {
            let (mut rs, mut gs, mut bs) = (0i32, 0i32, 0i32);
            for y in row_pair * 2..row_pair * 2 + 2 {
                for x in column_pair * 2..column_pair * 2 + 2 {
                    let (r, g, b) = sample(x, y);
                    luma_plane[y * dw + x] = luma(b, g, r);
                    rs += r;
                    gs += g;
                    bs += b;
                }
            }
            let (r, g, b) = ((rs + 2) >> 2, (gs + 2) >> 2, (bs + 2) >> 2);
            let chroma = row_pair * dw + column_pair * 2;
            chroma_plane[chroma] = (((-26 * r - 86 * g + 112 * b + 128) >> 8) + 128) as u8;
            chroma_plane[chroma + 1] = (((112 * r - 102 * g - 10 * b + 128) >> 8) + 128) as u8;
        }
    }
}

/// Converts BGRA rows into NV12 of `dst` size.
pub fn bgra_to_nv12<'a>(
    row: impl Fn(usize) -> &'a [u8],
    source_size: (usize, usize),
    dst: (usize, usize),
    output: &mut Vec<u8>,
) {
    if source_size == dst {
        write_nv12(dst, output, |x, y| {
            let p = &row(y)[x * 4..][..4];
            (i32::from(p[2]), i32::from(p[1]), i32::from(p[0]))
        });
    } else if source_size == (dst.0 * 2, dst.1 * 2) {
        // Exact 2:1 reduction (e.g. 4K to 1080p) needs no weights or floating point.
        write_nv12(dst, output, |x, y| {
            let offset = x * 8;
            let top = &row(y * 2)[offset..offset + 8];
            let bottom = &row(y * 2 + 1)[offset..offset + 8];
            let avg = |c: usize| {
                (i32::from(top[c])
                    + i32::from(top[c + 4])
                    + i32::from(bottom[c])
                    + i32::from(bottom[c + 4])
                    + 2)
                    >> 2
            };
            (avg(2), avg(1), avg(0))
        });
    } else {
        let sample = rgb_sampler(row, source_size, 4, dst, |source, offset| {
            let p = &source[offset..offset + 4];
            (f32::from(p[2]), f32::from(p[1]), f32::from(p[0]))
        });
        write_nv12(dst, output, |x, y| {
            let (r, g, b) = sample(x, y);
            ((r + 0.5) as i32, (g + 0.5) as i32, (b + 0.5) as i32)
        });
    }
}

/// Converts an IEEE 754 binary16 (half-float) bit pattern to `f32`.
#[inline]
pub fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exp = u32::from((bits >> 10) & 0x1f);
    let mant = u32::from(bits & 0x03ff);
    let f32_bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut m = mant;
            let mut e = 127i32 - 14;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03ff;
            sign | ((e as u32) << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | 0x7f80_0000 | (mant << 13)
    } else {
        sign | ((exp + (127 - 15)) << 23) | (mant << 13)
    };
    f32::from_bits(f32_bits)
}

#[inline]
fn linear_to_pq(nits: f32) -> f32 {
    let y = (nits / 10_000.0).clamp(0.0, 1.0);
    if y <= 0.0 {
        return 0.0;
    }
    const M1: f32 = 2610.0 / 16384.0;
    const M2: f32 = (2523.0 / 4096.0) * 128.0;
    const C1: f32 = 3424.0 / 4096.0;
    const C2: f32 = (2413.0 / 4096.0) * 32.0;
    const C3: f32 = (2392.0 / 4096.0) * 32.0;
    let ym1 = y.powf(M1);
    ((C1 + C2 * ym1) / (1.0 + C3 * ym1)).powf(M2)
}

#[inline]
fn linear_to_srgb(v: f32) -> f32 {
    let x = v.clamp(0.0, 1.0);
    if x <= 0.003_130_8 {
        x * 12.92
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

/// Converts scRGB (BT.709 linear, 1.0 = 80 nits) into BT.2020 ST.2084 PQ normalized [0, 1].
#[inline]
fn scrgb_to_bt2020_pq(r709: f32, g709: f32, b709: f32) -> (f32, f32, f32) {
    let r = r709.max(0.0);
    let g = g709.max(0.0);
    let b = b709.max(0.0);
    // ITU-R BT.709 -> BT.2020 linear matrix, scaled by 80 nits (Windows scRGB white reference).
    let r2020 = (0.627_404 * r + 0.329_283 * g + 0.043_313 * b) * 80.0;
    let g2020 = (0.069_097 * r + 0.919_540 * g + 0.011_362 * b) * 80.0;
    let b2020 = (0.016_391 * r + 0.088_013 * g + 0.895_595 * b) * 80.0;
    (
        linear_to_pq(r2020),
        linear_to_pq(g2020),
        linear_to_pq(b2020),
    )
}

#[inline]
fn pq_bt2020_yuv(r_pq: f32, g_pq: f32, b_pq: f32) -> (u16, u16, u16) {
    // BT.2020 NCL full-range YCbCr -> 10-bit left-aligned in u16 (P010)
    let y = (0.2627 * r_pq + 0.6780 * g_pq + 0.0593 * b_pq).clamp(0.0, 1.0);
    let cb = ((b_pq - y) / 1.8814 + 0.5).clamp(0.0, 1.0);
    let cr = ((r_pq - y) / 1.4746 + 0.5).clamp(0.0, 1.0);
    let y10 = (y * 1023.0).round() as u16;
    let u10 = (cb * 1023.0).round() as u16;
    let v10 = (cr * 1023.0).round() as u16;
    (y10 << 6, u10 << 6, v10 << 6)
}

#[inline]
fn read_rgba16f_pixel(source: &[u8], offset: usize) -> (f32, f32, f32) {
    let r = f16_to_f32(u16::from_le_bytes([source[offset], source[offset + 1]]));
    let g = f16_to_f32(u16::from_le_bytes([source[offset + 2], source[offset + 3]]));
    let b = f16_to_f32(u16::from_le_bytes([source[offset + 4], source[offset + 5]]));
    (r, g, b)
}

#[inline]
fn read_rgb10a2_pixel(source: &[u8], offset: usize) -> (f32, f32, f32) {
    let packed = u32::from_le_bytes([
        source[offset],
        source[offset + 1],
        source[offset + 2],
        source[offset + 3],
    ]);
    let r = (packed & 0x3ff) as f32 / 1023.0;
    let g = ((packed >> 10) & 0x3ff) as f32 / 1023.0;
    let b = ((packed >> 20) & 0x3ff) as f32 / 1023.0;
    (r, g, b)
}

fn write_p010(
    (dw, dh): (usize, usize),
    output: &mut Vec<u8>,
    sample_pq: impl Fn(usize, usize) -> (f32, f32, f32),
) {
    assert!(
        dw % 2 == 0 && dh % 2 == 0 && dw > 0 && dh > 0,
        "even P010 size"
    );
    output.resize(dw * dh * 3, 0);
    let (y_bytes, uv_bytes) = output.split_at_mut(dw * dh * 2);
    for row_pair in 0..dh / 2 {
        for column_pair in 0..dw / 2 {
            let (mut us, mut vs) = (0u32, 0u32);
            for y in row_pair * 2..row_pair * 2 + 2 {
                for x in column_pair * 2..column_pair * 2 + 2 {
                    let (rpq, gpq, bpq) = sample_pq(x, y);
                    let (y16, u16v, v16v) = pq_bt2020_yuv(rpq, gpq, bpq);
                    let y_idx = (y * dw + x) * 2;
                    y_bytes[y_idx..y_idx + 2].copy_from_slice(&y16.to_le_bytes());
                    us += u32::from(u16v >> 6);
                    vs += u32::from(v16v >> 6);
                }
            }
            let u_avg = (((us + 2) >> 2) as u16) << 6;
            let v_avg = (((vs + 2) >> 2) as u16) << 6;
            let uv_idx = (row_pair * dw + column_pair * 2) * 2;
            uv_bytes[uv_idx..uv_idx + 2].copy_from_slice(&u_avg.to_le_bytes());
            uv_bytes[uv_idx + 2..uv_idx + 4].copy_from_slice(&v_avg.to_le_bytes());
        }
    }
}

/// Converts scRGB `DXGI_FORMAT_R16G16B16A16_FLOAT` into P010 (`u16` LE words packed in `output`).
pub fn rgba16f_to_p010_bt2020_pq<'a>(
    row: impl Fn(usize) -> &'a [u8],
    source_size: (usize, usize),
    dst: (usize, usize),
    output: &mut Vec<u8>,
) {
    let sample = rgb_sampler(row, source_size, 8, dst, read_rgba16f_pixel);
    write_p010(dst, output, |x, y| {
        let (r, g, b) = sample(x, y);
        scrgb_to_bt2020_pq(r, g, b)
    });
}

/// Converts scRGB `DXGI_FORMAT_R16G16B16A16_FLOAT` into tone-mapped SDR BT.709 NV12.
pub fn rgba16f_to_nv12_bt709_tonemapped<'a>(
    row: impl Fn(usize) -> &'a [u8],
    source_size: (usize, usize),
    dst: (usize, usize),
    output: &mut Vec<u8>,
) {
    let sample = rgb_sampler(row, source_size, 8, dst, read_rgba16f_pixel);
    write_nv12(dst, output, |x, y| {
        let (r, g, b) = sample(x, y);
        // Smooth extended-Reinhard tone mapping (1.0 SDR white, ~4.0 peak knee).
        let tm = |c: f32| -> i32 {
            let v = c.max(0.0);
            let mapped = (v * (1.0 + v / 16.0)) / (1.0 + v);
            (linear_to_srgb(mapped) * 255.0).round() as i32
        };
        (tm(r), tm(g), tm(b))
    });
}

/// Converts `DXGI_FORMAT_R10G10B10A2_UNORM` (BT.2020 PQ on a 10-bit HDR desktop)
/// into P010 BT.2020 PQ.
pub fn rgb10a2_to_p010_bt2020_pq<'a>(
    row: impl Fn(usize) -> &'a [u8],
    source_size: (usize, usize),
    dst: (usize, usize),
    output: &mut Vec<u8>,
) {
    let sample = rgb_sampler(row, source_size, 4, dst, read_rgb10a2_pixel);
    write_p010(dst, output, sample);
}

/// Converts `DXGI_FORMAT_R10G10B10A2_UNORM` to SDR BT.709 NV12.
pub fn rgb10a2_to_nv12<'a>(
    row: impl Fn(usize) -> &'a [u8],
    source_size: (usize, usize),
    dst: (usize, usize),
    output: &mut Vec<u8>,
) {
    let sample = rgb_sampler(row, source_size, 4, dst, read_rgb10a2_pixel);
    write_nv12(dst, output, |x, y| {
        let (r, g, b) = sample(x, y);
        (
            (r * 255.0).round() as i32,
            (g * 255.0).round() as i32,
            (b * 255.0).round() as i32,
        )
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows<'a>(pixels: &'a [u8], pitch: usize) -> impl Fn(usize) -> &'a [u8] {
        move |y| &pixels[y * pitch..][..pitch]
    }

    #[test]
    fn fit_keeps_aspect_never_upscales_and_stays_even() {
        assert_eq!(fit_even((2560, 1440), (1920, 1080)), (1920, 1080));
        assert_eq!(fit_even((1280, 720), (1920, 1080)), (1280, 720));
        assert_eq!(fit_even((3440, 1440), (1920, 1080)), (1920, 802));
        assert_eq!(fit_even((1081, 1921), (1920, 1080)), (606, 1080));
        assert_eq!(fit_even((1, 1), (1920, 1080)), (2, 2));
    }

    #[test]
    fn bt709_limited_range_reference_colours() {
        let pixels: [[u8; 4]; 4] = [
            [0, 0, 0, 255],
            [255, 255, 255, 255],
            [0, 0, 255, 255],
            [255, 0, 0, 255],
        ];
        let mut out = Vec::new();
        for (bgra, y, u, v) in [
            (pixels[0], 16, 128, 128),
            (pixels[1], 235, 128, 128),
            (pixels[2], 63, 102, 240),
            (pixels[3], 32, 240, 118),
        ] {
            let source: Vec<u8> = bgra.repeat(4);
            bgra_to_nv12(rows(&source, 8), (2, 2), (2, 2), &mut out);
            assert_eq!(out, vec![y, y, y, y, u, v], "{bgra:?}");
        }
    }

    #[test]
    fn downscale_uses_padded_pitch_and_averages_chroma() {
        let mut source = Vec::new();
        for _ in 0..2 {
            source.extend_from_slice(&[
                0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255,
            ]);
            source.extend_from_slice(&[9, 9, 9, 9]);
        }
        let mut out = Vec::new();
        bgra_to_nv12(rows(&source, 20), (4, 2), (2, 2), &mut out);
        assert_eq!(out, vec![16, 235, 16, 235, 128, 128]);
    }

    #[test]
    fn halving_checkerboard_preserves_average_brightness_and_ignores_padding() {
        let mut source = Vec::new();
        for y in 0..4 {
            for x in 0..4 {
                let v = if (x + y) % 2 == 0 { 0 } else { 255 };
                source.extend_from_slice(&[v, v, v, 255]);
            }
            source.extend_from_slice(&[255, 0, 0, 255]);
        }
        let mut out = vec![255; 16];
        bgra_to_nv12(rows(&source, 20), (4, 4), (2, 2), &mut out);
        assert_eq!(out, [126, 126, 126, 126, 128, 128]);
    }

    #[test]
    fn fractional_downscale_distributes_a_one_pixel_detail_across_all_four_samples() {
        // A centered white pixel covers exactly one ninth of each destination pixel.
        let mut source = vec![0; 3 * 3 * 4];
        source[16..20].fill(255);
        let mut out = Vec::new();
        bgra_to_nv12(rows(&source, 12), (3, 3), (2, 2), &mut out);
        assert_eq!(out, [40, 40, 40, 40, 128, 128]);
    }

    #[test]
    fn ten_bit_conversion_filters_source_pixels_before_packing() {
        let row = [0, 0, 0, 0, 255, 255, 255, 255].repeat(2);
        let source = row.repeat(4);
        let mut out = Vec::new();
        rgb10a2_to_nv12(rows(&source, 16), (4, 4), (2, 2), &mut out);
        assert_eq!(out, [126, 126, 126, 126, 128, 128]);
        rgb10a2_to_p010_bt2020_pq(rows(&source, 16), (4, 4), (2, 2), &mut out);
        assert_eq!(out.len(), 12);
        for &bytes in out.as_chunks::<2>().0 {
            let v = u16::from_le_bytes(bytes);
            assert_eq!(v & 63, 0);
            assert!((511..=512).contains(&(v >> 6)));
        }
    }

    #[test]
    fn scrgb_downscale_averages_linear_light_before_tone_mapping_or_pq_encoding() {
        // Binary16 0.0 and 1.0 stripes reduce to uniform 0.5.
        let source = [[0; 8], [0, 60, 0, 60, 0, 60, 0, 60]].concat().repeat(8);
        let reference = [0, 56, 0, 56, 0, 56, 0, 60].repeat(4);
        for convert in [rgba16f_to_nv12_bt709_tonemapped, rgba16f_to_p010_bt2020_pq] {
            let mut out = Vec::new();
            let mut expected = Vec::new();
            convert(rows(&source, 32), (4, 4), (2, 2), &mut out);
            convert(rows(&reference, 16), (2, 2), (2, 2), &mut expected);
            assert_eq!(out, expected);
        }
    }

    #[test]
    fn scrgb_hdr_1000_nits_maps_to_expected_p010_pq_and_tonemaps_to_sdr() {
        // 12.5 in scRGB = 1000 nits (0x4a40 in IEEE f16)
        let f16_12_5: u16 = 0x4a40;
        let pixel: [u8; 8] = [
            f16_12_5.to_le_bytes()[0],
            f16_12_5.to_le_bytes()[1],
            f16_12_5.to_le_bytes()[0],
            f16_12_5.to_le_bytes()[1],
            f16_12_5.to_le_bytes()[0],
            f16_12_5.to_le_bytes()[1],
            0x00,
            0x3c,
        ];
        let src = pixel.repeat(4);
        let mut p010 = Vec::new();
        rgba16f_to_p010_bt2020_pq(rows(&src, 16), (2, 2), (2, 2), &mut p010);
        assert_eq!(p010.len(), 12);
        let y0 = u16::from_le_bytes([p010[0], p010[1]]) >> 6;
        let u0 = u16::from_le_bytes([p010[8], p010[9]]) >> 6;
        let v0 = u16::from_le_bytes([p010[10], p010[11]]) >> 6;
        // 1000 nits PQ is ~0.7518 => ~769 on 0..1023 scale; neutral chroma ~512.
        assert!((760..=780).contains(&y0), "y0={y0}");
        assert!((510..=514).contains(&u0), "u0={u0}");
        assert!((510..=514).contains(&v0), "v0={v0}");

        let mut nv12 = Vec::new();
        rgba16f_to_nv12_bt709_tonemapped(rows(&src, 16), (2, 2), (2, 2), &mut nv12);
        assert_eq!(nv12.len(), 6);
        assert!(
            nv12[0] > 210 && nv12[0] <= 235,
            "tonemapped luma={}",
            nv12[0]
        );
        assert!((126..=130).contains(&nv12[4]));
    }
}
