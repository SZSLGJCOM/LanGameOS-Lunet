//! CPU interpolation fixtures. Compare the same visible regions at several motion
//! scales, separately from the compiled Vulkan shaders and device measurements.

use crate::framegen_policy::{asymmetric_occlusion_weights, classify_scene_cut};

#[derive(Clone)]
struct RgbImg {
    w: usize,
    h: usize,
    px: Vec<[f32; 3]>,
}

impl RgbImg {
    fn new(w: usize, h: usize) -> Self {
        Self { w, h, px: vec![[0.0; 3]; w * h] }
    }

    #[inline]
    fn get(&self, x: isize, y: isize) -> [f32; 3] {
        let cx = x.clamp(0, self.w as isize - 1) as usize;
        let cy = y.clamp(0, self.h as isize - 1) as usize;
        self.px[cy * self.w + cx]
    }

    fn sample_bilinear(&self, uv_x: f32, uv_y: f32) -> [f32; 3] {
        let fx = (uv_x * self.w as f32 - 0.5).clamp(0.0, (self.w - 1) as f32);
        let fy = (uv_y * self.h as f32 - 0.5).clamp(0.0, (self.h - 1) as f32);
        let x0 = fx.floor() as isize;
        let y0 = fy.floor() as isize;
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;
        let a = self.get(x0, y0);
        let b = self.get(x0 + 1, y0);
        let c = self.get(x0, y0 + 1);
        let d = self.get(x0 + 1, y0 + 1);
        let mut out = [0.0; 3];
        for ch in 0..3 {
            let top = a[ch] * (1.0 - tx) + b[ch] * tx;
            let bot = c[ch] * (1.0 - tx) + d[ch] * tx;
            out[ch] = top * (1.0 - ty) + bot * ty;
        }
        out
    }

    fn sample_catmull_clamped(&self, uv_x: f32, uv_y: f32) -> [f32; 3] {
        let sx = uv_x * self.w as f32;
        let sy = uv_y * self.h as f32;
        let tc1x = (sx - 0.5).floor() + 0.5;
        let tc1y = (sy - 0.5).floor() + 0.5;
        let fx = sx - tc1x;
        let fy = sy - tc1y;
        let (fx2, fx3) = (fx * fx, fx * fx * fx);
        let (fy2, fy3) = (fy * fy, fy * fy * fy);

        let w0x = fx2 - 0.5 * (fx3 + fx);
        let w1x = 1.5 * fx3 - 2.5 * fx2 + 1.0;
        let w3x = 0.5 * (fx3 - fx2);
        let w2x = 1.0 - w0x - w1x - w3x;
        let w12x = w1x + w2x;
        let off12x = w2x / w12x.max(1e-4);

        let w0y = fy2 - 0.5 * (fy3 + fy);
        let w1y = 1.5 * fy3 - 2.5 * fy2 + 1.0;
        let w3y = 0.5 * (fy3 - fy2);
        let w2y = 1.0 - w0y - w1y - w3y;
        let w12y = w1y + w2y;
        let off12y = w2y / w12y.max(1e-4);

        let inv_w = 1.0 / self.w as f32;
        let inv_h = 1.0 / self.h as f32;
        let tc0x = ((tc1x - 1.0) * inv_w).clamp(0.0, 1.0);
        let tc3x = ((tc1x + 2.0) * inv_w).clamp(0.0, 1.0);
        let tc12x = ((tc1x + off12x) * inv_w).clamp(0.0, 1.0);
        let tc0y = ((tc1y - 1.0) * inv_h).clamp(0.0, 1.0);
        let tc3y = ((tc1y + 2.0) * inv_h).clamp(0.0, 1.0);
        let tc12y = ((tc1y + off12y) * inv_h).clamp(0.0, 1.0);

        let c_top = self.sample_bilinear(tc12x, tc0y);
        let c_left = self.sample_bilinear(tc0x, tc12y);
        let c_mid = self.sample_bilinear(tc12x, tc12y);
        let c_right = self.sample_bilinear(tc3x, tc12y);
        let c_bot = self.sample_bilinear(tc12x, tc3y);

        let wt_top = w12x * w0y;
        let wt_left = w0x * w12y;
        let wt_mid = w12x * w12y;
        let wt_right = w3x * w12y;
        let wt_bot = w12x * w3y;
        let wt_sum = (wt_top + wt_left + wt_mid + wt_right + wt_bot).max(1e-4);

        let mut out = [0.0; 3];
        for ch in 0..3 {
            let v = (c_top[ch] * wt_top
                + c_left[ch] * wt_left
                + c_mid[ch] * wt_mid
                + c_right[ch] * wt_right
                + c_bot[ch] * wt_bot)
                / wt_sum;
            let lo = c_mid[ch].min(c_top[ch]).min(c_bot[ch]).min(c_left[ch]).min(c_right[ch]);
            let hi = c_mid[ch].max(c_top[ch]).max(c_bot[ch]).max(c_left[ch]).max(c_right[ch]);
            out[ch] = v.clamp(lo, hi);
        }
        out
    }
}

#[derive(Clone)]
struct Vec2Grid {
    w: usize,
    h: usize,
    data: Vec<[f32; 2]>,
}

impl Vec2Grid {
    fn new(w: usize, h: usize) -> Self {
        Self { w, h, data: vec![[0.0; 2]; w * h] }
    }

    #[inline]
    fn get(&self, x: isize, y: isize) -> [f32; 2] {
        let cx = x.clamp(0, self.w as isize - 1) as usize;
        let cy = y.clamp(0, self.h as isize - 1) as usize;
        self.data[cy * self.w + cx]
    }

    fn sample(&self, uv_x: f32, uv_y: f32) -> [f32; 2] {
        let fx = (uv_x * self.w as f32 - 0.5).clamp(0.0, (self.w - 1) as f32);
        let fy = (uv_y * self.h as f32 - 0.5).clamp(0.0, (self.h - 1) as f32);
        let x0 = fx.floor() as isize;
        let y0 = fy.floor() as isize;
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;
        let a = self.get(x0, y0);
        let b = self.get(x0 + 1, y0);
        let c = self.get(x0, y0 + 1);
        let d = self.get(x0 + 1, y0 + 1);
        [
            (a[0] * (1.0 - tx) + b[0] * tx) * (1.0 - ty) + (c[0] * (1.0 - tx) + d[0] * tx) * ty,
            (a[1] * (1.0 - tx) + b[1] * tx) * (1.0 - ty) + (c[1] * (1.0 - tx) + d[1] * tx) * ty,
        ]
    }
}

#[derive(Clone)]
struct Vec4Grid {
    w: usize,
    h: usize,
    data: Vec<[f32; 4]>,
}

impl Vec4Grid {
    fn new(w: usize, h: usize) -> Self {
        Self { w, h, data: vec![[0.0; 4]; w * h] }
    }

    #[inline]
    fn get(&self, x: isize, y: isize) -> [f32; 4] {
        let cx = x.clamp(0, self.w as isize - 1) as usize;
        let cy = y.clamp(0, self.h as isize - 1) as usize;
        self.data[cy * self.w + cx]
    }

    fn sample(&self, uv_x: f32, uv_y: f32) -> [f32; 4] {
        let fx = (uv_x * self.w as f32 - 0.5).clamp(0.0, (self.w - 1) as f32);
        let fy = (uv_y * self.h as f32 - 0.5).clamp(0.0, (self.h - 1) as f32);
        let x0 = fx.floor() as isize;
        let y0 = fy.floor() as isize;
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;
        let a = self.get(x0, y0);
        let b = self.get(x0 + 1, y0);
        let c = self.get(x0, y0 + 1);
        let d = self.get(x0 + 1, y0 + 1);
        let mut out = [0.0; 4];
        for ch in 0..4 {
            let top = a[ch] * (1.0 - tx) + b[ch] * tx;
            let bot = c[ch] * (1.0 - tx) + d[ch] * tx;
            out[ch] = top * (1.0 - ty) + bot * ty;
        }
        out
    }
}

#[inline]
fn rgb_to_ycbcr(c: [f32; 3]) -> [f32; 3] {
    let y = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let cb = (0.5 + 0.5389 * (c[2] - y)).clamp(0.0, 1.0);
    let cr = (0.5 + 0.6350 * (c[0] - y)).clamp(0.0, 1.0);
    [y, cb, cr]
}

#[inline]
fn len3(v: [f32; 3]) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

#[inline]
fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn len2(v: [f32; 2]) -> f32 {
    (v[0] * v[0] + v[1] * v[1]).sqrt()
}

fn psnr(a: &RgbImg, b: &RgbImg, mask: impl Fn(usize, usize) -> bool) -> f32 {
    let mut mse = 0.0f64;
    let mut n = 0usize;
    for y in 0..a.h {
        for x in 0..a.w {
            if !mask(x, y) {
                continue;
            }
            let pa = a.px[y * a.w + x];
            let pb = b.px[y * b.w + x];
            for ch in 0..3 {
                let d = f64::from(pa[ch] - pb[ch]);
                mse += d * d;
            }
            n += 3;
        }
    }
    if n == 0 {
        return 0.0;
    }
    mse /= n as f64;
    if mse <= 1e-10 {
        99.0
    } else {
        (10.0 * (1.0 / mse).log10()) as f32
    }
}

// Quarter-resolution diamond search and bilinear warp form the single-scale baseline.
fn interpolate_single_scale(prev: &RgbImg, curr: &RgbImg, alpha: f32) -> RgbImg {
    let fw = (prev.w / 4).max(16);
    let fh = (prev.h / 4).max(16);
    let tx = 1.0 / fw as f32;
    let ty = 1.0 / fh as f32;
    const MAX_MV: f32 = 12.0; // +-45 full-res px ceiling!
    const W: [f32; 3] = [0.35, 0.50, 0.15];

    let patch_cost = |uv_x: f32, uv_y: f32, mvx: f32, mvy: f32| -> f32 {
        let upx = (uv_x + mvx * tx).clamp(0.001, 0.999);
        let upy = (uv_y + mvy * ty).clamp(0.001, 0.999);
        let ox = tx * 0.5;
        let oy = ty * 0.5;
        let s = |ax: f32, ay: f32, bx: f32, by: f32| -> f32 {
            let c = curr.sample_bilinear(ax.clamp(0.001, 0.999), ay.clamp(0.001, 0.999));
            let p = prev.sample_bilinear(bx.clamp(0.001, 0.999), by.clamp(0.001, 0.999));
            (c[0] - p[0]).abs() * W[0] + (c[1] - p[1]).abs() * W[1] + (c[2] - p[2]).abs() * W[2]
        };
        let sad = (s(uv_x, uv_y, upx, upy) * 2.0
            + s(uv_x + ox, uv_y, upx + ox, upy)
            + s(uv_x, uv_y + oy, upx, upy + oy))
            * 0.25;
        sad + 0.0015 * len2([mvx, mvy])
    };

    let mut flow = Vec4Grid::new(fw, fh);
    let dirs = [
        [1.0, 0.0], [-1.0, 0.0], [0.0, 1.0], [0.0, -1.0],
        [0.707, 0.707], [-0.707, 0.707], [0.707, -0.707], [-0.707, -0.707],
    ];
    for y in 0..fh {
        for x in 0..fw {
            let uv_x = (x as f32 + 0.5) * tx;
            let uv_y = (y as f32 + 0.5) * ty;
            let zero_cost = patch_cost(uv_x, uv_y, 0.0, 0.0);
            let mut best = [0.0f32; 2];
            let mut best_c = zero_cost;
            if zero_cost > 0.018 {
                for step in [6.0, 3.0, 1.5, 0.75] {
                    let cur = best;
                    for d in dirs {
                        let cx = (cur[0] + d[0] * step).clamp(-MAX_MV, MAX_MV);
                        let cy = (cur[1] + d[1] * step).clamp(-MAX_MV, MAX_MV);
                        let c = patch_cost(uv_x, uv_y, cx, cy);
                        if c < best_c {
                            best_c = c;
                            best = [cx, cy];
                        }
                    }
                }
            }
            let raw_sad = (best_c - 0.0015 * len2(best)).max(0.0);
            let conf = (1.0 - raw_sad * 3.0).clamp(0.0, 1.0);
            flow.data[y * fw + x] = [best[0] * tx, best[1] * ty, conf, (zero_cost * 2.0).clamp(0.0, 1.0)];
        }
    }

    let mut out = RgbImg::new(prev.w, prev.h);
    for y in 0..prev.h {
        for x in 0..prev.w {
            let uv_x = (x as f32 + 0.5) / prev.w as f32;
            let uv_y = (y as f32 + 0.5) / prev.h as f32;
            let f = flow.sample(uv_x, uv_y);
            let uv_p_x = (uv_x + f[0] * alpha).clamp(0.0, 1.0);
            let uv_p_y = (uv_y + f[1] * alpha).clamp(0.0, 1.0);
            let uv_c_x = (uv_x - f[0] * (1.0 - alpha)).clamp(0.0, 1.0);
            let uv_c_y = (uv_y - f[1] * (1.0 - alpha)).clamp(0.0, 1.0);
            let cp = prev.sample_bilinear(uv_p_x, uv_p_y);
            let cc = curr.sample_bilinear(uv_c_x, uv_c_y);
            let rp = prev.sample_bilinear(uv_x, uv_y);
            let rc = curr.sample_bilinear(uv_x, uv_y);
            let warp_diff = (cp[0] - cc[0]).abs() * W[0] + (cp[1] - cc[1]).abs() * W[1] + (cp[2] - cc[2]).abs() * W[2];
            let raw_diff = (rp[0] - rc[0]).abs() * W[0] + (rp[1] - rc[1]).abs() * W[1] + (rp[2] - rc[2]).abs() * W[2];
            let mut trust = f[2] * (1.0 - smoothstep(0.07, 0.26, warp_diff));
            if raw_diff < 0.025 {
                trust = 0.0;
            }
            let mut px = [0.0; 3];
            for ch in 0..3 {
                let warped = cp[ch] * (1.0 - alpha) + cc[ch] * alpha;
                let fb = if raw_diff < 0.05 {
                    rp[ch] * (1.0 - alpha) + rc[ch] * alpha
                } else if alpha < 0.5 {
                    rp[ch]
                } else {
                    rc[ch]
                };
                px[ch] = fb * (1.0 - trust) + warped * trust;
            }
            out.px[y * prev.w + x] = px;
        }
    }
    out
}

fn build_pyramid(img: &RgbImg) -> Vec<Vec4Grid> {
    let mut levels = Vec::with_capacity(5);
    let (mut w, mut h) = ((img.w / 2).max(16), (img.h / 2).max(16));
    let mut l0 = Vec4Grid::new(w, h);
    let inv0x = 1.0 / w as f32;
    let inv0y = 1.0 / h as f32;
    for y in 0..h {
        for x in 0..w {
            let uvx = (x as f32 + 0.5) * inv0x;
            let uvy = (y as f32 + 0.5) * inv0y;
            let qx = inv0x * 0.25;
            let qy = inv0y * 0.25;
            let tl = rgb_to_ycbcr(img.sample_bilinear((uvx - qx).clamp(0.0, 1.0), (uvy - qy).clamp(0.0, 1.0)));
            let tr = rgb_to_ycbcr(img.sample_bilinear((uvx + qx).clamp(0.0, 1.0), (uvy - qy).clamp(0.0, 1.0)));
            let bl = rgb_to_ycbcr(img.sample_bilinear((uvx - qx).clamp(0.0, 1.0), (uvy + qy).clamp(0.0, 1.0)));
            let br = rgb_to_ycbcr(img.sample_bilinear((uvx + qx).clamp(0.0, 1.0), (uvy + qy).clamp(0.0, 1.0)));
            let mut avg = [0.0; 3];
            let mut gx = [0.0; 3];
            let mut gy = [0.0; 3];
            for ch in 0..3 {
                avg[ch] = 0.25 * (tl[ch] + tr[ch] + bl[ch] + br[ch]);
                gx[ch] = (tr[ch] + br[ch]) - (tl[ch] + bl[ch]);
                gy[ch] = (bl[ch] + br[ch]) - (tl[ch] + tr[ch]);
            }
            let g = ((gx[0] * gx[0] + gx[1] * gx[1] + gx[2] * gx[2]
                + gy[0] * gy[0] + gy[1] * gy[1] + gy[2] * gy[2])
                .sqrt()
                * 0.5)
                .min(1.0);
            l0.data[y * w + x] = [avg[0], avg[1], avg[2], g];
        }
    }
    levels.push(l0);
    for _ in 1..5 {
        w = (w / 2).max(2);
        h = (h / 2).max(2);
        let prev = levels.last().unwrap();
        let mut dst = Vec4Grid::new(w, h);
        let (ix, iy) = (1.0 / w as f32, 1.0 / h as f32);
        for y in 0..h {
            for x in 0..w {
                let uvx = (x as f32 + 0.5) * ix;
                let uvy = (y as f32 + 0.5) * iy;
                let (dx, dy) = (ix * 0.25, iy * 0.25);
                let s0 = prev.sample((uvx - dx).clamp(0.0, 1.0), (uvy - dy).clamp(0.0, 1.0));
                let s1 = prev.sample((uvx + dx).clamp(0.0, 1.0), (uvy - dy).clamp(0.0, 1.0));
                let s2 = prev.sample((uvx - dx).clamp(0.0, 1.0), (uvy + dy).clamp(0.0, 1.0));
                let s3 = prev.sample((uvx + dx).clamp(0.0, 1.0), (uvy + dy).clamp(0.0, 1.0));
                let mut avg = [0.0; 3];
                let mut gx = [0.0; 3];
                let mut gy = [0.0; 3];
                for ch in 0..3 {
                    avg[ch] = 0.25 * (s0[ch] + s1[ch] + s2[ch] + s3[ch]);
                    gx[ch] = (s1[ch] + s3[ch]) - (s0[ch] + s2[ch]);
                    gy[ch] = (s2[ch] + s3[ch]) - (s0[ch] + s1[ch]);
                }
                let g_new = ((gx[0] * gx[0] + gx[1] * gx[1] + gx[2] * gx[2]
                    + gy[0] * gy[0] + gy[1] * gy[1] + gy[2] * gy[2])
                    .sqrt()
                    * 0.5)
                    .min(1.0);
                let g = (0.25 * (s0[3] + s1[3] + s2[3] + s3[3])).max(g_new);
                dst.data[y * w + x] = [avg[0], avg[1], avg[2], g];
            }
        }
        levels.push(dst);
    }
    levels
}

fn scene_cut_l4(prev_l4: &Vec4Grid, curr_l4: &Vec4Grid) -> (bool, f32) {
    let n = (prev_l4.w * prev_l4.h).max(1) as f32;
    let (mut sd, mut sh, mut sp, mut sc, mut spp, mut scc, mut spc) = (0.0f32, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for i in 0..prev_l4.data.len() {
        let p = prev_l4.data[i][0];
        let c = curr_l4.data[i][0];
        let d = (c - p).abs();
        sd += d;
        if d >= 0.16 { sh += 1.0; }
        sp += p; sc += c; spp += p * p; scc += c * c; spc += p * c;
    }
    let inv = 1.0 / n;
    let md = sd * inv;
    let hf = sh * inv;
    let (mp, mc) = (sp * inv, sc * inv);
    let lj = (mc - mp).abs();
    let vp = (spp * inv - mp * mp).max(0.0);
    let vc = (scc * inv - mc * mc).max(0.0);
    let denom = (vp * vc).sqrt();
    let ncc = if denom > 1e-4 { ((spc * inv - mp * mc) / denom).clamp(-1.0, 1.0) } else if lj < 0.08 { 1.0 } else { 0.0 };
    (classify_scene_cut(md, hf, lj, ncc), lj)
}

fn estimate_flow_level(
    img_a: &Vec4Grid,
    img_b: &Vec4Grid,
    coarse: Option<&Vec2Grid>,
    is_coarsest: bool,
    wide_coarse: bool,
    fine_level: bool,
) -> Vec2Grid {
    const PATCH: [[f32; 2]; 9] = [
        [0.0, 0.0], [-1.0, 0.0], [1.0, 0.0], [0.0, -1.0], [0.0, 1.0],
        [-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0], [1.0, 1.0],
    ];
    const DIAMOND: [[f32; 2]; 8] = [
        [1.0, 0.0], [-1.0, 0.0], [0.0, 1.0], [0.0, -1.0],
        [1.0, 1.0], [-1.0, 1.0], [1.0, -1.0], [-1.0, -1.0],
    ];
    let tr = |d: f32| if d > 0.010 { 1.0 } else if d < -0.010 { -1.0 } else { 0.0 };
    let (w, h) = (img_a.w, img_a.h);
    let (ix, iy) = (1.0 / w as f32, 1.0 / h as f32);
    let mut out = Vec2Grid::new(w, h);

    for y in 0..h {
        for x in 0..w {
            let uvx = (x as f32 + 0.5) * ix;
            let uvy = (y as f32 + 0.5) * iy;
            let mut ay = [0.0f32; 9];
            let mut ac = [[0.0f32; 2]; 9];
            let mut ag = [0.0f32; 9];
            for i in 0..9 {
                let s = img_a.sample((uvx + PATCH[i][0] * ix).clamp(0.0005, 0.9995), (uvy + PATCH[i][1] * iy).clamp(0.0005, 0.9995));
                ay[i] = s[0];
                ac[i] = [s[1], s[2]];
                ag[i] = s[3];
            }
            let mut pw = [0.0f32; 9];
            pw[0] = 1.6;
            let mut pw_sum = 1.6;
            let mut nbr_sum = 0.0;
            let mut w_luma = ay[0] * 1.6;
            for i in 1..9 {
                let dy = ay[i] - ay[0];
                let dcb = ac[i][0] - ac[0][0];
                let dcr = ac[i][1] - ac[0][1];
                let w = 0.12 + 0.88 * (-(dy * dy + dcb * dcb + dcr * dcr) * 32.0).exp();
                pw[i] = w;
                pw_sum += w;
                nbr_sum += w;
                w_luma += ay[i] * w;
            }
            let inv_pw_sum = 1.0 / pw_sum;
            let inv_nbr_sum = 1.0 / nbr_sum.max(1e-4);
            let mean_a = w_luma * inv_pw_sum;
            let mut acensus = [0.0f32; 8];
            for i in 0..8 { acensus[i] = tr(ay[i + 1] - ay[0]); }

            let prior = coarse.map(|c| {
                let v = c.sample(uvx, uvy);
                [v[0] * 2.0, v[1] * 2.0]
            }).unwrap_or([0.0, 0.0]);

            let eval = |mv: [f32; 2]| -> f32 {
                let bx = uvx + mv[0] * ix;
                let by = uvy + mv[1] * iy;
                let oob = if !(0.0..=1.0).contains(&bx) || !(0.0..=1.0).contains(&by) { 0.22 } else { 0.0 };
                let mut py = [0.0f32; 9];
                let mut pc = [[0.0f32; 2]; 9];
                let mut pg = [0.0f32; 9];
                let mut sb = 0.0;
                for i in 0..9 {
                    let s = img_b.sample((bx + PATCH[i][0] * ix).clamp(0.0005, 0.9995), (by + PATCH[i][1] * iy).clamp(0.0005, 0.9995));
                    py[i] = s[0]; pc[i] = [s[1], s[2]]; pg[i] = s[3]; sb += s[0] * pw[i];
                }
                let mb = sb * inv_pw_sum;
                let (mut zsad, mut csad, mut gsad, mut cen) = (0.0, 0.0, 0.0, 0.0);
                for i in 0..9 {
                    let w = pw[i];
                    zsad += w * ((ay[i] - mean_a) - (py[i] - mb)).abs();
                    csad += w * ((ac[i][0] - pc[i][0]).abs() + (ac[i][1] - pc[i][1]).abs());
                    gsad += w * (ag[i] - pg[i]).abs();
                }
                for i in 0..8 {
                    cen += pw[i + 1] * (acensus[i] - tr(py[i + 1] - py[0])).abs() * 0.5;
                }
                let reg = 0.0003 * len2(mv) + 0.0006 * len2([mv[0] - prior[0], mv[1] - prior[1]]);
                0.40 * (zsad * inv_pw_sum) + 0.24 * (csad * inv_pw_sum) + 0.20 * (cen * inv_nbr_sum) + 0.10 * (gsad * inv_pw_sum) + 0.06 * (mean_a - mb).abs() + reg + oob
            };

            let mut best = [0.0f32; 2];
            let mut best_c = eval(best);
            if let Some(cgrid) = coarse {
                let (cx, cy) = (1.0 / cgrid.w as f32, 1.0 / cgrid.h as f32);
                if prior[0] * prior[0] + prior[1] * prior[1] > 0.04 {
                    let cost = eval(prior);
                    if cost < best_c { best_c = cost; best = prior; }
                }
                if best_c > 0.014 {
                    for &(ox, oy) in &[(cx, 0.0), (-cx, 0.0), (0.0, cy), (0.0, -cy)] {
                        let v = cgrid.sample((uvx + ox).clamp(0.0, 1.0), (uvy + oy).clamp(0.0, 1.0));
                        let cand = [v[0] * 2.0, v[1] * 2.0];
                        let dx = cand[0] - best[0];
                        let dy = cand[1] - best[1];
                        if dx * dx + dy * dy > 0.06 {
                            let cost = eval(cand);
                            if cost < best_c { best_c = cost; best = cand; }
                        }
                    }
                }
                if best_c > 0.022 {
                    let (c2x, c2y) = (cx * 2.0, cy * 2.0);
                    for &(ox, oy) in &[
                        (c2x, 0.0), (-c2x, 0.0), (0.0, c2y), (0.0, -c2y),
                        (c2x, c2y), (-c2x, c2y), (c2x, -c2y), (-c2x, -c2y),
                    ] {
                        let v = cgrid.sample((uvx + ox).clamp(0.0, 1.0), (uvy + oy).clamp(0.0, 1.0));
                        let cand = [v[0] * 2.0, v[1] * 2.0];
                        let dx = cand[0] - best[0];
                        let dy = cand[1] - best[1];
                        if dx * dx + dy * dy > 0.06 {
                            let cost = eval(cand);
                            if cost < best_c { best_c = cost; best = cand; }
                        }
                    }
                }
            }
            if is_coarsest {
                for gy in -2..=2 {
                    for gx in -2..=2 {
                        if gx == 0 && gy == 0 { continue; }
                        let cand = [gx as f32 * 2.0, gy as f32 * 2.0];
                        let cost = eval(cand);
                        if cost < best_c { best_c = cost; best = cand; }
                    }
                }
                let ctr = best;
                for d in DIAMOND {
                    let cand = [ctr[0] + d[0], ctr[1] + d[1]];
                    let cost = eval(cand);
                    if cost < best_c { best_c = cost; best = cand; }
                }
            } else {
                if wide_coarse && best_c > 0.032 {
                    for gy in -2..=2 {
                        for gx in -2..=2 {
                            if gx == 0 && gy == 0 { continue; }
                            let cand = [gx as f32 * 2.0, gy as f32 * 2.0];
                            let dx = cand[0] - best[0];
                            let dy = cand[1] - best[1];
                            if dx * dx + dy * dy > 0.06 {
                                let cost = eval(cand);
                                if cost < best_c { best_c = cost; best = cand; }
                            }
                        }
                    }
                }
                let radii: &[f32] = if best_c > 0.045 {
                    &[2.0, 1.0]
                } else if best_c > 0.012 || len2(best) > 0.05 {
                    &[1.0]
                } else {
                    &[]
                };
                let dir_count = if fine_level && best_c <= 0.045 { 4 } else { 8 };
                for &r in radii {
                    let ctr = best;
                    for d in &DIAMOND[..dir_count] {
                        let cand = [ctr[0] + d[0] * r, ctr[1] + d[1] * r];
                        let cost = eval(cand);
                        if cost < best_c { best_c = cost; best = cand; }
                    }
                }
            }
            if best_c > 0.008 {
                let cxm = eval([best[0] - 0.5, best[1]]);
                let cxp = eval([best[0] + 0.5, best[1]]);
                let cym = eval([best[0], best[1] - 0.5]);
                let cyp = eval([best[0], best[1] + 0.5]);
                let dx_d = cxm - 2.0 * best_c + cxp;
                let dy_d = cym - 2.0 * best_c + cyp;
                if dx_d > 1e-4 { best[0] += (0.25 * (cxm - cxp) / dx_d).clamp(-0.5, 0.5); }
                if dy_d > 1e-4 { best[1] += (0.25 * (cym - cyp) / dy_d).clamp(-0.5, 0.5); }
            }
            out.data[y * w + x] = [
                best[0].clamp(-(w as f32) * 0.45, (w as f32) * 0.45),
                best[1].clamp(-(h as f32) * 0.45, (h as f32) * 0.45),
            ];
        }
    }
    out
}

fn filter_flow(flow: &Vec2Grid, guide: &Vec4Grid) -> Vec2Grid {
    const SW: [f32; 9] = [0.65, 1.0, 0.65, 1.0, 2.0, 1.0, 0.65, 1.0, 0.65];
    let (w, h) = (flow.w, flow.h);
    let mut out = Vec2Grid::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let mut fw = [[0.0f32; 2]; 9];
            let mut cw = [[0.0f32; 3]; 9];
            let mut k = 0;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    fw[k] = flow.get(x as isize + dx, y as isize + dy);
                    let g = guide.get(x as isize + dx, y as isize + dy);
                    cw[k] = [g[0], g[1], g[2]];
                    k += 1;
                }
            }
            let cc = cw[4];
            let mut v_med = fw[4];
            let mut best_d = f32::MAX;
            for i in 0..9 {
                let dc = len3([cw[i][0] - cc[0], cw[i][1] - cc[1], cw[i][2] - cc[2]]);
                let c_pen = 1.0 + dc * 14.0;
                let mut ds = 0.0;
                for j in 0..9 {
                    let wc = (-len3([cw[j][0] - cc[0], cw[j][1] - cc[1], cw[j][2] - cc[2]]) * 16.0).exp();
                    ds += len2([fw[i][0] - fw[j][0], fw[i][1] - fw[j][1]]) * (0.15 + wc);
                }
                if ds * c_pen < best_d { best_d = ds * c_pen; v_med = fw[i]; }
            }
            let inv_fv = 1.0 / (0.20 * (v_med[0] * v_med[0] + v_med[1] * v_med[1]) + 1.25);
            let (mut sx, mut sy, mut sw) = (0.0, 0.0, 0.0);
            for i in 0..9 {
                let d0 = cw[i][0] - cc[0];
                let d1 = cw[i][1] - cc[1];
                let d2 = cw[i][2] - cc[2];
                let wc = (-(d0 * d0 + d1 * d1 + d2 * d2) * 240.0).exp();
                let dfx = fw[i][0] - v_med[0];
                let dfy = fw[i][1] - v_med[1];
                let wf = (-(dfx * dfx + dfy * dfy) * inv_fv).exp();
                let wt = SW[i] * wc * wf;
                sx += fw[i][0] * wt; sy += fw[i][1] * wt; sw += wt;
            }
            out.data[y * w + x] = if sw > 1e-5 { [sx / sw, sy / sw] } else { v_med };
        }
    }
    out
}

fn interpolate_pyramid(prev: &RgbImg, curr: &RgbImg, alpha: f32) -> (RgbImg, bool) {
    let pyr_p = build_pyramid(prev);
    let pyr_c = build_pyramid(curr);
    let (is_cut, global_luma_jump) = scene_cut_l4(&pyr_p[4], &pyr_c[4]);
    if is_cut {
        return (if alpha < 0.5 { prev.clone() } else { curr.clone() }, true);
    }

    let mut fwd_filt: Option<Vec2Grid> = None;
    let mut bwd_filt: Option<Vec2Grid> = None;
    for lv in (0..5).rev() {
        let is_coarsest = lv == 4;
        let wide_coarse = lv >= 3;
        let fine_level = lv == 0;
        let rf = estimate_flow_level(&pyr_p[lv], &pyr_c[lv], fwd_filt.as_ref(), is_coarsest, wide_coarse, fine_level);
        let rb = estimate_flow_level(&pyr_c[lv], &pyr_p[lv], bwd_filt.as_ref(), is_coarsest, wide_coarse, fine_level);
        fwd_filt = Some(filter_flow(&rf, &pyr_p[lv]));
        bwd_filt = Some(filter_flow(&rb, &pyr_c[lv]));
    }
    let f01 = fwd_filt.unwrap();
    let f10 = bwd_filt.unwrap();
    let (lw, lh) = (f01.w, f01.h);
    let (ix, iy) = (1.0 / lw as f32, 1.0 / lh as f32);

    // Stage 4: FB consistency occlusion + HUD detection
    let mut meta = Vec4Grid::new(lw, lh);
    for y in 0..lh {
        for x in 0..lw {
            let uvx = (x as f32 + 0.5) * ix;
            let uvy = (y as f32 + 0.5) * iy;
            let v01 = f01.sample(uvx, uvy);
            let v10 = f10.sample(uvx, uvy);
            let ufd_x = uvx + v01[0] * ix;
            let ufd_y = uvy + v01[1] * iy;
            let ubd_x = uvx + v10[0] * ix;
            let ubd_y = uvy + v10[1] * iy;
            let v10_d = f10.sample(ufd_x.clamp(0.0, 1.0), ufd_y.clamp(0.0, 1.0));
            let v01_d = f01.sample(ubd_x.clamp(0.0, 1.0), ubd_y.clamp(0.0, 1.0));
            let ef = len2([v01[0] + v10_d[0], v01[1] + v10_d[1]]);
            let eb = len2([v10[0] + v01_d[0], v10[1] + v01_d[1]]);
            let tf = 0.08 * (len2(v01) + len2(v10_d)) + 0.70;
            let tb = 0.08 * (len2(v10) + len2(v01_d)) + 0.70;
            let oob_f: f32 = if !(0.0..=1.0).contains(&ufd_x) || !(0.0..=1.0).contains(&ufd_y) { 1.0 } else { 0.0 };
            let oob_b: f32 = if !(0.0..=1.0).contains(&ubd_x) || !(0.0..=1.0).contains(&ubd_y) { 1.0 } else { 0.0 };
            let occ_f = oob_f.max(smoothstep(tf * 0.70, tf * 1.75, ef));
            let occ_b = oob_b.max(smoothstep(tb * 0.70, tb * 1.75, eb));

            let pp = pyr_p[0].sample(uvx, uvy);
            let pc = pyr_c[0].sample(uvx, uvy);
            let rd = (pc[0] - pp[0]).abs() + 0.75 * ((pc[1] - pp[1]).abs() + (pc[2] - pp[2]).abs());
            let gd = (pc[3] - pp[3]).abs();
            let mut mnf = len2(v01).max(len2(v10));
            for &(ox, oy) in &[(2.0 * ix, 0.0), (-2.0 * ix, 0.0), (0.0, 2.0 * iy), (0.0, -2.0 * iy)] {
                mnf = mnf.max(len2(f01.sample((uvx + ox).clamp(0.0, 1.0), (uvy + oy).clamp(0.0, 1.0))));
            }
            let own_flow = len2(v01).max(len2(v10));
            let self_static = 1.0 - smoothstep(0.35, 1.10, own_flow);
            let st = (1.0 - smoothstep(0.012, 0.034, rd))
                * (1.0 - smoothstep(0.015, 0.042, gd))
                * self_static;
            let sharp_edge = pp[3].min(pc[3]);
            let hud_over = st * smoothstep(0.040, 0.110, sharp_edge) * smoothstep(0.75, 2.25, mnf);
            let hud_sharp = st * smoothstep(0.075, 0.160, sharp_edge);
            let hud = (hud_over * 0.95).max(hud_sharp * 0.85).clamp(0.0, 1.0);
            let dst_c = pyr_c[0].sample(ufd_x.clamp(0.0, 1.0), ufd_y.clamp(0.0, 1.0));
            let luma_adj = ((pp[0] - dst_c[0]).abs() - global_luma_jump * 1.05).max(0.0);
            let werr = luma_adj + 0.85 * ((pp[1] - dst_c[1]).abs() + (pp[2] - dst_c[2]).abs());
            let conf = ((1.0 - werr * 3.0) * (1.0 - 0.65 * occ_f.min(occ_b))).clamp(0.0, 1.0);
            meta.data[y * lw + x] = [occ_f, occ_b, hud, conf];
        }
    }

    // Stage 5: Two-Stage Strict Mutual-Visibility + Unoccluded Background Hole Recovery
    let omt = 1.0 - alpha;
    let mut proj = Vec4Grid::new(lw, lh);
    let score_mutual = |px: f32, py: f32, v: [f32; 2]| -> f32 {
        let x0 = [px - alpha * v[0], py - alpha * v[1]];
        let x1 = [px + omt * v[0], py + omt * v[1]];
        let uv0x = (x0[0] * ix).clamp(0.0, 1.0);
        let uv0y = (x0[1] * iy).clamp(0.0, 1.0);
        let uv1x = (x1[0] * ix).clamp(0.0, 1.0);
        let uv1y = (x1[1] * iy).clamp(0.0, 1.0);
        let f01_0 = f01.sample(uv0x, uv0y);
        let f10_1 = f10.sample(uv1x, uv1y);
        let m0 = meta.sample(uv0x, uv0y);
        let m1 = meta.sample(uv1x, uv1y);
        let err0 = len2([f01_0[0] - v[0], f01_0[1] - v[1]]);
        let err1 = len2([f10_1[0] + v[0], f10_1[1] + v[1]]);
        let c0 = pyr_p[0].sample(uv0x, uv0y);
        let c1 = pyr_c[0].sample(uv1x, uv1y);
        let adj_luma = ((c0[0] - c1[0]).abs() - global_luma_jump * 1.05).max(0.0);
        let photo_err = adj_luma + 0.85 * ((c0[1] - c1[1]).abs() + (c0[2] - c1[2]).abs());
        let fg_bonus = len2(v).min(16.0) * 0.035;
        let conf_bonus = 0.5 * (m0[3] + m1[3]) * 0.45;
        let oob0 = x0[0] < 0.0 || x0[0] > lw as f32 || x0[1] < 0.0 || x0[1] > lh as f32;
        let oob1 = x1[0] < 0.0 || x1[0] > lw as f32 || x1[1] < 0.0 || x1[1] > lh as f32;
        let oob = (if oob0 { 2.5 } else { 0.0 }) + (if oob1 { 2.5 } else { 0.0 });
        -0.5 * (err0 + err1) * 1.35 - photo_err * 4.5 - (m0[0] + m1[1]) * 2.2 - oob + fg_bonus + conf_bonus
    };
    let score_hole = |px: f32, py: f32, v: [f32; 2], ref_ycc: [f32; 3], has_ref: bool| -> f32 {
        let x0 = [px - alpha * v[0], py - alpha * v[1]];
        let x1 = [px + omt * v[0], py + omt * v[1]];
        let oob0 = x0[0] < 0.0 || x0[0] > lw as f32 || x0[1] < 0.0 || x0[1] > lh as f32;
        let oob1 = x1[0] < 0.0 || x1[0] > lw as f32 || x1[1] < 0.0 || x1[1] > lh as f32;
        if oob0 && oob1 { return -1e6; }
        let uv0x = (x0[0] * ix).clamp(0.0, 1.0);
        let uv0y = (x0[1] * iy).clamp(0.0, 1.0);
        let uv1x = (x1[0] * ix).clamp(0.0, 1.0);
        let uv1y = (x1[1] * iy).clamp(0.0, 1.0);
        let m0 = if oob0 { [0.0; 4] } else { meta.sample(uv0x, uv0y) };
        let m1 = if oob1 { [0.0; 4] } else { meta.sample(uv1x, uv1y) };
        let o0 = m0[0].max(m1[2]);
        let o1 = m1[1].max(m0[2]);
        let prefer_prev = if oob1 { 1.0 } else { o0 * (1.0 - o1) };
        let prefer_curr = if oob0 { 1.0 } else { o1 * (1.0 - o0) };
        let asym = prefer_prev.max(prefer_curr);
        let vis = if prefer_prev >= prefer_curr { pyr_p[0].sample(uv0x, uv0y) } else { pyr_c[0].sample(uv1x, uv1y) };
        let app_err = if has_ref {
            (vis[0] - ref_ycc[0]).abs() + 0.85 * ((vis[1] - ref_ycc[1]).abs() + (vis[2] - ref_ycc[2]).abs())
        } else {
            0.22
        };
        asym * 3.0 - app_err * 3.5 - len2(v).min(24.0) * 0.06
    };
    const HOLE_OFFS: [[f32; 2]; 12] = [
        [4.0, 0.0], [-4.0, 0.0], [0.0, 4.0], [0.0, -4.0],
        [8.0, 0.0], [-8.0, 0.0], [0.0, 8.0], [0.0, -8.0],
        [12.0, 0.0], [-12.0, 0.0], [0.0, 12.0], [0.0, -12.0],
    ];
    for y in 0..lh {
        for x in 0..lw {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let uvx = px * ix;
            let uvy = py * iy;
            let fc = f01.sample(uvx, uvy);
            let bc = f10.sample(uvx, uvy);
            let f01_1 = f01.sample(((px - alpha * fc[0]) * ix).clamp(0.0, 1.0), ((py - alpha * fc[1]) * iy).clamp(0.0, 1.0));
            let f01_2 = f01.sample(((px - alpha * f01_1[0]) * ix).clamp(0.0, 1.0), ((py - alpha * f01_1[1]) * iy).clamp(0.0, 1.0));
            let f10_1 = f10.sample(((px - omt * bc[0]) * ix).clamp(0.0, 1.0), ((py - omt * bc[1]) * iy).clamp(0.0, 1.0));
            let f10_2 = f10.sample(((px - omt * f10_1[0]) * ix).clamp(0.0, 1.0), ((py - omt * f10_1[1]) * iy).clamp(0.0, 1.0));
            let neg = |v: [f32; 2]| [-v[0], -v[1]];
            let sf = |ox: f32, oy: f32| f01.sample(((px + ox) * ix).clamp(0.0, 1.0), ((py + oy) * iy).clamp(0.0, 1.0));
            let sb = |ox: f32, oy: f32| neg(f10.sample(((px + ox) * ix).clamp(0.0, 1.0), ((py + oy) * iy).clamp(0.0, 1.0)));
            let cands = [
                [0.0, 0.0],
                fc, f01_1, f01_2,
                neg(bc), neg(f10_1), neg(f10_2),
                sf(3.0, 0.0), sf(-3.0, 0.0), sf(0.0, 3.0), sf(0.0, -3.0),
                sb(3.0, 0.0), sb(-3.0, 0.0), sb(0.0, 3.0), sb(0.0, -3.0),
                sf(-6.0, 0.0), sf(6.0, 0.0), sb(6.0, 0.0), sb(-6.0, 0.0),
            ];
            let mut best_v = cands[0];
            let mut best_sc = score_mutual(px, py, best_v);
            for &c in &cands[1..] {
                let dx = c[0] - best_v[0];
                let dy = c[1] - best_v[1];
                if dx * dx + dy * dy > 0.25 {
                    let sc = score_mutual(px, py, c);
                    if sc > best_sc { best_sc = sc; best_v = c; }
                }
            }
            if best_sc < -1.15 {
                let mut hole_v = [0.0f32; 2];
                let mut hole_sc = score_hole(px, py, [0.0, 0.0], [0.0; 3], false);
                for off in HOLE_OFFS {
                    let qux = ((px + off[0]) * ix).clamp(0.0, 1.0);
                    let quy = ((py + off[1]) * iy).clamp(0.0, 1.0);
                    let qm = meta.sample(qux, quy);
                    if qm[0] < 0.30 {
                        let qv = f01.sample(qux, quy);
                        let qy = pyr_p[0].sample(qux, quy);
                        let sc = score_hole(px, py, qv, [qy[0], qy[1], qy[2]], true);
                        if sc > hole_sc { hole_sc = sc; hole_v = qv; }
                    }
                    if qm[1] < 0.30 {
                        let qv = neg(f10.sample(qux, quy));
                        let qy = pyr_c[0].sample(qux, quy);
                        let sc = score_hole(px, py, qv, [qy[0], qy[1], qy[2]], true);
                        if sc > hole_sc { hole_sc = sc; hole_v = qv; }
                    }
                }
                best_v = hole_v;
            }
            proj.data[y * lw + x] = [-alpha * best_v[0] * ix, -alpha * best_v[1] * iy, omt * best_v[0] * ix, omt * best_v[1] * iy];
        }
    }

    // Stage 6: Discontinuity-Preserving Flow Upsample + Clamped Catmull-Rom + Asymmetric Occlusion + HUD
    let mut out = RgbImg::new(prev.w, prev.h);
    const LW: [f32; 3] = [0.299, 0.587, 0.114];
    for y in 0..prev.h {
        for x in 0..prev.w {
            let uvx = (x as f32 + 0.5) / prev.w as f32;
            let uvy = (y as f32 + 0.5) / prev.h as f32;
            let lx0 = ((uvx * lw as f32 - 0.5).floor() as isize).clamp(0, lw as isize - 1);
            let ly0 = ((uvy * lh as f32 - 0.5).floor() as isize).clamp(0, lh as isize - 1);
            let lx1 = (lx0 + 1).min(lw as isize - 1);
            let ly1 = (ly0 + 1).min(lh as isize - 1);
            let p00 = proj.get(lx0, ly0);
            let p10 = proj.get(lx1, ly0);
            let p01 = proj.get(lx0, ly1);
            let p11 = proj.get(lx1, ly1);
            let mut span_x = 0.0f32;
            let mut span_y = 0.0f32;
            for ch in [0usize, 2] {
                let mn = p00[ch].min(p10[ch]).min(p01[ch]).min(p11[ch]);
                let mx = p00[ch].max(p10[ch]).max(p01[ch]).max(p11[ch]);
                span_x = span_x.max((mx - mn) * prev.w as f32);
            }
            for ch in [1usize, 3] {
                let mn = p00[ch].min(p10[ch]).min(p01[ch]).min(p11[ch]);
                let mx = p00[ch].max(p10[ch]).max(p01[ch]).max(p11[ch]);
                span_y = span_y.max((mx - mn) * prev.h as f32);
            }
            let pr = if span_x.max(span_y) > 1.5 {
                proj.get((x >> 1).min(lw - 1) as isize, (y >> 1).min(lh - 1) as isize)
            } else {
                proj.sample(uvx, uvy)
            };
            let upx = (uvx + pr[0]).clamp(0.0, 1.0);
            let upy = (uvy + pr[1]).clamp(0.0, 1.0);
            let ucx = (uvx + pr[2]).clamp(0.0, 1.0);
            let ucy = (uvy + pr[3]).clamp(0.0, 1.0);
            let mv_px = (len2([pr[0], pr[1]]) + len2([pr[2], pr[3]])) * prev.w as f32;
            let cp = if mv_px > 0.25 { prev.sample_catmull_clamped(upx, upy) } else { prev.sample_bilinear(upx, upy) };
            let cc = if mv_px > 0.25 { curr.sample_catmull_clamped(ucx, ucy) } else { curr.sample_bilinear(ucx, ucy) };
            let rp = prev.sample_bilinear(uvx, uvy);
            let rc = curr.sample_bilinear(uvx, uvy);

            let y_prev = cp[0] * LW[0] + cp[1] * LW[1] + cp[2] * LW[2];
            let y_curr = cc[0] * LW[0] + cc[1] * LW[1] + cc[2] * LW[2];
            let adj_luma = ((y_prev - y_curr).abs() - global_luma_jump * 1.05).max(0.0);
            let chroma_d = ((cp[0] - y_prev) - (cc[0] - y_curr)).abs()
                + ((cp[1] - y_prev) - (cc[1] - y_curr)).abs()
                + ((cp[2] - y_prev) - (cc[2] - y_curr)).abs();
            let wd = adj_luma + 0.5 * chroma_d;
            let rd = (rp[0] - rc[0]).abs() * LW[0] + (rp[1] - rc[1]).abs() * LW[1] + (rp[2] - rc[2]).abs() * LW[2];

            let mp = meta.sample(upx, upy);
            let mc = meta.sample(ucx, ucy);
            let mut op = mp[0].max(mc[2]);
            let mut oc = mc[1].max(mp[2]);
            let mh = meta.sample(uvx, uvy);
            if mv_px > 1.5 && wd > 0.10 {
                let curr_at_uvp = curr.sample_bilinear(upx, upy);
                let prev_at_uvc = prev.sample_bilinear(ucx, ucy);
                let dp = (cp[0] - curr_at_uvp[0]).abs().max((cp[1] - curr_at_uvp[1]).abs()).max((cp[2] - curr_at_uvp[2]).abs());
                let dc = (cc[0] - prev_at_uvc[0]).abs().max((cc[1] - prev_at_uvc[1]).abs()).max((cc[2] - prev_at_uvc[2]).abs());
                let static_at_uvp = 1.0 - smoothstep(0.015, 0.045, dp);
                let static_at_uvc = 1.0 - smoothstep(0.015, 0.045, dc);
                oc = oc.max(static_at_uvp);
                op = op.max(static_at_uvc);
            }
            let (wp, wc) = asymmetric_occlusion_weights(alpha, op, oc);
            let prefer_prev = op * (1.0 - oc);
            let prefer_curr = oc * (1.0 - op);
            let asym = smoothstep(0.15, 0.80, prefer_prev.max(prefer_curr));
            let trust = asym.max(mh[3] * (1.0 - smoothstep(0.08, 0.28, wd))).clamp(0.0, 1.0);
            let d_c = (rp[0] - rc[0]).abs().max((rp[1] - rc[1]).abs()).max((rp[2] - rc[2]).abs());
            let mut hud_lock = 0.0f32;
            if d_c < 0.022 {
                let fr_static = 1.0 - smoothstep(0.008, 0.022, d_c);
                let low_motion = 1.0 - smoothstep(0.40, 1.20, mv_px);
                let dx = 1.0 / prev.w as f32;
                let dy = 1.0 / prev.h as f32;
                let mut static_nbrs = 0.0f32;
                let mut edge_contrast = 0.0f32;
                for &(ox, oy) in &[(dx, 0.0), (-dx, 0.0), (0.0, dy), (0.0, -dy)] {
                    let nux = (uvx + ox).clamp(0.0, 1.0);
                    let nuy = (uvy + oy).clamp(0.0, 1.0);
                    let np = prev.sample_bilinear(nux, nuy);
                    let nc = curr.sample_bilinear(nux, nuy);
                    let nd_max = (np[0] - nc[0]).abs().max((np[1] - nc[1]).abs()).max((np[2] - nc[2]).abs());
                    static_nbrs += 1.0 - smoothstep(0.010, 0.024, nd_max);
                    let ep = (rp[0] - np[0]).abs().max((rp[1] - np[1]).abs()).max((rp[2] - np[2]).abs());
                    let ec = (rc[0] - nc[0]).abs().max((rc[1] - nc[1]).abs()).max((rc[2] - nc[2]).abs());
                    edge_contrast = edge_contrast.max(ep.min(ec));
                }
                let ui_interior = smoothstep(3.1, 3.7, static_nbrs);
                let ui_stroke = smoothstep(1.5, 2.0, static_nbrs) * smoothstep(0.10, 0.22, edge_contrast);
                let ui_l0 = smoothstep(0.28, 0.62, mh[2]);
                hud_lock = (fr_static * ui_interior.max(ui_stroke).max(ui_l0).max(low_motion)).clamp(0.0, 1.0);
            }

            let mut px = [0.0; 3];
            for ch in 0..3 {
                let warped = cp[ch] * wp + cc[ch] * wc;
                let fb = if rd < 0.045 { rp[ch] * omt + rc[ch] * alpha } else if alpha < 0.5 { rp[ch] } else { rc[ch] };
                let s = fb * (1.0 - trust) + warped * trust;
                let native = rp[ch] * omt + rc[ch] * alpha;
                px[ch] = s * (1.0 - hud_lock) + native * hud_lock;
            }
            out.px[y * prev.w + x] = px;
        }
    }
    (out, false)
}

/// Procedural multi-scale non-repeating game scenery (macro terrain/hills + mid pillars + fine brick detail).
fn sample_rich_world(wx: f32, wy: f32) -> [f32; 3] {
    // Low-frequency non-periodic macro structures at L4/L3
    let hill1 = (-((wx - 70.0).powi(2) + (wy - 50.0).powi(2)) / 1400.0).exp();
    let hill2 = (-((wx - 175.0).powi(2) + (wy - 76.0).powi(2)) / 1100.0).exp();
    let pillar = if (wx - 120.0).abs() < 14.0 && wy > 24.0 { 0.35 } else { 0.0 };
    // Mid- and high-frequency natural texture detail
    let r = 0.22 + 0.38 * hill1 + pillar + 0.14 * (wx * 0.067).sin() * (wy * 0.083).cos() + 0.09 * ((wx + wy) * 0.23).sin();
    let g = 0.26 + 0.36 * hill2 + 0.18 * hill1 + 0.14 * (wx * 0.053 + 1.1).cos() * (wy * 0.091).sin() + 0.08 * ((wx - wy * 0.7) * 0.21).cos();
    let b = 0.24 + 0.28 * (1.0 - hill1) * (wy / 128.0) + 0.12 * (wx * 0.071 + 0.5).cos();
    let bx = (wx.rem_euclid(24.0) - 12.0).abs();
    let by = (wy.rem_euclid(18.0) - 9.0).abs();
    let seam = if bx < 1.2 || by < 1.2 { 0.65 } else { 1.0 };
    [(r * seam).clamp(0.02, 0.96), (g * seam).clamp(0.02, 0.96), (b * seam).clamp(0.02, 0.96)]
}

#[test]
fn pyramid_interpolation_handles_motion_occlusion_flashes_and_stationary_hud() {
    const W: usize = 256;
    const H: usize = 128;

    // A 60-pixel pan exceeds the single-scale search radius.
    let render_pan = |shift_x: f32, luma_boost: f32| -> RgbImg {
        let mut img = RgbImg::new(W, H);
        for y in 0..H {
            for x in 0..W {
                let c = sample_rich_world(x as f32 - shift_x, y as f32);
                img.px[y * W + x] = [
                    (c[0] + luma_boost).clamp(0.0, 1.0),
                    (c[1] + luma_boost).clamp(0.0, 1.0),
                    (c[2] + luma_boost).clamp(0.0, 1.0),
                ];
            }
        }
        img
    };
    let pan_prev = render_pan(0.0, 0.0);
    let pan_gt = render_pan(30.0, 0.0);
    let pan_curr = render_pan(60.0, 0.0);
    let baseline_pan = interpolate_single_scale(&pan_prev, &pan_curr, 0.5);
    let (pyramid_pan, cut_pan) = interpolate_pyramid(&pan_prev, &pan_curr, 0.5);
    assert!(!cut_pan, "fast pan must not trigger false scene cut");
    // Exclude pixels that only exist at one endpoint.
    let pan_roi = |x, y| (68..W - 64).contains(&x) && (12..H - 12).contains(&y);
    let psnr_baseline_pan = psnr(&baseline_pan, &pan_gt, pan_roi);
    let psnr_pyramid_pan = psnr(&pyramid_pan, &pan_gt, pan_roi);
    assert!(
        psnr_pyramid_pan > psnr_baseline_pan + 8.0 && psnr_pyramid_pan > 30.0,
        "Fast +60px pan: expected pyramid ({psnr_pyramid_pan:.2} dB) to exceed single-scale ({psnr_baseline_pan:.2} dB) by > 8 dB"
    );

    // Foreground motion exposes and hides textured background pixels.
    let render_occ = |box_x: f32| -> RgbImg {
        let mut img = RgbImg::new(W, H);
        for y in 0..H {
            for x in 0..W {
                let fx = x as f32;
                let fy = y as f32;
                if (box_x..box_x + 40.0).contains(&fx) && (36.0..92.0).contains(&fy) {
                    // Rich foreground character armor texture
                    let lx = fx - box_x;
                    let ly = fy - 36.0;
                    let emblem = if (lx - 20.0).abs() < 6.0 && (ly - 28.0).abs() < 6.0 { 0.95 } else { 0.78 };
                    img.px[y * W + x] = [emblem, 0.16 + 0.006 * lx, 0.14 + 0.005 * ly];
                } else {
                    img.px[y * W + x] = sample_rich_world(fx, fy);
                }
            }
        }
        img
    };
    let occ_prev = render_occ(70.0);
    let occ_gt = render_occ(80.0);
    let occ_curr = render_occ(90.0);
    let baseline_occ = interpolate_single_scale(&occ_prev, &occ_curr, 0.5);
    let (pyramid_occ, cut_occ) = interpolate_pyramid(&occ_prev, &occ_curr, 0.5);
    assert!(!cut_occ);
    // Score the moving foreground and its newly exposed edges.
    let roi = |x: usize, y: usize| (66..134).contains(&x) && (32..96).contains(&y);
    let psnr_baseline_occ = psnr(&baseline_occ, &occ_gt, roi);
    let psnr_pyramid_occ = psnr(&pyramid_occ, &occ_gt, roi);
    assert!(
        psnr_pyramid_occ > psnr_baseline_occ + 2.5 && psnr_pyramid_occ > 25.0,
        "Occlusion/disocclusion ROI: expected pyramid ({psnr_pyramid_occ:.2} dB) to exceed single-scale ({psnr_baseline_occ:.2} dB)"
    );

    // Add 0.20 brightness during a 24-pixel pan.
    let lit_prev = render_pan(0.0, 0.0);
    let lit_gt = render_pan(12.0, 0.10);
    let lit_curr = render_pan(24.0, 0.20);
    let baseline_lit = interpolate_single_scale(&lit_prev, &lit_curr, 0.5);
    let (pyramid_lit, cut_lit) = interpolate_pyramid(&lit_prev, &lit_curr, 0.5);
    assert!(!cut_lit, "lighting shift with high NCC must not trigger false scene cut");
    let lit_roi = |x, y| (32..W - 12).contains(&x) && (12..H - 12).contains(&y);
    let psnr_baseline_lit = psnr(&baseline_lit, &lit_gt, lit_roi);
    let psnr_pyramid_lit = psnr(&pyramid_lit, &lit_gt, lit_roi);
    assert!(
        psnr_pyramid_lit > psnr_baseline_lit + 4.0 && psnr_pyramid_lit > 28.0,
        "Lighting flash +24px motion: expected pyramid ({psnr_pyramid_lit:.2} dB) to exceed single-scale ({psnr_baseline_lit:.2} dB)"
    );

    // The crosshair and health bar stay fixed while the background moves.
    let is_hud = |x: usize, y: usize| -> bool {
        let crosshair = ((x as isize - 128).abs() <= 1 && (y as isize - 64).abs() <= 10)
            || ((y as isize - 64).abs() <= 1 && (x as isize - 128).abs() <= 10);
        let hp_bar = (20..92).contains(&x) && (12..20).contains(&y);
        crosshair || hp_bar
    };
    let render_hud = |shift_x: f32| -> RgbImg {
        let mut img = render_pan(shift_x, 0.0);
        for y in 0..H {
            for x in 0..W {
                if is_hud(x, y) {
                    img.px[y * W + x] = if y < 24 { [0.95, 0.12, 0.12] } else { [0.98, 0.98, 0.98] };
                }
            }
        }
        img
    };
    let hud_prev = render_hud(0.0);
    let hud_gt = render_hud(16.0);
    let hud_curr = render_hud(32.0);
    let (pyramid_hud, _) = interpolate_pyramid(&hud_prev, &hud_curr, 0.5);
    let psnr_pyramid_hud_only = psnr(&pyramid_hud, &hud_gt, is_hud);
    let psnr_pyramid_bg_only = psnr(&pyramid_hud, &hud_gt, |x, y| {
        !is_hud(x, y) && (40..W - 12).contains(&x) && (24..H - 12).contains(&y)
    });
    assert!(
        psnr_pyramid_hud_only > 45.0,
        "Stationary HUD PSNR must exceed 45 dB (got {psnr_pyramid_hud_only:.2} dB)"
    );
    assert!(
        psnr_pyramid_bg_only > 28.0,
        "Moving background PSNR must exceed 28 dB (got {psnr_pyramid_bg_only:.2} dB)"
    );

    // A cut to white must discard the previous scene.
    let mut white_flash = RgbImg::new(W, H);
    white_flash.px.fill([0.97, 0.97, 0.97]);
    let (pyramid_cut, cut_detected) = interpolate_pyramid(&pan_prev, &white_flash, 0.5);
    assert!(cut_detected, "near-white flash transition must trigger scene cut");
    assert!(psnr(&pyramid_cut, &white_flash, |_, _| true) > 90.0);

    eprintln!(
        "\n[Lunet-FG Benchmark] FastPan60: single={psnr_baseline_pan:.2}dB -> pyramid={psnr_pyramid_pan:.2}dB (+{:.2}dB) | \
         OcclusionROI: single={psnr_baseline_occ:.2}dB -> pyramid={psnr_pyramid_occ:.2}dB (+{:.2}dB) | \
         FlashMotion: single={psnr_baseline_lit:.2}dB -> pyramid={psnr_pyramid_lit:.2}dB (+{:.2}dB) | \
         HUD={psnr_pyramid_hud_only:.2}dB / BG={psnr_pyramid_bg_only:.2}dB\n",
        psnr_pyramid_pan - psnr_baseline_pan,
        psnr_pyramid_occ - psnr_baseline_occ,
        psnr_pyramid_lit - psnr_baseline_lit,
    );
}

#[test]
fn moving_orb_centroid_tracks_interpolation_time() {
    const W: usize = 160;
    const H: usize = 64;
    let render_orb = |cx: f32| -> RgbImg {
        let mut img = RgbImg::new(W, H);
        for y in 0..H {
            for x in 0..W {
                let dx = (x as f32 + 0.5) - cx;
                let dy = (y as f32 + 0.5) - 32.0;
                let g = (-(dx * dx + dy * dy) / 36.0).exp();
                img.px[y * W + x] = [0.08 + 0.88 * g, 0.10 + 0.70 * g, 0.14 + 0.30 * g];
            }
        }
        img
    };
    let prev = render_orb(40.0);
    let curr = render_orb(64.0); // +24 px
    let mut prev_cx = 40.0f32;
    for &(alpha, expected_cx) in &[
        (0.25f32, 46.0f32),
        (1.0 / 3.0, 48.0),
        (0.50, 52.0),
        (2.0 / 3.0, 56.0),
        (0.75, 58.0),
    ] {
        let (out, cut) = interpolate_pyramid(&prev, &curr, alpha);
        assert!(!cut);
        let (mut wx, mut ws) = (0.0f32, 0.0f32);
        for y in 0..H {
            for x in 0..W {
                let v = (out.px[y * W + x][0] - 0.12).max(0.0);
                wx += (x as f32 + 0.5) * v;
                ws += v;
            }
        }
        let cx = wx / ws.max(1e-5);
        assert!(
            cx > prev_cx && (cx - expected_cx).abs() < 1.25,
            "t={alpha}: expected centroid ~{expected_cx}, got {cx} (prev_cx={prev_cx})"
        );
        prev_cx = cx;
    }
}

#[path = "android/framegen_spv.rs"]
mod shaders;

#[test]
fn each_compute_stage_has_its_own_spirv_module() {
    use shaders::*;
    let stages = [
        FG_PYR_INIT_SPV, FG_PYR_DOWN_SPV, FG_SCENE_CUT_SPV, FG_FLOW_EST_SPV,
        FG_FLOW_FILTER_SPV, FG_OCCLUSION_HUD_SPV, FG_FLOW_PROJECT_SPV, FG_SYNTHESIZE_SPV,
    ];
    for (index, module) in stages.iter().enumerate() {
        assert_eq!(module.first(), Some(&0x07230203), "SPIR-V magic at stage {index}");
        assert!(!stages[..index].contains(module), "duplicate stage {index}");
    }

    let flow_proj = include_str!("../shaders/framegen/fg_flow_project.comp");
    assert!(flow_proj.contains("-t * best_v * pc.inv_size"));
    assert!(flow_proj.contains("omt * best_v * pc.inv_size"));

    let fg_rs = include_str!("android/framegen.rs");
    assert!(!fg_rs.contains("libGLESv3.so"), "legacy GLES3 prototype must be removed");
    assert!(!fg_rs.contains("glReadPixels"), "synchronous glReadPixels stall must be removed");
}
