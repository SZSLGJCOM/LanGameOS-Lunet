use super::*;

fn active() -> NearbyActiveSession {
    NearbyActiveSession {
        activity_id: "activity".to_owned(),
        video_session_id: u64::MAX.to_string(),
        audio_session_id: (u64::MAX - 1).to_string(),
        codec: SofaVideoCodec::H265,
        media_profile: SofaMediaProfile::default(),
        width: 1920,
        height: 1080,
        fps: 120,
        bitrate_bps: 80_000_000,
        audio_enabled: true,
        allow_gamepad_input: true,
        allow_keyboard_mouse_input: false,
        adjustment_reason: None,
    }
}

fn request() -> NearbyPlaybackRequest {
    NearbyPlaybackRequest {
        steam_app_id: None,
        prefer_quality: false,
        max_width: 3840,
        max_height: 2160,
        max_fps: 120,
        max_bitrate_bps: 100_000_000,
        codecs: vec![SofaVideoCodec::H264, SofaVideoCodec::H265],
        video_capabilities: crate::SofaReceiverVideoCapabilities {
            modes: vec![active().video_mode()],
            hdr_display: false,
        },
    }
}

#[test]
fn request_and_decoder_modes_share_the_same_frame_rate_limits() {
    for (fps, valid) in [(14, false), (15, true), (360, true), (361, false)] {
        let mut playback = request();
        playback.video_capabilities.modes[0].fps = 15;
        playback.max_fps = fps;
        assert_eq!(playback.validate().is_ok(), valid, "request at {fps} FPS");
        let mut mode = active().video_mode();
        mode.fps = fps;
        assert_eq!(mode.validate().is_ok(), valid, "mode at {fps} FPS");
    }
}

#[test]
fn steam_is_a_one_shot_nonzero_typed_id() {
    let mut value = serde_json::to_value(request()).unwrap();
    assert!(value.get("steamAppId").is_none());
    for bad in [serde_json::json!(0), serde_json::json!(-1), serde_json::json!("570"), serde_json::json!(4294967296u64)] {
        value["steamAppId"] = bad;
        assert!(serde_json::from_value::<NearbyPlaybackRequest>(value.clone()).is_err());
    }
    value["steamAppId"] = serde_json::json!(570);
    let request: NearbyPlaybackRequest = serde_json::from_value(value).unwrap();
    assert_eq!(request.steam_app_id.unwrap().get(), 570);
}

#[test]
fn negotiation_preserves_actual_shared_stream_and_exact_session_identifiers() {
    let profile = active().negotiate(&request()).unwrap();
    assert_eq!(
        (profile.width, profile.height, profile.fps),
        (1920, 1080, 120)
    );
    let json = serde_json::to_value(profile).unwrap();
    assert_eq!(
        json["videoSessionId"].as_str(),
        Some("18446744073709551615")
    );
}

#[test]
fn incompatible_codec_resolution_and_cadence_fail_before_media_connect() {
    for bad in [
        NearbyPlaybackRequest {
            max_width: 1280,
            ..request()
        },
        NearbyPlaybackRequest {
            max_fps: 60,
            ..request()
        },
        NearbyPlaybackRequest {
            codecs: vec![SofaVideoCodec::H264],
            ..request()
        },
    ] {
        assert!(active().negotiate(&bad).is_err());
    }
}

#[test]
fn receive_limit_does_not_claim_host_has_already_changed_its_bitrate() {
    let profile = active()
        .negotiate(&NearbyPlaybackRequest {
            max_bitrate_bps: 20_000_000,
            ..request()
        })
        .unwrap();
    assert_eq!(profile.bitrate_bps, 80_000_000);
    assert!(profile.adjustment_reason.is_some());
}
