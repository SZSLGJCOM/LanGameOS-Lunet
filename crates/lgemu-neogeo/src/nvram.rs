//! Host-persistent Neo Geo MVS NVRAM: 64 KiB backup SRAM, 2 KiB virtual
//! memory card, and uPD4990A calendar.
//!
//! This bundle is a separate artifact family from `LGNEOST1` /
//! `NEOGEO_STATE_FORMAT` and `LGNEORS1` room state. The memory card is
//! intentionally absent from [`crate::main_cpu::MainBusState`] so a save- or
//! room-state load does not change that field layout.

use langameos_codec::ArtifactFormat;
use serde::{Deserialize, Serialize};

use crate::{
    MVS_MAIN_CPU_SAVE_RAM_BYTES, MVS_MEMORY_CARD_BYTES, MVS_RTC_INPUT_CLOCK_HZ, NeoGeoMvsMainCpuBus,
    NeoGeoMvsRtc, NeoGeoMvsRtcTime,
};

/// `LGNEONV1` host NVRAM image version (`langameos.neogeo.nvram.v1`).
pub const NEOGEO_NVRAM_SCHEMA_VERSION: u32 = 1;
/// Encoded upper bound: 64 KiB SRAM + 2 KiB card + RTC fields + format header.
pub const NEOGEO_NVRAM_MAX_BYTES: usize = 96 * 1024;

const FORMAT: ArtifactFormat = ArtifactFormat::new(
    *b"LGNEONV1",
    NEOGEO_NVRAM_SCHEMA_VERSION,
    NEOGEO_NVRAM_MAX_BYTES,
);

#[derive(Serialize, Deserialize)]
struct NeoGeoNvramImage {
    #[serde(
        deserialize_with = "langameos_codec::serde_bounded::vec::<_, _, MVS_MAIN_CPU_SAVE_RAM_BYTES>"
    )]
    sram: Vec<u8>,
    #[serde(
        deserialize_with = "langameos_codec::serde_bounded::vec::<_, _, MVS_MEMORY_CARD_BYTES>"
    )]
    memory_card: Vec<u8>,
    rtc_time: NeoGeoMvsRtcTime,
    rtc_second_phase: u64,
}

/// Failure while encoding, decoding, or applying a host NVRAM image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NeoGeoMvsNvramError {
    InvalidLength {
        what: &'static str,
        expected: usize,
        actual: usize,
    },
    InvalidRtc {
        reason: String,
    },
    Encode {
        reason: String,
    },
    Decode {
        reason: String,
    },
}

impl std::fmt::Display for NeoGeoMvsNvramError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidLength {
                what,
                expected,
                actual,
            } => write!(
                formatter,
                "Neo Geo {what} image has {actual} bytes, expected exactly {expected}"
            ),
            Self::InvalidRtc { reason } => write!(formatter, "Neo Geo uPD4990A RTC: {reason}"),
            Self::Encode { reason } => write!(formatter, "encode Neo Geo NVRAM bundle: {reason}"),
            Self::Decode { reason } => write!(formatter, "decode Neo Geo NVRAM bundle: {reason}"),
        }
    }
}

impl std::error::Error for NeoGeoMvsNvramError {}

impl NeoGeoMvsNvramError {
    fn length(what: &'static str, expected: usize, actual: usize) -> Self {
        Self::InvalidLength {
            what,
            expected,
            actual,
        }
    }
}

/// Encodes the live 64 KiB SRAM, 2 KiB virtual memory card, and uPD4990A
/// calendar into a versioned `LGNEONV1` image.
pub fn export_nvram_bundle(bus: &NeoGeoMvsMainCpuBus) -> Result<Vec<u8>, NeoGeoMvsNvramError> {
    FORMAT
        .encode_serde::<NEOGEO_NVRAM_MAX_BYTES, _>(&NeoGeoNvramImage {
            sram: bus.sram_bytes().to_vec(),
            memory_card: bus.memory_card_bytes().to_vec(),
            rtc_time: bus.rtc_time(),
            rtc_second_phase: bus.rtc_second_phase(),
        })
        .map_err(|error| NeoGeoMvsNvramError::Encode {
            reason: error.to_string(),
        })
}

/// Replaces the live SRAM, virtual memory card, and uPD4990A calendar from a
/// versioned `LGNEONV1` image. Wrong magic, version, length, or calendar is
/// rejected and leaves the live buffers unchanged.
pub fn import_nvram_bundle(
    bus: &mut NeoGeoMvsMainCpuBus,
    bytes: &[u8],
) -> Result<(), NeoGeoMvsNvramError> {
    let image = FORMAT
        .decode_serde::<NEOGEO_NVRAM_MAX_BYTES, NeoGeoNvramImage>(bytes)
        .map_err(|error| NeoGeoMvsNvramError::Decode {
            reason: error.to_string(),
        })?;
    validate_image(&image)?;
    // Length and calendar are checked before any live buffer is touched.
    bus.load_sram(&image.sram)?;
    bus.load_memory_card(&image.memory_card)?;
    bus.set_rtc_datetime(image.rtc_time, image.rtc_second_phase)?;
    Ok(())
}

fn validate_image(image: &NeoGeoNvramImage) -> Result<(), NeoGeoMvsNvramError> {
    if image.sram.len() != MVS_MAIN_CPU_SAVE_RAM_BYTES {
        return Err(NeoGeoMvsNvramError::length(
            "SRAM",
            MVS_MAIN_CPU_SAVE_RAM_BYTES,
            image.sram.len(),
        ));
    }
    if image.memory_card.len() != MVS_MEMORY_CARD_BYTES {
        return Err(NeoGeoMvsNvramError::length(
            "memory card",
            MVS_MEMORY_CARD_BYTES,
            image.memory_card.len(),
        ));
    }
    if !NeoGeoMvsRtc::time_is_valid(image.rtc_time) {
        return Err(NeoGeoMvsNvramError::InvalidRtc {
            reason: format!("invalid calendar fields {:?}", image.rtc_time),
        });
    }
    if image.rtc_second_phase >= MVS_RTC_INPUT_CLOCK_HZ {
        return Err(NeoGeoMvsNvramError::InvalidRtc {
            reason: format!(
                "second phase {} must be below {MVS_RTC_INPUT_CLOCK_HZ} input clocks",
                image.rtc_second_phase
            ),
        });
    }
    Ok(())
}

#[cfg(test)]
#[path = "nvram_tests.rs"]
mod tests;
