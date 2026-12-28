#![deny(unsafe_code)]

//! Lunet playback capabilities and media ingress. The Android JNI feature also
//! owns the local Linux guest, arcade sessions and Android surface lifecycle.

use std::{fmt, num::NonZeroU64};

#[cfg(any(test, feature = "android-jni"))]
mod arcade;
#[cfg(feature = "android-jni")]
#[allow(unsafe_code)] // Arcade JNI exports and worker-owned Android EGL/GLES calls.
mod android_arcade;
#[cfg(feature = "android-jni")]
#[allow(unsafe_code)] // NDK AAudio FFI for the Linux guest audio output.
mod android_aaudio;
#[cfg(feature = "android-jni")]
#[allow(unsafe_code)]
mod android_diagnostics;
#[cfg(feature = "android-jni")]
#[allow(unsafe_code)] // JNI exports and the Vulkan identity probe.
mod android_guest_session;
#[cfg(any(test, feature = "android-jni"))]
#[cfg_attr(not(feature = "android-jni"), allow(dead_code))]
mod android_icd_probe;
#[cfg(any(test, feature = "android-jni"))]
#[cfg_attr(not(feature = "android-jni"), allow(dead_code))]
mod android_turnip_probe;
#[cfg(any(test, feature = "android-jni"))]
#[cfg_attr(not(feature = "android-jni"), allow(dead_code))]
mod android_panvk_probe;
#[cfg(any(test, feature = "android-jni"))]
#[cfg_attr(not(feature = "android-jni"), allow(dead_code))]
mod vulkan_caps_collect;
#[cfg(all(target_os = "android", feature = "android-jni"))]
#[allow(unsafe_code)] // ICD dlopen + ash submit/readback confined to this module.
mod android_panvk_live_smoke;
#[cfg(feature = "android-jni")]
#[allow(unsafe_code)] // JNI export symbols; no raw pointer dereferences in this module.
mod android_jni;
#[cfg(feature = "android-jni")]
#[allow(unsafe_code)] // JNI export symbols for the unified play-session shell.
mod android_play_session;
#[cfg(feature = "android-jni")]
#[allow(unsafe_code)] // Bounded JNI/NDK Surface metadata calls with owned native references.
mod android_video_surface;
#[cfg(feature = "android-jni")]
#[allow(unsafe_code)]
// ANativeWindow CPU-readback present for the Wine cube probe; FFI confined to native.
mod android_wine_present;
#[cfg(any(test, feature = "android-jni"))]
mod bmp;
#[cfg(any(test, feature = "android-jni"))]
#[allow(unsafe_code)] // aarch64 NEON public intrinsics (vld4q_u8/vst4q_u8); scalar path stays safe.
mod overlay_blit;
#[cfg(feature = "android-jni")]
#[allow(unsafe_code)] // JNI export symbol for component management.
mod android_components;
#[cfg(feature = "android-jni")]
#[allow(unsafe_code)]
mod android_nearby_control;
#[cfg(feature = "android-jni")]
#[allow(unsafe_code)]
mod android_session;
mod audio_ingress;
#[cfg(any(test, feature = "android-jni"))]
mod components_api;
#[cfg(any(test, feature = "android-jni"))]
mod steam_proton;
#[cfg(any(test, feature = "android-jni"))]
#[cfg_attr(not(feature = "android-jni"), allow(dead_code))]
mod guest_components;
#[cfg(any(test, feature = "android-jni"))]
mod guest_display;
#[cfg(any(test, feature = "android-jni"))]
#[cfg_attr(not(feature = "android-jni"), allow(dead_code))]
mod guest_ca_certs;
#[cfg(any(test, feature = "android-jni"))]
#[cfg_attr(not(feature = "android-jni"), allow(dead_code))]
mod guest_dns;
#[cfg(any(test, feature = "android-jni"))]
#[cfg_attr(not(feature = "android-jni"), allow(dead_code))]
mod guest_evdev_shim;
#[cfg(any(test, feature = "android-jni"))]
#[cfg_attr(not(feature = "android-jni"), allow(dead_code))]
mod guest_gl;
#[cfg(any(test, feature = "android-jni"))]
mod android_input_route;
#[cfg(any(test, feature = "android-jni"))]
mod android_last_present;
#[cfg(any(test, feature = "android-jni"))]
mod component_trial;
#[cfg(any(test, feature = "android-jni"))]
mod session_recovery;
#[cfg(test)]
mod session_recovery_tests;
#[cfg(any(test, feature = "android-jni"))]
mod guest_bridge_elf;
#[cfg(any(test, feature = "android-jni"))]
mod guest_pointer;
#[cfg(any(test, feature = "android-jni"))]
mod guest_text;
#[cfg(any(test, feature = "android-jni"))]
mod x11_focus_keeper;
#[cfg(any(test, feature = "android-jni"))]
#[cfg_attr(not(feature = "android-jni"), allow(dead_code))]
mod memory_guard;
#[cfg(any(test, feature = "android-jni"))]
mod vkd3d_device_loss;
mod input;
#[cfg(any(test, feature = "android-jni"))]
#[cfg_attr(not(feature = "android-jni"), allow(dead_code))]
mod launch_status;
#[cfg(any(test, feature = "android-jni"))]
#[cfg_attr(not(feature = "android-jni"), allow(dead_code))]
mod linux_guest;
#[cfg(any(test, feature = "android-jni"))]
#[cfg_attr(not(feature = "android-jni"), allow(dead_code))]
mod local_app;
mod nearby;
#[cfg(any(test, feature = "android-jni"))]
// Host test builds exercise only parsing; the JNI shell consumes the rest.
#[cfg_attr(not(feature = "android-jni"), allow(dead_code))]
mod play_session;
#[cfg(any(test, feature = "android-jni"))]
mod playback_feedback;
#[cfg(any(test, feature = "android-jni"))]
mod playback_report;
mod video_ingress;
pub use audio_ingress::{LunetAudioFrame, LunetAudioIngress, LunetAudioIngressStats};
pub use input::{LunetInputSender, LunetInputTransport};
pub use nearby::{LunetNearbyGrant, LunetNearbyReceiver, default_stream_connector};
pub use video_ingress::{LunetVideoIngress, LunetVideoIngressStats};

use lunet_stream_protocol::SofaVideoCodec;
use lunet_stream_transport::{
    MediaFrameCadence, SofaLinkMediaRouteClass, SofaLinkMediaSubscriberId,
    SofaLinkMediaSubscription, SofaLinkVideoDecodeFormatCapability,
};

/// Form factor affects presentation and input choices, never session authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LunetDeviceClass {
    Phone,
    Tablet,
    Handheld,
    Television,
}

impl LunetDeviceClass {
    pub const ALL: [Self; 4] = [Self::Phone, Self::Tablet, Self::Handheld, Self::Television];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Phone => "phone",
            Self::Tablet => "tablet",
            Self::Handheld => "handheld",
            Self::Television => "television",
        }
    }
}

/// Exact playback dimensions and cadence, rather than independent maxima.
/// The selected color profile is validated separately by playback capabilities.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LunetPlaybackTarget {
    width: u32,
    height: u32,
    cadence: MediaFrameCadence,
}

impl LunetPlaybackTarget {
    pub fn new(
        width: u32,
        height: u32,
        cadence: MediaFrameCadence,
    ) -> Result<Self, LunetCapabilityError> {
        if width == 0 || height == 0 {
            return Err(LunetCapabilityError::EmptyDimensions);
        }
        Ok(Self {
            width,
            height,
            cadence,
        })
    }

    pub const fn width(self) -> u32 {
        self.width
    }

    pub const fn height(self) -> u32 {
        self.height
    }

    pub const fn cadence(self) -> MediaFrameCadence {
        self.cadence
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LunetDecoderProbeOutcome {
    /// A hardware decoder rendered the target's configured stream to the active Surface.
    /// Codec enumeration or successful decoder construction alone is insufficient.
    HardwareSurfaceReady,
    /// Actual software Surface rendering, for explicit emulator validation only.
    SoftwareSurfaceReady,
    /// A virtual Android device rendered the target; not physical-device evidence.
    EmulatorSurfaceReady,
    SoftwareOnly,
    Unavailable,
}

/// Probe facts belong to one target and the currently attached display/surface.
/// Re-probe after changing resolution, cadence, display, or surface configuration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LunetDecoderProbe {
    pub target: LunetPlaybackTarget,
    pub codec: SofaVideoCodec,
    pub outcome: LunetDecoderProbeOutcome,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LunetPlaybackCapabilities {
    receiver_modes: Option<lunet_stream_protocol::SofaReceiverVideoCapabilities>,
    active_profile: lunet_stream_protocol::SofaMediaProfile,
    device_class: LunetDeviceClass,
    target: LunetPlaybackTarget,
    video_codecs: Vec<SofaVideoCodec>,
    admission: LunetPlaybackAdmission,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LunetPlaybackAdmission {
    AwaitingFirstSurfaceFrame,
    HardwareSurfaceReady,
    SoftwareSurfaceReady,
    EmulatorSurfaceReady,
}

impl LunetPlaybackCapabilities {
    /// A configured, executing MediaCodec may subscribe to receive the first
    /// real host frame. This candidate is explicitly not rendered-frame proof.
    /// The platform must revoke the session on configure/decode/first-frame timeout.
    pub fn awaiting_first_surface_frame(
        device_class: LunetDeviceClass,
        target: LunetPlaybackTarget,
        codec: SofaVideoCodec,
    ) -> Self {
        Self {
            device_class,
            target,
            video_codecs: vec![codec],
            receiver_modes: None,
            active_profile: lunet_stream_protocol::SofaMediaProfile::default(),
            admission: LunetPlaybackAdmission::AwaitingFirstSurfaceFrame,
        }
    }

    pub const fn admission(&self) -> LunetPlaybackAdmission {
        self.admission
    }
    /// Emulator validation may exercise the real wire and decoder lifecycle with
    /// a rendered software codec. Production capability selection stays on
    /// `from_probes`; this never promotes software evidence to hardware evidence.
    pub fn from_software_surface_validation(
        device_class: LunetDeviceClass,
        probe: LunetDecoderProbe,
    ) -> Result<Self, LunetCapabilityError> {
        if probe.codec == SofaVideoCodec::Pyrowave
            || probe.outcome != LunetDecoderProbeOutcome::SoftwareSurfaceReady
        {
            return Err(LunetCapabilityError::NoHardwareSurfaceDecoder);
        }
        Ok(Self {
            device_class,
            target: probe.target,
            video_codecs: vec![probe.codec],
            receiver_modes: None,
            active_profile: lunet_stream_protocol::SofaMediaProfile::default(),
            admission: LunetPlaybackAdmission::SoftwareSurfaceReady,
        })
    }
    /// Keeps successful hardware/surface probes in caller preference order.
    ///
    /// An empty result must fail before invoking SOFA's subscription constructor,
    /// whose generic empty-list behavior supplies H.264. An Android device that
    /// failed its H.264 probe must never advertise that implicit fallback.
    pub fn from_probes(
        device_class: LunetDeviceClass,
        target: LunetPlaybackTarget,
        probes: impl IntoIterator<Item = LunetDecoderProbe>,
    ) -> Result<Self, LunetCapabilityError> {
        let mut video_codecs = Vec::new();
        for probe in probes {
            if probe.target == target
                && probe.codec != SofaVideoCodec::Pyrowave
                && probe.outcome == LunetDecoderProbeOutcome::HardwareSurfaceReady
                && !video_codecs.contains(&probe.codec)
            {
                video_codecs.push(probe.codec);
            }
        }
        if video_codecs.is_empty() {
            return Err(LunetCapabilityError::NoHardwareSurfaceDecoder);
        }
        Ok(Self {
            device_class,
            target,
            video_codecs,
            receiver_modes: None,
            active_profile: lunet_stream_protocol::SofaMediaProfile::default(),
            admission: LunetPlaybackAdmission::HardwareSurfaceReady,
        })
    }

    pub const fn device_class(&self) -> LunetDeviceClass {
        self.device_class
    }

    pub const fn target(&self) -> LunetPlaybackTarget {
        self.target
    }

    pub fn video_codecs(&self) -> &[SofaVideoCodec] {
        &self.video_codecs
    }

    pub fn with_receiver_modes(
        mut self,
        modes: lunet_stream_protocol::SofaReceiverVideoCapabilities,
        profile: lunet_stream_protocol::SofaMediaProfile,
    ) -> Result<Self, String> {
        modes.validate()?;
        self.receiver_modes = Some(modes);
        self.with_media_profile(profile)
    }

    /// The selected target's color contract is independent of optional integer
    /// mode inventory, which cannot represent a static grant's rational cadence.
    pub(crate) fn with_media_profile(
        mut self,
        profile: lunet_stream_protocol::SofaMediaProfile,
    ) -> Result<Self, String> {
        let &codec = self
            .video_codecs
            .first()
            .ok_or("A selected decoder is required for a color profile")?;
        self.active_profile = profile.validate_for_codec(codec)?;
        Ok(self)
    }

    pub fn supports_mode(&self, mode: lunet_stream_protocol::SofaVideoMode) -> bool {
        self.receiver_modes
            .as_ref()
            .is_some_and(|modes| modes.supports(mode))
    }

    pub const fn has_receiver_modes(&self) -> bool {
        self.receiver_modes.is_some()
    }

    /// The host checks the paired mTLS identity, subscriber ID and first codec.
    /// Send only the negotiated codec and omit the optional bearer token.
    ///
    /// Color capability follows the selected, validated media profile. A successful
    /// SDR probe does not prove HDR, ten-bit, or 4:4:4 playback. Target dimensions/cadence are
    /// local admission facts; the existing subscription wire does not carry them.
    pub fn subscription(
        &self,
        subscriber_id: SofaLinkMediaSubscriberId,
        route_class: SofaLinkMediaRouteClass,
        download_limit_bps: Option<NonZeroU64>,
    ) -> SofaLinkMediaSubscription {
        let mut subscription = SofaLinkMediaSubscription::with_route_class(
            self.video_codecs.iter().copied().take(1),
            route_class,
        )
        .with_decode_formats(if self.active_profile.is_hdr() {
            SofaLinkVideoDecodeFormatCapability {
                ten_bit: true,
                hdr: true,
                yuv444: false,
            }
        } else {
            SofaLinkVideoDecodeFormatCapability::none()
        })
        .with_download_limit_bps(download_limit_bps.map(NonZeroU64::get));
        subscription.subscriber_id = Some(subscriber_id);
        subscription
    }
}

/// Android MediaCodec MIME name for each wire codec.
pub const fn android_video_mime_type(codec: SofaVideoCodec) -> &'static str {
    match codec {
        SofaVideoCodec::H264 => "video/avc",
        SofaVideoCodec::H265 => "video/hevc",
        SofaVideoCodec::Av1 => "video/av01",
        // No Android MediaCodec is advertised for this private GPU bitstream.
        SofaVideoCodec::Pyrowave => "video/x-pyrowave",
    }
}

#[cfg(any(test, feature = "android-jni"))]
fn android_decoder_codec(mime: &str) -> Option<SofaVideoCodec> {
    [
        SofaVideoCodec::H264,
        SofaVideoCodec::H265,
        SofaVideoCodec::Av1,
    ]
    .into_iter()
    .find(|&codec| android_video_mime_type(codec) == mime)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LunetCapabilityError {
    EmptyDimensions,
    NoHardwareSurfaceDecoder,
}

impl fmt::Display for LunetCapabilityError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyDimensions => {
                formatter.write_str("Lunet playback dimensions must be nonzero")
            }
            Self::NoHardwareSurfaceDecoder => {
                formatter.write_str("no hardware Surface decoder passed the Lunet playback target")
            }
        }
    }
}

impl std::error::Error for LunetCapabilityError {}

#[cfg(test)]
mod playback_profile_tests {
    use super::*;
    use lunet_stream_protocol::{SofaMediaProfile, SofaVideoMode};

    #[test]
    fn android_admits_only_supported_decoder_mime_types() {
        assert_eq!(
            android_decoder_codec("video/avc"),
            Some(SofaVideoCodec::H264)
        );
        assert_eq!(
            android_decoder_codec("video/hevc"),
            Some(SofaVideoCodec::H265)
        );
        assert_eq!(
            android_decoder_codec("video/av01"),
            Some(SofaVideoCodec::Av1)
        );
        assert_eq!(android_decoder_codec("video/x-pyrowave"), None);
        assert_eq!(android_decoder_codec("video/AVC"), None);
    }

    #[test]
    fn target_only_profile_preserves_exact_cadence_without_mode_inventory() {
        for (numerator, denominator) in [(60_000, 1001), (10, 1), (30, 1)] {
            let target = LunetPlaybackTarget::new(
                1920,
                1080,
                MediaFrameCadence::new(numerator, denominator).unwrap(),
            )
            .unwrap();
            for (codec, profile) in [
                (SofaVideoCodec::H264, SofaMediaProfile::default()),
                (
                    SofaVideoCodec::H265,
                    SofaMediaProfile::hdr10_main10_bt2020_pq_full_420(),
                ),
            ] {
                let capabilities = LunetPlaybackCapabilities::awaiting_first_surface_frame(
                    LunetDeviceClass::Phone,
                    target,
                    codec,
                )
                .with_media_profile(profile)
                .unwrap();
                assert_eq!(capabilities.target(), target);
                assert_eq!(capabilities.active_profile, profile);
                assert!(!capabilities.has_receiver_modes());
                assert!(!capabilities.supports_mode(SofaVideoMode {
                    width: 1920,
                    height: 1080,
                    fps: 60,
                    codec: SofaVideoCodec::H265,
                    media_profile: profile,
                }));
                let subscription = capabilities.subscription(
                    SofaLinkMediaSubscriberId::new("exact-target").unwrap(),
                    SofaLinkMediaRouteClass::LocalLan,
                    NonZeroU64::new(10_000_000),
                );
                assert_eq!(subscription.video_codecs, [codec]);
                assert_eq!(subscription.decode_formats.unwrap().hdr, profile.is_hdr());
                assert_eq!(subscription.download_limit_bps, Some(10_000_000));
            }
        }
    }

    #[test]
    fn target_only_profile_rejects_wrong_codec_and_profile_version() {
        let target =
            LunetPlaybackTarget::new(1920, 1080, MediaFrameCadence::new(60_000, 1001).unwrap())
                .unwrap();
        let capabilities = LunetPlaybackCapabilities::awaiting_first_surface_frame(
            LunetDeviceClass::Phone,
            target,
            SofaVideoCodec::H264,
        );
        assert!(
            capabilities
                .clone()
                .with_media_profile(SofaMediaProfile::hdr10_main10_bt2020_pq_full_420())
                .is_err()
        );
        assert!(
            capabilities
                .with_media_profile(SofaMediaProfile {
                    version: 2,
                    ..SofaMediaProfile::default()
                })
                .is_err()
        );
    }
}
