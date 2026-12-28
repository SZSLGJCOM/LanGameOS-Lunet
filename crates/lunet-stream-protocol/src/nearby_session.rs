//! Public discovery-to-media contract. Device private keys never cross this protocol.
use serde::{Deserialize, Serialize};

use crate::{SofaMediaProfile, SofaVideoCodec, SofaVideoMode};

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NearbyPairingRequest {
    pub client_device_id: String,
    pub client_fingerprint: String,
    pub client_name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NearbyPairingConfirmation {
    pub request_id: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NearbyPairingStatus {
    Pending,
    Approved,
    Rejected,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NearbyPairingResponse {
    pub request_id: String,
    pub confirmation_code: String,
    pub status: NearbyPairingStatus,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NearbyPlaybackRequest {
    /// Sent once on an explicit launch. Ordinary negotiation retains the legacy wire shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_app_id: Option<std::num::NonZeroU32>,
    pub max_width: u32,
    pub max_height: u32,
    pub max_fps: u16,
    pub max_bitrate_bps: u32,
    pub codecs: Vec<SofaVideoCodec>,
    pub video_capabilities: crate::SofaReceiverVideoCapabilities,
    #[serde(default)]
    pub prefer_quality: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NearbyActiveSession {
    pub activity_id: String,
    // JavaScript numbers cannot represent every 64-bit identifier exactly.
    pub video_session_id: String,
    pub audio_session_id: String,
    pub codec: SofaVideoCodec,
    pub media_profile: SofaMediaProfile,
    pub width: u32,
    pub height: u32,
    pub fps: u16,
    pub bitrate_bps: u32,
    pub audio_enabled: bool,
    pub allow_gamepad_input: bool,
    pub allow_keyboard_mouse_input: bool,
    pub adjustment_reason: Option<String>,
}

impl NearbyPlaybackRequest {
    /// Validate the receiver's limits before probing an encoder or changing a live session.
    pub fn validate(&self) -> Result<(), String> {
        self.video_capabilities.validate()?;
        if self.max_width == 0
            || self.max_height == 0
            || !(SofaVideoMode::MIN_FPS..=SofaVideoMode::MAX_FPS).contains(&self.max_fps)
            || self.max_bitrate_bps == 0
            || self.max_bitrate_bps > 1_000_000_000
            || self.codecs.is_empty()
            || self.codecs.len() > 3
        {
            return Err("接收端画质参数无效".to_owned());
        }
        Ok(())
    }
}

impl NearbyActiveSession {
    /// A shared encoder cannot promise one viewer a different resolution or cadence.
    /// Reject before allocating a decoder when the actual stream exceeds its limits.
    pub fn negotiate(&self, request: &NearbyPlaybackRequest) -> Result<Self, String> {
        request.validate()?;
        if !request.codecs.contains(&self.codec)
            || self.width > request.max_width
            || self.height > request.max_height
            || self.fps > request.max_fps
        {
            return Err(format!(
                "主机当前共享 {}×{} / {} FPS / {}，超出接收端所选能力；请在主机调整共享画质",
                self.width,
                self.height,
                self.fps,
                self.codec.label()
            ));
        }
        if !request.video_capabilities.supports(self.video_mode()) {
            return Err("主机档位未包含在接收端实际解码与显示组合中".to_owned());
        }
        let mut accepted = self.clone();
        accepted.adjustment_reason = (request.max_bitrate_bps < self.bitrate_bps).then(|| {
            "接收带宽上限将参与共享编码器的码率调节；分辨率与帧率保持主机当前档位".to_owned()
        });
        Ok(accepted)
    }

    pub fn video_mode(&self) -> SofaVideoMode {
        SofaVideoMode {
            width: self.width,
            height: self.height,
            fps: self.fps,
            codec: self.codec,
            media_profile: self.media_profile,
        }
    }
}
