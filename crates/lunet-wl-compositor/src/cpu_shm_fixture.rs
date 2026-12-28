//! Engineering-only host-generated XRGB8888 fixture for the SHM presenter.
//!
//! Off unless `LUNET_CPU_SHM_FIXTURE` is explicitly enabled. Size extras and the
//! hold/single-submit mode are ignored when the fixture gate is off, so ordinary
//! Steam/vkcube sessions are not resized or frozen by leftover engineering env.

pub const DEFAULT_WIDTH: u32 = 2322;
pub const DEFAULT_HEIGHT: u32 = 1038;
pub const MAX_EDGE: u32 = 4096;
pub const MAX_BYTES: usize = 16 * 1024 * 1024;

/// Memory order matches the existing fixture: XRGB8888 stored as B, G, R, X
/// and presented as `PixelSwizzle::Bgrx`.
pub const MARKER_TL: [u8; 4] = [0x00, 0x00, 0xFF, 0x00]; // red
pub const MARKER_TR: [u8; 4] = [0x00, 0xFF, 0x00, 0x00]; // green
pub const MARKER_BL: [u8; 4] = [0xFF, 0x00, 0x00, 0x00]; // blue
pub const MARKER_BR: [u8; 4] = [0x00, 0xFF, 0xFF, 0x00]; // yellow
pub const MARKER_MID: [u8; 4] = [0xFF, 0x00, 0xFF, 0x00]; // magenta

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FixtureSize {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixtureSizeError {
    MissingPair,
    Unparsed,
    Zero,
    TooLarge,
}

fn parse_dim(raw: Option<&str>) -> Result<Option<u32>, FixtureSizeError> {
    let Some(text) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    text.parse::<u32>().map(Some).map_err(|_| FixtureSizeError::Unparsed)
}

pub fn size_from_env_values(
    width: Option<&str>,
    height: Option<&str>,
) -> Result<FixtureSize, FixtureSizeError> {
    match (parse_dim(width)?, parse_dim(height)?) {
        (None, None) => Ok(FixtureSize {
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
        }),
        (Some(width), Some(height)) => validate_size(width, height),
        _ => Err(FixtureSizeError::MissingPair),
    }
}

pub fn validate_size(width: u32, height: u32) -> Result<FixtureSize, FixtureSizeError> {
    if width == 0 || height == 0 {
        return Err(FixtureSizeError::Zero);
    }
    let Some(bytes) = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
    else {
        return Err(FixtureSizeError::TooLarge);
    };
    if width > MAX_EDGE || height > MAX_EDGE || bytes > MAX_BYTES {
        return Err(FixtureSizeError::TooLarge);
    }
    Ok(FixtureSize { width, height })
}

#[allow(dead_code)] // called from the linux/android compositor server
pub fn size_from_env() -> Result<FixtureSize, FixtureSizeError> {
    size_from_env_values(
        std::env::var("LUNET_CPU_SHM_FIXTURE_WIDTH")
            .ok()
            .as_deref(),
        std::env::var("LUNET_CPU_SHM_FIXTURE_HEIGHT")
            .ok()
            .as_deref(),
    )
}

pub fn hold_from_env_value(raw: Option<&str>) -> bool {
    raw.is_some_and(|value| {
        let value = value.trim();
        value == "1"
            || value.eq_ignore_ascii_case("true")
            || value.eq_ignore_ascii_case("yes")
            || value.eq_ignore_ascii_case("on")
    })
}

#[allow(dead_code)] // called from the linux/android compositor server
pub fn hold_from_env() -> bool {
    hold_from_env_value(std::env::var("LUNET_CPU_SHM_FIXTURE_HOLD").ok().as_deref())
}

/// Submit when the source size changed (even during hold) or when hold has not
/// yet seen a successful submit. A later hold after frames already landed stops
/// immediately so restore can run without another frame submission.
pub fn should_submit(
    hold: bool,
    any_submitted: bool,
    last: Option<(u32, u32)>,
    size: (u32, u32),
) -> bool {
    if last != Some(size) {
        return true;
    }
    !(hold && any_submitted)
}

pub fn marker_extent(width: u32, height: u32) -> u32 {
    let cap = (width.min(height) / 4).min(48);
    cap.max(1)
}

fn put_px(buf: &mut [u8], width: u32, x: u32, y: u32, px: [u8; 4]) {
    let i = (y as usize * width as usize + x as usize) * 4;
    if i + 3 < buf.len() {
        buf[i..i + 4].copy_from_slice(&px);
    }
}

fn fill_block(buf: &mut [u8], width: u32, x0: u32, y0: u32, side: u32, px: [u8; 4]) {
    for y in y0..y0.saturating_add(side) {
        for x in x0..x0.saturating_add(side) {
            put_px(buf, width, x, y, px);
        }
    }
}

/// Paint a geometric field plus high-contrast corner/center markers.
/// `phase` animates a strip below the top markers and never overwrites them.
pub fn paint_xrgb8888(buf: &mut [u8], width: u32, height: u32, phase: u8) {
    let Some(needed) = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
    else {
        return;
    };
    if buf.len() != needed || width == 0 || height == 0 {
        return;
    }
    for y in 0..height {
        for x in 0..width {
            put_px(
                buf,
                width,
                x,
                y,
                [
                    (x as u8).wrapping_add(y as u8),
                    (y as u8).wrapping_add(32),
                    (x as u8).wrapping_add(64),
                    0x00,
                ],
            );
        }
    }
    let side = marker_extent(width, height);
    fill_block(buf, width, 0, 0, side, MARKER_TL);
    fill_block(buf, width, width.saturating_sub(side), 0, side, MARKER_TR);
    fill_block(buf, width, 0, height.saturating_sub(side), side, MARKER_BL);
    fill_block(
        buf,
        width,
        width.saturating_sub(side),
        height.saturating_sub(side),
        side,
        MARKER_BR,
    );
    let mid_x = width / 2;
    let mid_y = height / 2;
    let mid_side = side.min(width / 2).min(height / 2).max(1);
    fill_block(
        buf,
        width,
        mid_x.saturating_sub(mid_side / 2),
        mid_y.saturating_sub(mid_side / 2),
        mid_side,
        MARKER_MID,
    );
    let strip_y = side.saturating_add(4).min(height.saturating_sub(1));
    if strip_y >= side && strip_y < height.saturating_sub(side) {
        let start = side.min(width.saturating_sub(1));
        let stop = width.saturating_sub(side).max(start.saturating_add(1));
        for x in start..stop.min(start.saturating_add(256)) {
            put_px(
                buf,
                width,
                x,
                strip_y,
                [phase.wrapping_add(x as u8), 0x40, 0x80, 0x00],
            );
        }
    }
}

#[cfg(test)]
#[path = "cpu_shm_fixture_tests.rs"]
mod tests;
