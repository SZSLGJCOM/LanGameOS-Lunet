use std::num::NonZeroU64;

use lunet_core::{
    LunetCapabilityError, LunetDecoderProbe, LunetDecoderProbeOutcome, LunetDeviceClass,
    LunetPlaybackCapabilities, LunetPlaybackTarget, android_video_mime_type,
};
use lunet_stream_protocol::SofaVideoCodec;
use lunet_stream_transport::{
    MediaFrameCadence, SofaLinkMediaRouteClass, SofaLinkMediaSubscriberId,
    SofaLinkVideoDecodeFormatCapability,
};

fn target() -> LunetPlaybackTarget {
    LunetPlaybackTarget::new(1920, 1080, MediaFrameCadence::new(60, 1).unwrap()).unwrap()
}

fn ready(codec: SofaVideoCodec) -> LunetDecoderProbe {
    LunetDecoderProbe {
        target: target(),
        codec,
        outcome: LunetDecoderProbeOutcome::HardwareSurfaceReady,
    }
}

#[test]
fn every_device_class_uses_the_same_sofa_subscription() {
    for device_class in LunetDeviceClass::ALL {
        let capabilities = LunetPlaybackCapabilities::from_probes(
            device_class,
            target(),
            [ready(SofaVideoCodec::H264)],
        )
        .unwrap();
        assert_eq!(capabilities.device_class(), device_class);
        assert_eq!(capabilities.target(), target());
        let subscription = capabilities.subscription(
            SofaLinkMediaSubscriberId::new("lunet-fixture").unwrap(),
            SofaLinkMediaRouteClass::LocalLan,
            NonZeroU64::new(25_000_000),
        );
        assert_eq!(subscription.video_codecs, [SofaVideoCodec::H264]);
        assert_eq!(subscription.route_class, SofaLinkMediaRouteClass::LocalLan);
        assert_eq!(subscription.download_limit_bps, Some(25_000_000));
        assert_eq!(
            subscription.subscriber_id.unwrap().as_str(),
            "lunet-fixture"
        );
        assert!(subscription.authorization_token.is_none());
        assert_eq!(
            subscription.decode_formats,
            Some(SofaLinkVideoDecodeFormatCapability::none())
        );
    }
}

#[test]
fn no_probe_never_invents_a_working_h264_decoder() {
    assert_eq!(
        LunetPlaybackCapabilities::from_probes(LunetDeviceClass::Phone, target(), []),
        Err(LunetCapabilityError::NoHardwareSurfaceDecoder)
    );
}

#[test]
fn private_gpu_codec_cannot_be_advertised_as_android_mediacodec() {
    assert_eq!(
        LunetPlaybackCapabilities::from_probes(
            LunetDeviceClass::Phone,
            target(),
            [ready(SofaVideoCodec::Pyrowave)]
        ),
        Err(LunetCapabilityError::NoHardwareSurfaceDecoder)
    );
    let capabilities = LunetPlaybackCapabilities::from_probes(
        LunetDeviceClass::Phone,
        target(),
        [ready(SofaVideoCodec::Pyrowave), ready(SofaVideoCodec::H264)],
    )
    .unwrap();
    assert_eq!(capabilities.video_codecs(), &[SofaVideoCodec::H264]);
}

#[test]
fn software_and_failed_surface_probes_are_not_advertised() {
    for outcome in [
        LunetDecoderProbeOutcome::SoftwareOnly,
        LunetDecoderProbeOutcome::SoftwareSurfaceReady,
        LunetDecoderProbeOutcome::Unavailable,
    ] {
        assert_eq!(
            LunetPlaybackCapabilities::from_probes(
                LunetDeviceClass::Tablet,
                target(),
                [LunetDecoderProbe {
                    outcome,
                    ..ready(SofaVideoCodec::H264)
                }]
            ),
            Err(LunetCapabilityError::NoHardwareSurfaceDecoder)
        );
    }
}

#[test]
fn explicit_emulator_validation_preserves_software_surface_evidence() {
    let probe = LunetDecoderProbe {
        target: target(),
        codec: SofaVideoCodec::H264,
        outcome: LunetDecoderProbeOutcome::SoftwareSurfaceReady,
    };
    assert!(
        LunetPlaybackCapabilities::from_software_surface_validation(LunetDeviceClass::Phone, probe)
            .is_ok()
    );
    assert!(
        LunetPlaybackCapabilities::from_software_surface_validation(
            LunetDeviceClass::Phone,
            LunetDecoderProbe {
                outcome: LunetDecoderProbeOutcome::SoftwareOnly,
                ..probe
            }
        )
        .is_err()
    );
}

#[test]
fn successful_probe_does_not_authorize_another_resolution_or_cadence() {
    let cadence = MediaFrameCadence::new(60_000, 1001).unwrap();
    for different in [
        LunetPlaybackTarget::new(3840, 2160, target().cadence()).unwrap(),
        LunetPlaybackTarget::new(1920, 1080, cadence).unwrap(),
    ] {
        assert_eq!(
            LunetPlaybackCapabilities::from_probes(
                LunetDeviceClass::Television,
                different,
                [ready(SofaVideoCodec::H264)]
            ),
            Err(LunetCapabilityError::NoHardwareSurfaceDecoder)
        );
    }
}

#[test]
fn equivalent_exact_cadences_share_the_existing_sofa_normalization() {
    let same =
        LunetPlaybackTarget::new(1920, 1080, MediaFrameCadence::new(120, 2).unwrap()).unwrap();
    assert_eq!(same, target());
}

#[test]
fn codec_preference_order_is_preserved_without_duplicates_or_fallback() {
    let capabilities = LunetPlaybackCapabilities::from_probes(
        LunetDeviceClass::Handheld,
        target(),
        [
            ready(SofaVideoCodec::H265),
            ready(SofaVideoCodec::Av1),
            ready(SofaVideoCodec::H265),
        ],
    )
    .unwrap();
    assert_eq!(
        capabilities.video_codecs(),
        [SofaVideoCodec::H265, SofaVideoCodec::Av1]
    );
    let subscription = capabilities.subscription(
        SofaLinkMediaSubscriberId::new("lunet-fixture").unwrap(),
        SofaLinkMediaRouteClass::Standard,
        None,
    );
    assert_eq!(subscription.download_limit_bps, None);
    assert!(!subscription.video_codecs.contains(&SofaVideoCodec::H264));
    assert_eq!(subscription.video_codecs, [SofaVideoCodec::H265]);
    assert!(subscription.authorization_token.is_none());
}

#[test]
fn empty_dimensions_cannot_be_used_as_a_probe_target() {
    for (width, height) in [(0, 1080), (1920, 0)] {
        assert_eq!(
            LunetPlaybackTarget::new(width, height, target().cadence()),
            Err(LunetCapabilityError::EmptyDimensions)
        );
    }
}

#[test]
fn android_mime_mapping_uses_the_shared_sofa_codec_set() {
    assert_eq!(android_video_mime_type(SofaVideoCodec::H264), "video/avc");
    assert_eq!(android_video_mime_type(SofaVideoCodec::H265), "video/hevc");
    assert_eq!(android_video_mime_type(SofaVideoCodec::Av1), "video/av01");
}
