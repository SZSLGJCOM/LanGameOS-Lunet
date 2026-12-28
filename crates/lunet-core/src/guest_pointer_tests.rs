use super::{GuestSeat, SEAT_NONE, clamp_to_output, default_visible_seat, pack_seat};

#[test]
fn direct_contact_and_continuous_moves_share_the_visible_seat() {
    let mut seat = GuestSeat::default();
    assert_eq!(seat.place(1304.0, 600.0), None);
    assert_eq!(seat.snapshot(), None);
    assert_eq!(seat.set_bounds(344, 0, 1920, 1200), Some((1304.0, 600.0)));
    assert_eq!(seat.snapshot(), Some((1304_i64 << 32) | 600));
    assert_eq!(seat.place(100.0, 600.0), Some((344.0, 600.0)));
    // No dead travel in the black bars when reversing the stick.
    assert_eq!(seat.move_by(2.0, 0.0), Some((346.0, 600.0)));
    assert_eq!(seat.move_by(2200.0, -900.0), Some((2263.0, 0.0)));
    assert_eq!(seat.place(1304.0, 600.0), Some((1304.0, 600.0)));
    assert_eq!(seat.move_by(878.0, -416.0), Some((2182.0, 184.0)));
    assert_eq!(seat.set_bounds(344, 0, 1920, 1200), None);
    assert_eq!(seat.set_bounds(0, 135, 1440, 810), Some((1439.0, 184.0)));
    assert_eq!(seat.move_by(0.0, 1000.0), Some((1439.0, 944.0)));
}

#[test]
fn first_relative_move_starts_inside_the_visible_picture() {
    let mut seat = GuestSeat::default();
    assert_eq!(seat.set_bounds(344, 0, 1920, 1200), None);
    assert_eq!(seat.move_by(1.0, -2.0), Some((1650.0, 454.0)));
}

#[test]
fn publishing_bounds_does_not_steal_focus_before_a_request() {
    let mut seat = GuestSeat::default();
    assert_eq!(seat.set_bounds(0, 0, 2608, 1200), None);
    assert_eq!(seat.place(0.0, 0.0), Some((0.0, 0.0)));
    assert_eq!(seat.set_bounds(0, 0, 0, 0), None);
    assert_eq!(seat.move_by(6.0, 9.0), None);
    assert_eq!(seat.set_bounds(0, 0, 2608, 1200), Some((6.0, 9.0)));
}

#[test]
fn clamp_uses_inclusive_pixel_bounds() {
    assert_eq!(clamp_to_output(-4.0, 50.0, 2322, 1038), (0.0, 50.0));
    assert_eq!(
        clamp_to_output(3000.0, 2000.0, 2322, 1038),
        (2321.0, 1037.0)
    );
}

#[test]
fn relative_and_absolute_share_the_same_clamp() {
    let mut seat = GuestSeat::default();
    assert_eq!(seat.set_bounds(0, 0, 100, 80), None);
    assert_eq!(seat.place(10.0, 10.0), Some((10.0, 10.0)));
    assert_eq!(seat.move_by(5.0, -20.0), Some((15.0, 0.0)));
    assert_eq!(seat.place(15.0, -3.0), Some((15.0, 0.0)));
}

#[test]
fn an_unready_seat_keeps_pending_movement_without_acknowledging_the_origin() {
    let mut seat = GuestSeat::default();
    assert_eq!(seat.place(640.0, 400.0), None);
    assert_eq!(seat.set_bounds(0, 0, 2322, 0), None);
    assert_eq!(seat.move_by(5.0, -5.0), None);
    assert_eq!(seat.snapshot(), None);
    assert_eq!(seat.set_bounds(0, 0, 1280, 800), Some((645.0, 395.0)));
    assert_eq!(seat.snapshot(), Some((645_i64 << 32) | 395));
}

#[test]
fn jni_ack_keeps_x_in_the_upper_word_and_distinguishes_the_origin() {
    assert_eq!(pack_seat(1200.4, 17.6), (1200_i64 << 32) | 18);
    assert_eq!(pack_seat(0.0, 0.0), 0);
    assert_eq!(SEAT_NONE, i64::MIN);
}

#[test]
fn initial_pointer_stays_clear_of_the_top_left_controls() {
    let (x, y) = default_visible_seat(2322, 1038);
    assert!((x - 1578.28).abs() < 0.1);
    assert!((y - 394.06).abs() < 0.1);
    let (sx, sy) = default_visible_seat(1280, 800);
    assert!((sx - 869.72).abs() < 0.1);
    assert!((sy - 303.62).abs() < 0.1);
    assert!(x > 80.0 && y > 80.0 && x < 2240.0);
}
