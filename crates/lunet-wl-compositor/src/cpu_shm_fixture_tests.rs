use super::{
    hold_from_env_value, marker_extent, paint_xrgb8888, should_submit, size_from_env_values,
    validate_size, FixtureSize, FixtureSizeError, DEFAULT_HEIGHT, DEFAULT_WIDTH, MARKER_BL,
    MARKER_BR, MARKER_MID, MARKER_TL, MARKER_TR, MAX_BYTES, MAX_EDGE,
};
use lunet_pc_runtime::compositor::{compute_dst_rect, ScaleMode};

#[test]
fn default_size_when_both_unset() {
    assert_eq!(
        size_from_env_values(None, None).unwrap(),
        FixtureSize {
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
        }
    );
    assert_eq!(
        size_from_env_values(Some(""), Some("  ")).unwrap(),
        FixtureSize {
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
        }
    );
}

#[test]
fn letterbox_source_is_accepted() {
    let size = size_from_env_values(Some("1200"), Some("900")).unwrap();
    assert_eq!(
        size,
        FixtureSize {
            width: 1200,
            height: 900,
        }
    );
    let rect = compute_dst_rect((size.width, size.height), (2322, 1038), ScaleMode::FitLetterbox);
    assert_eq!(rect.x, 469);
    assert_eq!(rect.y, 0);
    assert_eq!(rect.w, 1384);
    assert_eq!(rect.h, 1038);
}

#[test]
fn rejects_zero_unparsed_partial_and_oversized() {
    assert_eq!(
        size_from_env_values(Some("0"), Some("900")),
        Err(FixtureSizeError::Zero)
    );
    assert_eq!(
        size_from_env_values(Some("1200"), Some("0")),
        Err(FixtureSizeError::Zero)
    );
    assert_eq!(
        size_from_env_values(Some("abc"), Some("900")),
        Err(FixtureSizeError::Unparsed)
    );
    assert_eq!(
        size_from_env_values(Some("1200"), None),
        Err(FixtureSizeError::MissingPair)
    );
    assert_eq!(
        size_from_env_values(None, Some("900")),
        Err(FixtureSizeError::MissingPair)
    );
    assert_eq!(
        validate_size(MAX_EDGE + 1, 16),
        Err(FixtureSizeError::TooLarge)
    );
    let too_many = ((MAX_BYTES / 4) as u32).saturating_add(1);
    assert_eq!(
        validate_size(too_many, 1),
        Err(FixtureSizeError::TooLarge)
    );
}

#[test]
fn hold_defaults_off_and_allows_one_submit_then_freeze() {
    assert!(!hold_from_env_value(None));
    assert!(!hold_from_env_value(Some("0")));
    assert!(hold_from_env_value(Some("1")));
    assert!(should_submit(true, false, None, (2322, 1038)));
    assert!(!should_submit(
        true,
        true,
        Some((2322, 1038)),
        (2322, 1038)
    ));
    assert!(should_submit(
        true,
        true,
        Some((2322, 1038)),
        (1200, 900)
    ));
    assert!(should_submit(
        false,
        true,
        Some((2322, 1038)),
        (2322, 1038)
    ));
}

fn px(buf: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let i = (y as usize * width as usize + x as usize) * 4;
    [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
}

#[test]
fn paint_places_corner_and_center_markers() {
    let width = 64u32;
    let height = 48u32;
    let mut buf = vec![0u8; (width * height * 4) as usize];
    paint_xrgb8888(&mut buf, width, height, 7);
    let side = marker_extent(width, height);
    assert_eq!(px(&buf, width, 0, 0), MARKER_TL);
    assert_eq!(px(&buf, width, width - 1, 0), MARKER_TR);
    assert_eq!(px(&buf, width, 0, height - 1), MARKER_BL);
    assert_eq!(px(&buf, width, width - 1, height - 1), MARKER_BR);
    assert_eq!(px(&buf, width, width / 2, height / 2), MARKER_MID);
    let strip_y = side + 4;
    assert_ne!(px(&buf, width, side, strip_y), MARKER_TL);
    paint_xrgb8888(&mut buf, width, height, 99);
    assert_eq!(px(&buf, width, 0, 0), MARKER_TL);
    assert_eq!(px(&buf, width, width - 1, height - 1), MARKER_BR);
}
