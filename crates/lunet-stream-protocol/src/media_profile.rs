use serde::{Deserialize, Serialize};

use crate::SofaVideoCodec;

pub const SOFA_MEDIA_PROFILE_VERSION: u16 = 1;
pub const SOFA_INPUT_CAPABILITIES_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum SofaMediaProfileKind {
    #[serde(rename = "sdr8_bt709_full_420")]
    Sdr8Bt709Full420,
    #[serde(rename = "sdr8_bt709_full_444")]
    Sdr8Bt709Full444,
    #[serde(rename = "sdr8_bt709_limited_420")]
    Sdr8Bt709Limited420,
    #[serde(rename = "sdr8_bt709_limited_444")]
    Sdr8Bt709Limited444,
    #[serde(rename = "hdr10_main10_bt2020_pq_full_420")]
    Hdr10Main10Bt2020PqFull420,
    #[serde(rename = "hdr10_main44410_bt2020_pq_full_444")]
    Hdr10Main44410Bt2020PqFull444,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SofaMediaProfile {
    pub version: u16,
    pub kind: SofaMediaProfileKind,
}

impl SofaMediaProfile {
    pub const fn sdr8_bt709_full_420() -> Self {
        Self {
            version: SOFA_MEDIA_PROFILE_VERSION,
            kind: SofaMediaProfileKind::Sdr8Bt709Full420,
        }
    }

    pub const fn sdr8_bt709_full_444() -> Self {
        Self {
            version: SOFA_MEDIA_PROFILE_VERSION,
            kind: SofaMediaProfileKind::Sdr8Bt709Full444,
        }
    }
    pub const fn sdr8_bt709_limited_420() -> Self {
        Self {
            version: SOFA_MEDIA_PROFILE_VERSION,
            kind: SofaMediaProfileKind::Sdr8Bt709Limited420,
        }
    }

    pub const fn hdr10_main10_bt2020_pq_full_420() -> Self {
        Self {
            version: SOFA_MEDIA_PROFILE_VERSION,
            kind: SofaMediaProfileKind::Hdr10Main10Bt2020PqFull420,
        }
    }

    pub const fn sdr8_bt709_limited_444() -> Self {
        Self {
            version: SOFA_MEDIA_PROFILE_VERSION,
            kind: SofaMediaProfileKind::Sdr8Bt709Limited444,
        }
    }

    pub const fn is_hdr(self) -> bool {
        matches!(
            self.kind,
            SofaMediaProfileKind::Hdr10Main10Bt2020PqFull420
                | SofaMediaProfileKind::Hdr10Main44410Bt2020PqFull444
        )
    }

    pub const fn is_yuv444(self) -> bool {
        matches!(
            self.kind,
            SofaMediaProfileKind::Sdr8Bt709Limited444
                | SofaMediaProfileKind::Sdr8Bt709Full444
                | SofaMediaProfileKind::Hdr10Main44410Bt2020PqFull444
        )
    }

    pub const fn hdr10_main44410_bt2020_pq_full_444() -> Self {
        Self {
            version: SOFA_MEDIA_PROFILE_VERSION,
            kind: SofaMediaProfileKind::Hdr10Main44410Bt2020PqFull444,
        }
    }

    pub const fn supports_codec(self, codec: SofaVideoCodec) -> bool {
        match self.kind {
            SofaMediaProfileKind::Sdr8Bt709Limited420 => !matches!(codec, SofaVideoCodec::Pyrowave),
            SofaMediaProfileKind::Sdr8Bt709Full420 | SofaMediaProfileKind::Sdr8Bt709Full444 => {
                matches!(codec, SofaVideoCodec::Pyrowave)
            }
            // Chroma extensions require HEVC range extensions. Admission still
            // requires a successful hardware encoder and receiver format probe.
            SofaMediaProfileKind::Sdr8Bt709Limited444
            | SofaMediaProfileKind::Hdr10Main44410Bt2020PqFull444 => {
                matches!(codec, SofaVideoCodec::H265)
            }
            // HDR10 Main10 (4:2:0 P010 BT.2020 PQ) is supported by HEVC and AV1.
            SofaMediaProfileKind::Hdr10Main10Bt2020PqFull420 => {
                matches!(codec, SofaVideoCodec::H265 | SofaVideoCodec::Av1)
            }
        }
    }

    pub fn validate(self) -> Result<Self, String> {
        if self.version != SOFA_MEDIA_PROFILE_VERSION {
            return Err(format!(
                "Unsupported media profile version {}",
                self.version
            ));
        }
        Ok(self)
    }

    pub fn validate_for_codec(self, codec: SofaVideoCodec) -> Result<Self, String> {
        let profile = self.validate()?;
        if !profile.supports_codec(codec) {
            return Err(format!(
                "Media profile {:?} does not support {}",
                profile.kind,
                codec.label()
            ));
        }
        Ok(profile)
    }
}

impl Default for SofaMediaProfile {
    fn default() -> Self {
        Self::sdr8_bt709_limited_420()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SofaInputCapabilities {
    pub version: u16,
    pub allow_gamepad_input: bool,
    pub allow_keyboard_mouse_input: bool,
}

impl SofaInputCapabilities {
    pub const fn new(allow_gamepad_input: bool, allow_keyboard_mouse_input: bool) -> Self {
        Self {
            version: SOFA_INPUT_CAPABILITIES_VERSION,
            allow_gamepad_input,
            allow_keyboard_mouse_input,
        }
    }

    pub fn validate(self) -> Result<Self, String> {
        if self.version != SOFA_INPUT_CAPABILITIES_VERSION {
            return Err(format!(
                "Unsupported input capabilities version {}",
                self.version
            ));
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_one_profiles_are_closed_and_codec_compatible() {
        let sdr = SofaMediaProfile::sdr8_bt709_limited_420();
        for codec in [
            SofaVideoCodec::H264,
            SofaVideoCodec::H265,
            SofaVideoCodec::Av1,
        ] {
            assert_eq!(sdr.validate_for_codec(codec), Ok(sdr));
        }

        let hdr = SofaMediaProfile::hdr10_main10_bt2020_pq_full_420();
        assert_eq!(hdr.validate_for_codec(SofaVideoCodec::H265), Ok(hdr));
        assert_eq!(hdr.validate_for_codec(SofaVideoCodec::Av1), Ok(hdr));
        assert!(hdr.validate_for_codec(SofaVideoCodec::H264).is_err());

        let yuv444 = SofaMediaProfile::sdr8_bt709_limited_444();
        assert_eq!(yuv444.validate_for_codec(SofaVideoCodec::H265), Ok(yuv444));
        assert!(yuv444.validate_for_codec(SofaVideoCodec::H264).is_err());
        assert!(yuv444.validate_for_codec(SofaVideoCodec::Av1).is_err());
        assert!(!yuv444.is_hdr());
        assert!(yuv444.is_yuv444());

        let hdr444 = SofaMediaProfile::hdr10_main44410_bt2020_pq_full_444();
        assert!(hdr444.is_hdr() && hdr444.is_yuv444());
        assert_eq!(hdr444.validate_for_codec(SofaVideoCodec::H265), Ok(hdr444));
        assert!(hdr444.validate_for_codec(SofaVideoCodec::H264).is_err());
        assert!(hdr444.validate_for_codec(SofaVideoCodec::Av1).is_err());
        assert_eq!(
            serde_json::from_str::<SofaMediaProfile>(&serde_json::to_string(&hdr444).unwrap())
                .unwrap(),
            hdr444
        );
    }

    #[test]
    fn unknown_profile_and_input_versions_fail_closed() {
        let mut profile = SofaMediaProfile::default();
        profile.version += 1;
        assert!(profile.validate().is_err());

        let mut input = SofaInputCapabilities::new(false, false);
        input.version += 1;
        assert!(input.validate().is_err());
    }

    #[test]
    fn unproven_yuv444_shapes_have_no_selectable_wire_shape() {
        assert!(
            serde_json::from_str::<SofaMediaProfile>(
                r#"{"version":1,"kind":"hdr10_main10_bt2020_pq_full_444"}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<SofaMediaProfile>(
                r#"{"version":1,"kind":"sdr8_bt709_limited_av1_444"}"#
            )
            .is_err()
        );
    }
}
