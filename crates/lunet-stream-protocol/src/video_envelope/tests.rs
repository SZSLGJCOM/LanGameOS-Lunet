use super::*;

fn frame() -> SofaVideoFrame {
    SofaVideoFrame {
        configuration_generation: 1,
        codec: SofaVideoCodec::H265,
        media_profile: SofaMediaProfile::sdr8_bt709_limited_420(),
        hdr_static_metadata: None,
        width: 1920,
        height: 1080,
        timestamp_us: 99,
        duration_us: 16_666,
        key_frame: true,
        source_discontinuity: false,
        cached_frame: false,
        host_frame_path: SofaHostFramePath::DirectCaptureZeroCopy,
        decoder_config: vec![1, 2, 3],
        payload: vec![4, 5, 6, 7],
    }
}

#[test]
fn video_frame_round_trips_with_decoder_config() {
    let frame = frame();
    assert_eq!(
        decode_video_frame(&encode_video_frame(&frame).unwrap()).unwrap(),
        frame
    );
}

#[test]
fn video_layout_preserves_codec_input_and_old_empty_layout_bytes() {
    let mut frame = frame();
    frame.width = 512;
    frame.height = 768;
    let regions = [
        SofaVideoScreenRegion {
            x: 0,
            y: 0,
            width: 512,
            height: 384,
        },
        SofaVideoScreenRegion {
            x: 0,
            y: 384,
            width: 512,
            height: 384,
        },
    ];
    let empty = encode_video_frame(&frame).unwrap();
    assert_eq!(
        empty,
        encode_video_frame_with_layout(&frame, None, &[]).unwrap()
    );
    assert!(video_frame_screen_regions(&empty).unwrap().is_empty());
    let encoded = encode_video_frame_with_layout(&frame, None, &regions).unwrap();
    assert_eq!(video_frame_screen_regions(&encoded).unwrap(), regions);
    assert_eq!(decode_video_frame(&encoded).unwrap(), frame);
    let borrowed = borrow_video_frame_access_unit(&encoded).unwrap();
    assert_eq!(borrowed.decoder_config, frame.decoder_config);
    assert_eq!(borrowed.payload, frame.payload);
    assert!(
        video_frame_header_hint(&encoded)
            .unwrap()
            .configured_key_frame
    );
    frame.decoder_config.clear();
    assert!(
        !video_frame_header_hint(&encode_video_frame_with_layout(&frame, None, &regions).unwrap())
            .unwrap()
            .configured_key_frame
    );
}

#[test]
fn video_layout_rejects_overlap_overflow_truncation_and_noncanonical_flags() {
    let frame = frame();
    let region = SofaVideoScreenRegion {
        x: 0,
        y: 0,
        width: 960,
        height: 540,
    };
    assert!(encode_video_frame_with_layout(&frame, None, &[region, region]).is_err());
    assert!(
        encode_video_frame_with_layout(
            &frame,
            None,
            &[SofaVideoScreenRegion {
                x: u32::MAX,
                ..region
            }]
        )
        .is_err()
    );
    let encoded = encode_video_frame_with_layout(&frame, None, &[region]).unwrap();
    for length in HEADER_BYTES..HEADER_BYTES + 16 {
        assert!(video_frame_screen_regions(&encoded[..length]).is_err());
    }
    let mut malformed = encoded.clone();
    malformed[14] = 9;
    assert!(decode_video_frame(&malformed).is_err());
    malformed = encoded.clone();
    malformed[9] &= !SCREEN_REGIONS_FLAG;
    assert!(decode_video_frame(&malformed).is_err());
    malformed = encoded;
    malformed[15] = 1;
    assert!(borrow_video_frame_access_unit(&malformed).is_err());
}

#[test]
fn video_configuration_generation_is_nonzero_and_preserved_exactly() {
    let mut video = frame();
    video.configuration_generation = u64::MAX;
    assert_eq!(
        decode_video_frame(&encode_video_frame(&video).unwrap()).unwrap(),
        video
    );
    video.configuration_generation = 0;
    assert!(encode_video_frame(&video).is_err());
    let mut encoded = encode_video_frame(&frame()).unwrap();
    encoded[64..72].fill(0);
    assert!(decode_video_frame(&encoded).is_err());
}

#[test]
fn legacy_integer_fps_projection_is_stable_across_exact_cadence_durations() {
    for duration_us in [16_666, 16_667, 16_683, 16_684] {
        assert_eq!(target_fps_from_frame_duration_us(duration_us), 60);
    }
    for duration_us in [11_111, 11_112] {
        assert_eq!(target_fps_from_frame_duration_us(duration_us), 90);
    }
    for duration_us in [8_333, 8_334] {
        assert_eq!(target_fps_from_frame_duration_us(duration_us), 120);
    }
}

#[test]
fn host_frame_path_evidence_distinguishes_direct_capture_from_gpu_work() {
    for (path, cached_frame, strict_zero_copy) in [
        (SofaHostFramePath::DirectCaptureZeroCopy, false, true),
        (
            SofaHostFramePath::EmbeddedEmulatorGpuDerivedSurface,
            true,
            false,
        ),
        (SofaHostFramePath::GpuResidentCacheCopy, true, false),
        (SofaHostFramePath::GpuNativeScaling, false, false),
        (SofaHostFramePath::GpuNativeScalingWithCache, true, false),
        (SofaHostFramePath::GpuColorConversion, false, false),
        (SofaHostFramePath::GpuColorConversionWithCache, true, false),
        (SofaHostFramePath::GpuCodecConversion, true, false),
        (SofaHostFramePath::SystemMemoryConversion, false, false),
    ] {
        let mut candidate = frame();
        candidate.host_frame_path = path;
        candidate.cached_frame = cached_frame;
        assert_eq!(path.strict_zero_copy(), strict_zero_copy);
        assert_eq!(
            decode_video_frame(&encode_video_frame(&candidate).unwrap()).unwrap(),
            candidate
        );
    }

    let mut false_direct_claim = frame();
    false_direct_claim.cached_frame = true;
    assert!(encode_video_frame(&false_direct_claim).is_err());
}

#[test]
fn pyrowave_full_range_profiles_preserve_wire_identity_and_gpu_conversion() {
    for (profile, id) in [
        (SofaMediaProfile::sdr8_bt709_full_420(), 5),
        (SofaMediaProfile::sdr8_bt709_full_444(), 6),
    ] {
        let mut candidate = frame();
        candidate.codec = SofaVideoCodec::Pyrowave;
        candidate.media_profile = profile;
        candidate.host_frame_path = SofaHostFramePath::GpuCodecConversion;
        let wire = encode_video_frame(&candidate).unwrap();
        assert_eq!(wire[8], 4);
        assert_eq!(wire[12], id);
        assert_eq!(decode_video_frame(&wire).unwrap(), candidate);
        candidate.media_profile = SofaMediaProfile::sdr8_bt709_limited_420();
        assert!(encode_video_frame(&candidate).is_err());
    }
}

#[test]
fn h265_sdr_yuv444_uses_its_permanent_profile_id() {
    let mut yuv444 = frame();
    yuv444.media_profile = SofaMediaProfile::sdr8_bt709_limited_444();
    let encoded = encode_video_frame(&yuv444).unwrap();
    assert_eq!(encoded[12], 3);
    assert_eq!(decode_video_frame(&encoded).unwrap(), yuv444);

    let mut wrong_codec = yuv444;
    wrong_codec.codec = SofaVideoCodec::Av1;
    assert!(encode_video_frame(&wrong_codec).is_err());
}

#[test]
fn unknown_profile_ids_fail_closed_without_downgrade() {
    let mut encoded = encode_video_frame(&frame()).unwrap();
    encoded[12] = 4;
    assert!(decode_video_frame(&encoded).is_err());
}

#[test]
fn header_hint_rejects_every_malformed_semantic_header_without_copying_payload() {
    let encoded = encode_video_frame(&frame()).unwrap();
    let mut malformed = Vec::new();

    let mut invalid_codec = encoded.clone();
    invalid_codec[8] = u8::MAX;
    malformed.push(("codec", invalid_codec));

    let mut invalid_profile_version = encoded.clone();
    invalid_profile_version[10..12].copy_from_slice(&u16::MAX.to_be_bytes());
    malformed.push(("profile version", invalid_profile_version));

    let mut invalid_profile_kind = encoded.clone();
    invalid_profile_kind[12] = u8::MAX;
    malformed.push(("profile kind", invalid_profile_kind));

    let mut incompatible_codec_profile = encoded.clone();
    incompatible_codec_profile[8] = codec_id(SofaVideoCodec::H264);
    incompatible_codec_profile[12] = profile_kind_id(SofaMediaProfileKind::Sdr8Bt709Limited444);
    malformed.push(("codec/profile compatibility", incompatible_codec_profile));

    let mut invalid_host_path = encoded.clone();
    invalid_host_path[13] = u8::MAX;
    malformed.push(("host frame path", invalid_host_path));

    let mut invalid_cached_path = encoded.clone();
    invalid_cached_path[9] |= CACHED_FRAME_FLAG;
    invalid_cached_path[13] = host_frame_path_id(SofaHostFramePath::DirectCaptureZeroCopy);
    malformed.push(("cached frame path", invalid_cached_path));

    let mut sdr_with_hdr_metadata = encoded.clone();
    sdr_with_hdr_metadata[48..50].copy_from_slice(&1_u16.to_be_bytes());
    malformed.push(("SDR HDR metadata", sdr_with_hdr_metadata));

    let mut hdr_without_metadata = encoded.clone();
    hdr_without_metadata[12] = profile_kind_id(SofaMediaProfileKind::Hdr10Main10Bt2020PqFull420);
    malformed.push(("missing HDR metadata", hdr_without_metadata));

    let mut hdr_with_incomplete_metadata = encoded;
    hdr_with_incomplete_metadata[12] =
        profile_kind_id(SofaMediaProfileKind::Hdr10Main10Bt2020PqFull420);
    hdr_with_incomplete_metadata[48..50].copy_from_slice(&1_u16.to_be_bytes());
    malformed.push(("incomplete HDR metadata", hdr_with_incomplete_metadata));

    for (case, malformed) in malformed {
        assert_eq!(
            video_frame_header_hint(&malformed),
            None,
            "{case} must not produce an ingress keyframe hint"
        );
        assert!(
            decode_video_frame(&malformed).is_err(),
            "{case} must share the full decoder validation boundary"
        );
    }
}

#[test]
fn malformed_lengths_flags_and_empty_payload_fail_closed() {
    let mut encoded = encode_video_frame(&frame()).unwrap();
    encoded[9] = 0x80;
    assert!(decode_video_frame(&encoded).is_err());

    let mut encoded = encode_video_frame(&frame()).unwrap();
    encoded.pop();
    assert!(decode_video_frame(&encoded).is_err());

    let mut invalid = frame();
    invalid.payload.clear();
    assert!(encode_video_frame(&invalid).is_err());
}

#[test]
fn old_wire_and_profile_metadata_mismatches_fail_closed() {
    for magic in [b"LGOSVID2", b"LGOSVID3", b"LGOSVID4"] {
        let mut old = encode_video_frame(&frame()).unwrap();
        old[..8].copy_from_slice(magic);
        assert!(decode_video_frame(&old).is_err());
    }

    let mut hdr = frame();
    hdr.media_profile = SofaMediaProfile::hdr10_main10_bt2020_pq_full_420();
    assert!(encode_video_frame(&hdr).is_err());

    hdr.hdr_static_metadata = Some(SofaHdrStaticMetadata {
        max_content_light_level: 1_000,
        max_frame_average_light_level: 400,
        max_display_mastering_luminance: 1_000,
        min_display_mastering_luminance: 50,
    });
    assert_eq!(
        decode_video_frame(&encode_video_frame(&hdr).unwrap()).unwrap(),
        hdr
    );
}

#[test]
fn reference_recovery_marker_preserves_video_and_rejects_unusable_contracts() {
    let mut candidate = frame();
    candidate.key_frame = false;
    candidate.decoder_config.clear();
    let encoded = encode_video_frame_with_reference(&candidate, Some(42)).unwrap();
    let hint = video_frame_header_hint(&encoded).unwrap();
    assert_eq!(hint.reference_frame_id, Some(42));
    assert_eq!(hint.timestamp_us, candidate.timestamp_us);
    assert_eq!(decode_video_frame(&encoded).unwrap(), candidate);
    assert!(encode_video_frame_with_reference(&candidate, Some(0)).is_err());
    candidate.key_frame = true;
    assert!(encode_video_frame_with_reference(&candidate, Some(42)).is_err());
    candidate.key_frame = false;
    candidate.codec = SofaVideoCodec::Av1;
    assert!(encode_video_frame_with_reference(&candidate, Some(42)).is_err());
    let mut malformed = encoded;
    malformed[9] |= KEY_FRAME_FLAG;
    assert!(video_frame_header_hint(&malformed).is_none());
}

#[test]
fn source_discontinuity_wire_flag_admits_a_configured_random_access_boundary() {
    let original = frame();
    let mut encoded = encode_video_frame(&original).unwrap();
    encoded[9] |= 0x04;

    let decoded = decode_video_frame(&encoded)
        .expect("LGOSVID5 source-discontinuity flag must admit a configured key-frame boundary");
    assert!(decoded.source_discontinuity);
    assert_eq!(decoded.timestamp_us, original.timestamp_us);
    assert_eq!(decoded.decoder_config, original.decoder_config);
    assert_eq!(decoded.payload, original.payload);
    let hint = video_frame_header_hint(&encoded)
        .expect("the ingress hint must use the same source-discontinuity validation boundary");
    assert!(hint.configured_key_frame);
    assert!(hint.source_discontinuity);
    assert_eq!(hint.reference_frame_id, None);
}

#[test]
fn source_discontinuity_preserves_the_video_envelope_golden_and_media_identity() {
    let mut candidate = frame();
    let mut golden = vec![
        76, 71, 79, 83, 86, 73, 68, 53, // LGOSVID5
        2, 1, 0, 1, 1, 1, 0, 0, // H.265, key frame, profile and host path
        0, 0, 7, 128, 0, 0, 4, 56, // 1920 x 1080
        0, 0, 0, 0, 0, 0, 0, 99, // original source PTS
        0, 0, 0, 0, 0, 0, 65, 26, // 16666 us duration
        0, 0, 0, 3, 0, 0, 0, 4, // configuration and payload lengths
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // no HDR metadata
        0, 0, 0, 0, // no reference recovery
        0, 0, 0, 0, 0, 0, 0, 1, // unchanged configuration generation
        1, 2, 3, 4, 5, 6, 7, // configuration and access unit
    ];
    assert_eq!(encode_video_frame(&candidate).unwrap(), golden);
    assert!(
        !video_frame_header_hint(&golden)
            .unwrap()
            .source_discontinuity
    );
    assert!(!decode_video_frame(&golden).unwrap().source_discontinuity);

    candidate.source_discontinuity = true;
    golden[9] = 0x05;
    assert_eq!(encode_video_frame(&candidate).unwrap(), golden);
    assert_eq!(decode_video_frame(&golden).unwrap(), candidate);
}

#[test]
fn source_discontinuity_requires_configuration_key_frame_and_no_reference_recovery() {
    let mut no_config = frame();
    no_config.decoder_config.clear();
    let mut non_key = frame();
    non_key.key_frame = false;
    for mut invalid in [no_config, non_key] {
        let mut malformed = encode_video_frame(&invalid).unwrap();
        malformed[9] |= SOURCE_DISCONTINUITY_FLAG;
        assert!(decode_video_frame(&malformed).is_err());
        assert!(video_frame_header_hint(&malformed).is_none());
        assert!(borrow_video_frame_access_unit(&malformed).is_err());
        invalid.source_discontinuity = true;
        assert!(encode_video_frame(&invalid).is_err());
    }

    let mut candidate = frame();
    candidate.source_discontinuity = true;
    assert!(encode_video_frame_with_reference(&candidate, Some(42)).is_err());
    let mut malformed = encode_video_frame(&candidate).unwrap();
    malformed[60..64].copy_from_slice(&42_u32.to_be_bytes());
    assert!(decode_video_frame(&malformed).is_err());
    assert!(video_frame_header_hint(&malformed).is_none());
    assert!(borrow_video_frame_access_unit(&malformed).is_err());

    candidate.payload.clear();
    assert!(encode_video_frame(&candidate).is_err());
}

#[test]
fn source_discontinuity_allows_new_access_units_using_cached_source_pixels() {
    let mut candidate = frame();
    candidate.source_discontinuity = true;
    candidate.cached_frame = true;
    candidate.host_frame_path = SofaHostFramePath::GpuResidentCacheCopy;
    let encoded = encode_video_frame(&candidate).unwrap();
    assert_eq!(encoded[9], 0x07);
    assert_eq!(decode_video_frame(&encoded).unwrap(), candidate);
    assert!(
        video_frame_header_hint(&encoded)
            .unwrap()
            .source_discontinuity
    );
}

#[test]
fn source_discontinuity_does_not_admit_unknown_flags_or_reserved_header_bytes() {
    let mut candidate = frame();
    candidate.source_discontinuity = true;
    let encoded = encode_video_frame(&candidate).unwrap();
    for unknown_flag in [0x08, 0x10, 0x20, 0x40, 0x80] {
        let mut malformed = encoded.clone();
        malformed[9] |= unknown_flag;
        assert!(decode_video_frame(&malformed).is_err());
        assert!(video_frame_header_hint(&malformed).is_none());
        assert!(borrow_video_frame_access_unit(&malformed).is_err());
    }
    for reserved in [14, 15] {
        let mut malformed = encoded.clone();
        malformed[reserved] = 1;
        assert!(decode_video_frame(&malformed).is_err());
        assert!(video_frame_header_hint(&malformed).is_none());
        assert!(borrow_video_frame_access_unit(&malformed).is_err());
    }
}

#[test]
fn borrowed_video_access_unit_preserves_slices_without_payload_copies() {
    for source_discontinuity in [false, true] {
        let mut candidate = frame();
        candidate.source_discontinuity = source_discontinuity;
        let encoded = encode_video_frame(&candidate).unwrap();
        let borrowed = borrow_video_frame_access_unit(&encoded).unwrap();
        assert_eq!(borrowed.codec, candidate.codec);
        assert_eq!(borrowed.key_frame, candidate.key_frame);
        assert_eq!(borrowed.source_discontinuity, source_discontinuity);
        assert_eq!(borrowed.decoder_config, candidate.decoder_config);
        assert_eq!(borrowed.payload, candidate.payload);
        assert!(std::ptr::eq(
            borrowed.decoder_config.as_ptr(),
            encoded[HEADER_BYTES..].as_ptr()
        ));
        assert!(std::ptr::eq(
            borrowed.payload.as_ptr(),
            encoded[HEADER_BYTES + candidate.decoder_config.len()..].as_ptr()
        ));
    }
}

#[test]
fn borrowed_video_access_unit_rejects_every_inconsistent_length() {
    let encoded = encode_video_frame(&frame()).unwrap();
    let mut oversized_config = encoded.clone();
    oversized_config[40..44].copy_from_slice(&u32::MAX.to_be_bytes());
    let mut oversized_payload = encoded.clone();
    oversized_payload[44..48].copy_from_slice(&u32::MAX.to_be_bytes());
    let mut empty_payload = encoded.clone();
    empty_payload[44..48].fill(0);
    let mut truncated_payload = encoded.clone();
    truncated_payload.pop();
    let mut trailing_bytes = encoded;
    trailing_bytes.push(0);
    for malformed in [
        oversized_config,
        oversized_payload,
        empty_payload,
        truncated_payload,
        trailing_bytes,
        vec![0; HEADER_BYTES - 1],
    ] {
        assert!(borrow_video_frame_access_unit(&malformed).is_err());
        assert!(decode_video_frame(&malformed).is_err());
        assert!(video_frame_header_hint(&malformed).is_none());
    }
}
