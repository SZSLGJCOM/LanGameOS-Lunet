//! Guest seat pointer helpers shared by the Android session loop.
//!
//! Coordinates are compositor output pixels (the same space `inject_pointer_motion` uses).

/// JNI / Kotlin sentinel: no live guest seat (not a packed (0, 0)).
pub const SEAT_NONE: i64 = i64::MIN;

/// Window-pixel position shared by JNI and the compositor. Before the output
/// exists the position is pending, so it cannot be acknowledged as a live seat.
#[derive(Default)]
pub struct GuestSeat {
    bounds: (i32, i32, i32, i32),
    position: Option<(f64, f64)>,
}

impl GuestSeat {
    pub fn snapshot(&self) -> Option<i64> {
        let (_, _, w, h) = self.bounds;
        let (x, y) = self.position?;
        output_ready(w, h).then(|| pack_seat(x, y))
    }

    /// Reapply an existing request once when the visible rectangle changes.
    /// The Android session decides when it is safe to request initial focus.
    pub fn set_bounds(&mut self, left: i32, top: i32, w: i32, h: i32) -> Option<(f64, f64)> {
        let bounds = (left, top, w, h);
        if self.bounds == bounds {
            return None;
        }
        self.bounds = bounds;
        let (x, y) = self.position?;
        self.place(x, y)
    }

    pub fn place(&mut self, x: f64, y: f64) -> Option<(f64, f64)> {
        let (left, top, w, h) = self.bounds;
        let (ox, oy) = (f64::from(left), f64::from(top));
        if !output_ready(w, h) {
            self.position = Some((x, y));
            return None;
        }
        let (x, y) = clamp_to_output(x - ox, y - oy, w, h);
        self.position = Some((x + ox, y + oy));
        self.position
    }

    pub fn move_by(&mut self, dx: f64, dy: f64) -> Option<(f64, f64)> {
        // A hardware mouse or stick can move before Android requests its
        // initial position. Start inside the picture even on a wide window.
        let (x, y) = self.position.unwrap_or_else(|| {
            let (left, top, w, h) = self.bounds;
            let (x, y) = default_visible_seat(w, h);
            (f64::from(left) + x.round(), f64::from(top) + y.round())
        });
        self.place(x + dx, y + dy)
    }
}

fn clamp_to_output(x: f64, y: f64, output_w: i32, output_h: i32) -> (f64, f64) {
    let max_x = f64::from(output_w.max(1) - 1);
    let max_y = f64::from(output_h.max(1) - 1);
    (x.clamp(0.0, max_x), y.clamp(0.0, max_y))
}

/// Pack a clamped seat as `(x << 32) | y` for a JNI `jlong` ack.
pub fn pack_seat(x: f64, y: f64) -> i64 {
    let xi = x.round().clamp(0.0, f64::from(u32::MAX)) as u32;
    let yi = y.round().clamp(0.0, f64::from(u32::MAX)) as u32;
    (i64::from(xi) << 32) | i64::from(yi)
}

/// Whether the compositor has published a usable output.
/// `(0, 0)` is not live: clamping would collapse every request onto the origin.
fn output_ready(output_w: i32, output_h: i32) -> bool {
    output_w > 0 && output_h > 0
}

/// Same initial pointer position as LinuxPointerInput.requestVisibleDefaultSeat.
fn default_visible_seat(output_w: i32, output_h: i32) -> (f64, f64) {
    (
        f64::from(output_w.max(1) - 1) * 0.68,
        f64::from(output_h.max(1) - 1) * 0.38,
    )
}

#[cfg(test)]
#[path = "guest_pointer_tests.rs"]
mod tests;
