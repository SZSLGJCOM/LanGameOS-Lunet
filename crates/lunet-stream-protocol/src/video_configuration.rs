//! Receiver-proven mode combinations and the shared encoder's configuration authority.
use serde::{Deserialize, Serialize};

use crate::{SofaMediaProfile, SofaVideoCodec};

// Eight codec/profile families need up to 66 active-profile modes plus
// 7 * 12 common recovery modes on an ultrawide display (150 total).
pub const MAX_RECEIVER_VIDEO_MODES: usize = 160;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SofaVideoMode {
    pub width: u32,
    pub height: u32,
    pub fps: u16,
    pub codec: SofaVideoCodec,
    pub media_profile: SofaMediaProfile,
}

impl SofaVideoMode {
    pub const MIN_FPS: u16 = 15;
    pub const MAX_FPS: u16 = 360;

    pub fn validate(self) -> Result<Self, String> {
        if self.width == 0
            || self.width > 3840
            || self.height == 0
            || self.height > 2160
            || !self.width.is_multiple_of(2)
            || !self.height.is_multiple_of(2)
            || !(Self::MIN_FPS..=Self::MAX_FPS).contains(&self.fps)
        {
            return Err("Invalid receiver video mode dimensions or cadence".to_owned());
        }
        self.media_profile.validate_for_codec(self.codec)?;
        Ok(self)
    }

    pub const fn pixel_rate(self) -> u64 {
        self.width as u64 * self.height as u64 * self.fps as u64
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SofaReceiverVideoCapabilities {
    /// Exact decoder size/rate/profile combinations, never Cartesian maxima.
    pub modes: Vec<SofaVideoMode>,
    pub hdr_display: bool,
}

impl SofaReceiverVideoCapabilities {
    pub fn validate(&self) -> Result<(), String> {
        if self.modes.is_empty() || self.modes.len() > MAX_RECEIVER_VIDEO_MODES {
            return Err(format!(
                "Receiver must publish between 1 and {MAX_RECEIVER_VIDEO_MODES} video modes"
            ));
        }
        for mode in &self.modes {
            mode.validate()?;
            if mode.media_profile.is_hdr() && !self.hdr_display {
                return Err("HDR decoding requires an HDR display".to_owned());
            }
        }
        Ok(())
    }

    pub fn supports(&self, mode: SofaVideoMode) -> bool {
        (!mode.media_profile.is_hdr() || self.hdr_display) && self.modes.contains(&mode)
    }
}

/// Retain the current shared mode when possible. Joining a viewer must not
/// upgrade or oscillate the encoder used by every already admitted viewer.
pub fn select_shared_video_mode(
    current: SofaVideoMode,
    host_modes: &[SofaVideoMode],
    receivers: &[SofaReceiverVideoCapabilities],
) -> Result<SofaVideoMode, String> {
    current.validate()?;
    for receiver in receivers {
        receiver.validate()?;
    }
    let common = |mode: &SofaVideoMode| {
        mode.validate().is_ok() && receivers.iter().all(|receiver| receiver.supports(*mode))
    };
    if host_modes.contains(&current) && common(&current) {
        return Ok(current);
    }
    host_modes
        .iter()
        .copied()
        .filter(common)
        .max_by_key(|mode| {
            (
                mode.media_profile == current.media_profile,
                mode.width as u64 * mode.height as u64,
                mode.fps,
                mode.codec == current.codec,
            )
        })
        .ok_or_else(|| "接收端之间没有共同可用的视频档位".to_owned())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SofaVideoRecoveryReason {
    NetworkCongestion,
    EncoderTimeout,
    DecoderOverload,
    DecoderDriverFailure,
    PresenterFailure,
}

/// Congestion remains on the live bitrate/FEC path. Encoding/decoding pressure
/// selects a strictly cheaper common mode; driver errors first avoid the failed
/// codec/profile family. The caller still has to prove and commit the new encoder.
pub fn recovery_video_mode(
    current: SofaVideoMode,
    host_modes: &[SofaVideoMode],
    receivers: &[SofaReceiverVideoCapabilities],
    reason: SofaVideoRecoveryReason,
) -> Result<Option<SofaVideoMode>, String> {
    if reason == SofaVideoRecoveryReason::NetworkCongestion {
        return Ok(None);
    }
    let candidates: Vec<_> = host_modes
        .iter()
        .copied()
        .filter(|mode| {
            if matches!(
                reason,
                SofaVideoRecoveryReason::DecoderDriverFailure
                    | SofaVideoRecoveryReason::PresenterFailure
            ) {
                (mode.codec != current.codec || mode.media_profile != current.media_profile)
                    && mode.pixel_rate() <= current.pixel_rate()
            } else {
                mode.pixel_rate() < current.pixel_rate()
            }
        })
        .collect();
    select_shared_video_mode(current, &candidates, receivers).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expanded_profile_matrix_stays_within_a_finite_receiver_budget() {
        let mut capabilities = SofaReceiverVideoCapabilities {
            modes: (0..MAX_RECEIVER_VIDEO_MODES)
                .map(|index| mode(640 + 2 * index as u32, 360, 60))
                .collect(),
            hdr_display: false,
        };
        assert!(capabilities.validate().is_ok());
        capabilities.modes.push(mode(1920, 1080, 60));
        assert!(capabilities.validate().is_err());
    }
    fn mode(width: u32, height: u32, fps: u16) -> SofaVideoMode {
        SofaVideoMode {
            width,
            height,
            fps,
            codec: SofaVideoCodec::H265,
            media_profile: SofaMediaProfile::default(),
        }
    }
    fn receiver(modes: Vec<SofaVideoMode>) -> SofaReceiverVideoCapabilities {
        SofaReceiverVideoCapabilities {
            modes,
            hdr_display: false,
        }
    }
    #[test]
    fn shared_mode_uses_actual_combinations_and_preserves_existing_viewers() {
        let high = mode(1920, 1080, 120);
        let low = mode(1280, 720, 60);
        let receivers = [
            receiver(vec![high, low]),
            receiver(vec![mode(1920, 1080, 30), low]),
        ];
        assert_eq!(
            select_shared_video_mode(high, &[high, low], &receivers),
            Ok(low)
        );
        assert_eq!(
            select_shared_video_mode(low, &[high, low], &receivers),
            Ok(low)
        );
        assert!(select_shared_video_mode(high, &[high], &receivers).is_err());
    }
    #[test]
    fn network_pressure_does_not_rebuild_video_but_decode_pressure_lowers_load() {
        let high = mode(1920, 1080, 120);
        let low = mode(1920, 1080, 60);
        let receivers = [receiver(vec![high, low])];
        assert_eq!(
            recovery_video_mode(
                high,
                &[high, low],
                &receivers,
                SofaVideoRecoveryReason::NetworkCongestion
            ),
            Ok(None)
        );
        assert_eq!(
            recovery_video_mode(
                high,
                &[high, low],
                &receivers,
                SofaVideoRecoveryReason::DecoderOverload
            ),
            Ok(Some(low))
        );
    }
    #[test]
    fn hdr_requires_both_decoder_mode_and_display() {
        let mut hdr = mode(1920, 1080, 60);
        hdr.media_profile = SofaMediaProfile::hdr10_main10_bt2020_pq_full_420();
        assert!(receiver(vec![hdr]).validate().is_err());
    }

    #[test]
    fn low_cadence_modes_preserve_the_host_settings_range() {
        assert!(mode(640, 360, 15).validate().is_ok());
        assert!(mode(640, 360, 14).validate().is_err());
    }
}
