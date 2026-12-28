//! Parsers for Wine/DXVK run logs: probe lines printed by Lunet test executables, DXVK's
//! device banner, and known failure signatures of the Wine + DXVK + PanVK path.

/// GPU adapter as reported by `IDXGIAdapter::GetDesc`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adapter {
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    pub vram_mib: Option<u64>,
}

/// Failure signatures seen while bringing up the path, each with its known cause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KnownFailure {
    /// `wine_vkCreateInstance ... res=N`; `-7` was the missing `VK_WINE_nulldrv_surface`.
    VkCreateInstance(i32),
    /// `map_image_into_view failed to set ... protection`: PE `.text` not executable (shim missing).
    MapImageProtection,
    /// A test executable printed `..._READBACK FAIL`.
    ReadbackFail,
}

/// Average frame rate printed by the offscreen demo (`FRAMES n seconds s avg_fps x`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameSummary {
    pub frames: u64,
    pub seconds: f64,
    pub avg_fps: f64,
}

/// Everything extracted from one run log (stdout+stderr and the DXVK logs concatenated).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunReport {
    pub adapter: Option<Adapter>,
    pub dxvk_device: Option<String>,
    pub dxvk_driver: Option<String>,
    pub readback_pass: bool,
    /// `center_bgra=` (cube demo) or `center=` (smoke test) readback pixel.
    pub center_pixel: Option<[u8; 4]>,
    /// Per-second samples `(t, fps)`.
    pub fps_samples: Vec<(f64, f64)>,
    pub frames: Option<FrameSummary>,
    pub exit_code: Option<i32>,
    pub failures: Vec<KnownFailure>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// DXVK ran on PanVK and the run produced a passing readback or a frame summary.
    Pass,
    Fail,
}

impl RunReport {
    pub fn verdict(&self) -> Verdict {
        let on_panvk = self
            .dxvk_driver
            .as_deref()
            .is_some_and(|d| d.starts_with("panvk"));
        let produced = self.readback_pass || self.frames.is_some_and(|f| f.frames > 0);
        if on_panvk && produced && self.failures.is_empty() && self.exit_code == Some(0) {
            Verdict::Pass
        } else {
            Verdict::Fail
        }
    }
}

fn parse_hex(s: &str) -> Option<u32> {
    u32::from_str_radix(s.strip_prefix("0x")?, 16).ok()
}

fn value_after<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let start = line.find(key)? + key.len();
    line[start..].split_whitespace().next()
}

fn parse_pixel(s: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut parts = s.split(',');
    for slot in &mut out {
        *slot = parts.next()?.trim().parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

fn parse_adapter(line: &str) -> Option<Adapter> {
    let rest = &line[line.find("adapter \"")? + "adapter \"".len()..];
    let end = rest.find('"')?;
    let tail = &rest[end + 1..];
    Some(Adapter {
        name: rest[..end].to_owned(),
        vendor_id: parse_hex(value_after(tail, "vendor ")?)?,
        device_id: parse_hex(value_after(tail, "device ")?)?,
        vram_mib: value_after(tail, "vram ").and_then(|v| v.parse().ok()),
    })
}

fn parse_frames(line: &str) -> Option<FrameSummary> {
    Some(FrameSummary {
        frames: value_after(line, "FRAMES ")?.parse().ok()?,
        seconds: value_after(line, " seconds ")?.parse().ok()?,
        avg_fps: value_after(line, " avg_fps ")?.parse().ok()?,
    })
}

fn parse_fps_sample(line: &str) -> Option<(f64, f64)> {
    Some((
        value_after(line, "FPS t=")?.parse().ok()?,
        value_after(line, " fps=")?.parse().ok()?,
    ))
}

/// Parses a run log. Unknown lines are ignored; nothing here panics on malformed input.
pub fn parse_run_log(text: &str) -> RunReport {
    let mut r = RunReport::default();
    for line in text.lines() {
        if let Some(dev) = line.split("Found device: ").nth(1) {
            r.dxvk_device.get_or_insert_with(|| dev.trim().to_owned());
        } else if let Some(drv) = line.split("Driver   : ").nth(1) {
            r.dxvk_driver.get_or_insert_with(|| drv.trim().to_owned());
        } else if line.contains("adapter \"") {
            if let Some(a) = parse_adapter(line) {
                r.adapter.get_or_insert(a);
            }
        } else if line.contains("FPS t=") {
            r.fps_samples.extend(parse_fps_sample(line));
        } else if line.contains("FRAMES ") && line.contains("avg_fps") {
            r.frames = parse_frames(line).or(r.frames);
        } else if line.contains("readback pitch") {
            let px = value_after(line, "center_bgra=").or_else(|| value_after(line, "center="));
            r.center_pixel = px.and_then(parse_pixel).or(r.center_pixel);
        } else if let Some(code) = line.trim().strip_prefix("rc=") {
            r.exit_code = code.trim().parse().ok();
        } else if line.contains("wine_vkCreateInstance") {
            if let Some(res) =
                value_after(line, "res=").and_then(|v| v.trim_end_matches(',').parse().ok())
            {
                r.failures.push(KnownFailure::VkCreateInstance(res));
            }
        } else if line.contains("map_image_into_view failed to set")
            && !r.failures.contains(&KnownFailure::MapImageProtection)
        {
            r.failures.push(KnownFailure::MapImageProtection);
        }
        if line.contains("_READBACK PASS") {
            r.readback_pass = true;
        } else if line.contains("_READBACK FAIL") {
            r.failures.push(KnownFailure::ReadbackFail);
        }
    }
    // The offscreen cube demo has no PASS line: a frame summary plus a readback counts as one.
    if r.frames.is_some() && r.center_pixel.is_some() {
        r.readback_pass = true;
    }
    r
}
