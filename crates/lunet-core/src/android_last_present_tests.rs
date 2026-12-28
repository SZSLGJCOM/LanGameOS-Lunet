use super::*;

#[test]
fn empty_cache_does_not_replay() {
    assert!(take_replay(&mut None, true).is_none());
}

#[test]
fn reattach_or_replace_replays_held_frame() {
    let mut cache = None;
    let mut pixels = vec![1, 2, 3, 255];
    let allocation = pixels.as_ptr();
    store_last_cpu(&mut cache, 1, 1, PixelSwizzle::Rgba, &mut pixels, true);
    assert!(take_replay(&mut cache, false).is_none());
    let replay = take_replay(&mut cache, true).unwrap();
    assert!(cache.is_none());
    assert_eq!(replay.rgba.as_ptr(), allocation);
    assert_eq!(replay.rgba, [1, 2, 3, 255]);
}

#[test]
fn explicit_copy_reuses_same_size_cache_without_consuming_the_frame() {
    let mut cache = None;
    let mut first = vec![1; 8];
    let input_ptr = first.as_ptr();
    assert_eq!(
        store_last_cpu(&mut cache, 2, 1, PixelSwizzle::Rgba, &mut first, false),
        Some(CacheWrite::Copied)
    );
    let cache_ptr = cache.as_ref().unwrap().rgba.as_ptr();
    assert_eq!(first.as_ptr(), input_ptr);
    assert_eq!(first, [1; 8]);
    assert_ne!(cache_ptr, input_ptr);

    first.copy_from_slice(&[9, 9, 9, 9, 8, 8, 8, 8]);
    assert_eq!(
        store_last_cpu(&mut cache, 2, 1, PixelSwizzle::Bgra, &mut first, false),
        Some(CacheWrite::Copied)
    );
    let held = cache.as_ref().expect("cached");
    assert_eq!(held.rgba.as_ptr(), cache_ptr);
    assert_eq!((held.width, held.height), (2, 1));
    assert_eq!(held.swizzle, PixelSwizzle::Bgra);
    assert_eq!(held.rgba, [9, 9, 9, 9, 8, 8, 8, 8]);
    let mut resized = vec![3; 4];
    store_last_cpu(&mut cache, 1, 1, PixelSwizzle::Rgbx, &mut resized, false);
    let held = cache.as_ref().unwrap();
    assert_eq!((held.width, held.height), (1, 1));
    assert_eq!(held.swizzle, PixelSwizzle::Rgbx);
    assert_eq!(held.rgba, [3; 4]);
}

#[test]
fn packed_frames_rotate_two_allocations_without_overwriting_the_live_replay() {
    use lunet_pc_runtime::present_transfer::pack_pixel_rows;

    let mut cache: Option<CachedCpuFrame> = None;
    let mut spare = Vec::new();
    let mut allocations = Vec::new();
    for n in 1..=6u8 {
        let src = [n, 2, 3, 0, 0xee, 0xee, 5, 6, 7, 0];
        spare = pack_pixel_rows(&src, 1, 2, 6, false, spare).unwrap();
        let packed_ptr = spare.as_ptr();
        allocations.push(packed_ptr);
        if let Some(held) = &cache {
            assert_ne!(held.rgba.as_ptr(), packed_ptr);
            assert_eq!(held.rgba, [n - 1, 2, 3, 0, 5, 6, 7, 0]);
        }
        assert_eq!(
            store_last_cpu(&mut cache, 1, 2, PixelSwizzle::Bgrx, &mut spare, true),
            Some(CacheWrite::Swapped)
        );
        let held = cache.as_ref().expect("cached");
        assert_eq!(held.rgba.as_ptr(), packed_ptr);
        assert_eq!(held.rgba, [n, 2, 3, 0, 5, 6, 7, 0]);
        assert_eq!(held.swizzle, PixelSwizzle::Bgrx);
        assert_eq!((held.width, held.height), (1, 2));
        let replay = take_replay(&mut cache, true).unwrap();
        assert_eq!(replay.rgba.as_ptr(), allocations[n as usize - 1]);
        cache = Some(replay);
        if n == 1 {
            assert!(spare.is_empty());
        } else {
            assert_eq!(spare.as_ptr(), allocations[n as usize - 2]);
            assert_eq!(spare, [n - 1, 2, 3, 0, 5, 6, 7, 0]);
        }
    }
    assert_ne!(allocations[0], allocations[1]);
    assert_eq!(allocations[..4], allocations[2..]);
}

#[test]
fn resize_returns_old_storage_and_keeps_new_geometry_and_swizzle() {
    let mut cache = None;
    let mut first = vec![1, 2, 3, 4];
    let old_ptr = first.as_ptr();
    store_last_cpu(&mut cache, 1, 1, PixelSwizzle::Rgba, &mut first, true);
    let mut next = vec![5, 6, 7, 8, 9, 10, 11, 12];
    let new_ptr = next.as_ptr();
    store_last_cpu(&mut cache, 2, 1, PixelSwizzle::Rgbx, &mut next, true);
    assert_eq!(next, [1, 2, 3, 4]);
    assert_eq!(next.as_ptr(), old_ptr);
    let held = cache.expect("cached");
    assert_eq!((held.width, held.height), (2, 1));
    assert_eq!(held.swizzle, PixelSwizzle::Rgbx);
    assert_eq!(held.rgba, [5, 6, 7, 8, 9, 10, 11, 12]);
    assert_eq!(held.rgba.as_ptr(), new_ptr);
}

#[test]
fn invalid_frames_touch_neither_cache_nor_spare_in_either_mode() {
    let mut cache = None;
    let mut old = vec![1, 2, 3, 4];
    let ptr = old.as_ptr();
    store_last_cpu(&mut cache, 1, 1, PixelSwizzle::Rgba, &mut old, true);
    let before = cache.clone();
    let too_large = expected_rgba_len(2048, 2049).unwrap();
    assert!(too_large > MAX_CACHED_BYTES);
    for (width, height, len) in [
        (2, 1, 4), (0, 10, 0), (1, 1, 8), (2048, 2049, too_large), (u32::MAX, u32::MAX, 4),
    ] {
        let mut pixels = vec![7; len];
        let input_ptr = pixels.as_ptr();
        for swap in [true, false] {
            assert_eq!(
                store_last_cpu(&mut cache, width, height, PixelSwizzle::Bgra, &mut pixels, swap),
                None
            );
            assert_eq!(pixels.as_ptr(), input_ptr);
            assert_eq!(pixels.len(), len);
            assert_eq!(cache, before);
            assert_eq!(cache.as_ref().unwrap().rgba.as_ptr(), ptr);
            let mut empty = None;
            assert_eq!(
                store_last_cpu(&mut empty, width, height, PixelSwizzle::Bgra, &mut pixels, swap),
                None
            );
            assert!(empty.is_none());
        }
    }
}

#[test]
fn small_frame_in_oversized_storage_does_not_pin_the_allocation() {
    let mut cache = None;
    let mut pixels = Vec::with_capacity(MAX_CACHED_BYTES + 1);
    pixels.extend_from_slice(&[1, 2, 3, 4]);
    let ptr = pixels.as_ptr();
    assert_eq!(
        store_last_cpu(&mut cache, 1, 1, PixelSwizzle::Bgra, &mut pixels, true),
        Some(CacheWrite::Copied)
    );
    assert_eq!(pixels.as_ptr(), ptr);
    let held = cache.unwrap();
    assert_eq!(held.rgba, [1, 2, 3, 4]);
    assert!(held.rgba.capacity() <= MAX_CACHED_BYTES);
}

#[test]
fn stop_clears_copied_and_swapped_frames() {
    for swap in [true, false] {
        let mut cache = None;
        let mut pixels = vec![1, 2, 3, 4];
        store_last_cpu(&mut cache, 1, 1, PixelSwizzle::Rgba, &mut pixels, swap);
        assert!(cache.is_some());
        clear_last_cpu(&mut cache);
        assert!(cache.is_none());
        assert!(take_replay(&mut cache, true).is_none());
    }
}

#[test]
fn sample_corners_match_painted_identities() {
    let width = 4u32;
    let height = 2u32;
    let mut rgba = vec![0u8; 32];
    rgba[0..4].copy_from_slice(&[1, 2, 3, 4]);
    rgba[12..16].copy_from_slice(&[5, 6, 7, 8]);
    rgba[16..20].copy_from_slice(&[9, 10, 11, 12]);
    rgba[28..32].copy_from_slice(&[13, 14, 15, 16]);
    rgba[24..28].copy_from_slice(&[17, 18, 19, 20]);
    let samples = sample_corners(&rgba, width, height).expect("samples");
    assert_eq!(
        samples,
        [
            [1, 2, 3, 4],
            [5, 6, 7, 8],
            [9, 10, 11, 12],
            [13, 14, 15, 16],
            [17, 18, 19, 20],
        ]
    );
    assert!(format_corner_samples(samples).contains("tl=01020304"));
    assert!(sample_corners(&rgba[..8], width, height).is_none());
}

#[test]
fn nonblack_probe_ignores_padding_and_video_black() {
    let (w, h) = (32u32, 16u32);
    let mut rgba = vec![0u8; 32 * 16 * 4];
    // Opaque black, and video black (16) in every colour byte: black.
    for px in rgba.chunks_mut(4) {
        px.copy_from_slice(&[16, 16, 16, 0xff]);
    }
    assert_eq!(sample_nonblack(&rgba, w, h), Some(false));
    // One sampled pixel (cell 3,2 centre) above the threshold in a single channel: content.
    let (x, y) = ((2 * 3 + 1) * 32 / 16, (2 * 2 + 1) * 16 / 16);
    rgba[(y * 32 + x) * 4 + 2] = 17;
    assert_eq!(sample_nonblack(&rgba, w, h), Some(true));
    // Padding / alpha byte alone never counts.
    let mut padded = vec![0u8; 4 * 4 * 4];
    for px in padded.chunks_mut(4) {
        px[3] = 0xff;
    }
    assert_eq!(sample_nonblack(&padded, 4, 4), Some(false));
    // Tiny and mismatched frames.
    assert_eq!(sample_nonblack(&[0, 0, 40, 0], 1, 1), Some(true));
    assert_eq!(sample_nonblack(&rgba[..8], w, h), None);
    assert_eq!(sample_nonblack(&[], 0, 0), None);
}

#[test]
fn nonblack_probe_misses_content_between_samples() {
    // Accepted trade-off: a lit pixel that is not a cell centre is not seen.
    let mut rgba = vec![0u8; 16 * 16 * 4];
    rgba[0..3].copy_from_slice(&[255, 255, 255]);
    assert_eq!(sample_nonblack(&rgba, 16, 16), Some(false));
}

#[test]
fn surface_present_follows_the_newest_generation() {
    let marks = SurfacePresent::new();
    assert_eq!(marks.snapshot(), None);
    assert!(marks.needs_content_probe(0));
    // Start Surface (generation 0) shows a black frame, then content.
    marks.record(0, false);
    assert_eq!(marks.snapshot(), Some((0, false)));
    marks.record(0, true);
    assert_eq!(marks.snapshot(), Some((0, true)));
    assert!(!marks.needs_content_probe(0));
    // Sticky within a generation.
    marks.record(0, false);
    assert_eq!(marks.snapshot(), Some((0, true)));
    // A newer Surface starts over with its own first frame.
    marks.record(2, false);
    assert_eq!(marks.snapshot(), Some((2, false)));
    assert!(marks.needs_content_probe(2));
    // A late record for an older Surface is dropped.
    marks.record(1, true);
    assert_eq!(marks.snapshot(), Some((2, false)));
    marks.record(2, true);
    assert_eq!(marks.snapshot(), Some((2, true)));
    assert!(!marks.needs_content_probe(2));
    assert!(marks.needs_content_probe(3));
    // Saturates instead of wrapping.
    marks.record(u64::MAX, true);
    assert!(marks.snapshot().is_some_and(|(_, content)| content));
}

#[test]
fn surface_tokens_render_the_status_contract() {
    let marks = SurfacePresent::new();
    assert_eq!(
        surface_tokens(0, &marks),
        "surface_generation=0 surface_present=0 content_present=0"
    );
    marks.record(0, true);
    assert_eq!(
        surface_tokens(2, &marks),
        "surface_generation=2 surface_present=0 content_present=1"
    );
    marks.record(2, false);
    assert_eq!(
        surface_tokens(2, &marks),
        "surface_generation=2 surface_present=2 content_present=0"
    );
    marks.record(2, true);
    assert_eq!(
        surface_tokens(2, &marks),
        "surface_generation=2 surface_present=2 content_present=1"
    );
}

#[test]
fn host_export_credits_the_retained_window_even_if_a_swap_finishes_first() {
    let marks = SurfacePresent::new();
    // An in-flight post to the old target can finish after generation 2 was published.
    marks.record(0, true);
    assert_eq!(
        surface_tokens(2, &marks),
        "surface_generation=2 surface_present=0 content_present=1"
    );
    // One submission to the new target is enough. A late worker cannot regress it.
    marks.record(2, true);
    marks.record(1, true);
    assert_eq!(
        surface_tokens(2, &marks),
        "surface_generation=2 surface_present=2 content_present=1"
    );
}
