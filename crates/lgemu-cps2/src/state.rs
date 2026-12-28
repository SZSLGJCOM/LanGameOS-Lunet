//! Portable machine persistence. A detached candidate is validated before
//! replacement, including late device failures and shared RAM wiring.
use super::*;
use langameos_codec::ArtifactFormat;
use serde::{Deserialize, Serialize};

pub const CPS2_STATE_MAX_BYTES: usize = 32 * 1024 * 1024;
/// Schema version of the CPS2 state payload. Version 2 adds the Eco Fighters
/// spinner multiplexer to the main-bus state; version 1 payloads are rejected.
pub const CPS2_STATE_SCHEMA_VERSION: u32 = 2;
const FORMAT: ArtifactFormat = ArtifactFormat::new(
    *b"LGCPS2S1",
    CPS2_STATE_SCHEMA_VERSION,
    CPS2_STATE_MAX_BYTES,
);
/// `LGCPS2R1` room-digest image version (`langameos.cps2.room-state.v1`): the `LGCPS2S1` v2
/// fields without composed pixels or render reports. It is digested by room peers, never loaded.
pub const CPS2_ROOM_STATE_SCHEMA_VERSION: u32 = 1;
const ROOM_FORMAT: ArtifactFormat = ArtifactFormat::new(
    *b"LGCPS2R1",
    CPS2_ROOM_STATE_SCHEMA_VERSION,
    CPS2_STATE_MAX_BYTES,
);

// Bound error text before allocation; UTF-8 is validated before publication.
#[derive(Serialize, Deserialize)]
pub(crate) struct Fault {
    #[serde(deserialize_with = "langameos_codec::serde_bounded::vec::<_, _, 8192>")]
    bytes: Vec<u8>,
}
impl Fault {
    pub(crate) fn capture(value: &Option<String>) -> Option<Self> {
        value.as_ref().map(|text| Self {
            bytes: text.as_bytes().to_vec(),
        })
    }
    pub(crate) fn restore(value: Option<Self>) -> Result<Option<String>, String> {
        value
            .map(|value| {
                String::from_utf8(value.bytes).map_err(|_| "Invalid CPS2 fault text".to_owned())
            })
            .transpose()
    }
}

#[derive(Serialize, Deserialize)]
struct State {
    media_identity: [u8; 32],
    main: crate::runtime::state::RuntimeState,
    audio: crate::audio_cpu::state::AudioState,
    #[serde(with = "langameos_codec::serde_array")]
    shared_ram: [u8; 4096],
    fault_reason: Option<Fault>,
}

impl Cps2MainAudioExecutionProbe {
    pub fn save_state(&self) -> Result<Vec<u8>, String> {
        FORMAT
            .encode_serde::<CPS2_STATE_MAX_BYTES, _>(&self.capture_state())
            .map_err(|error| format!("Encode CPS2 state: {error}"))
    }

    /// Core emulation state for room digests: every `save_state` field except composed pixels
    /// and render reports, so a frame re-simulated without presentation digests like a rendered
    /// one.
    pub fn save_room_state(&self) -> Result<Vec<u8>, String> {
        let mut state = self.capture_state();
        state.main = state.main.without_presentation();
        ROOM_FORMAT
            .encode_serde::<CPS2_STATE_MAX_BYTES, _>(&state)
            .map_err(|error| format!("Encode CPS2 room state: {error}"))
    }

    fn capture_state(&self) -> State {
        State {
            media_identity: self.main_cpu.media_identity_sha256(),
            main: self.main_cpu.save_runtime(),
            audio: self.audio_cpu.save_runtime(),
            shared_ram: std::array::from_fn(|index| self.main_audio_qsound_ram.read(index)),
            fault_reason: Fault::capture(&self.fault_reason),
        }
    }

    pub fn load_state(&mut self, bytes: &[u8]) -> Result<(), String> {
        let state: State = FORMAT
            .decode_serde::<CPS2_STATE_MAX_BYTES, _>(bytes)
            .map_err(|error| match error {
                langameos_codec::CodecError::SchemaVersionMismatch { expected, actual } => format!(
                    "Unsupported CPS2 state version {actual} (this build reads version {expected}); \
                     re-create the save with this build"
                ),
                other => format!("Decode CPS2 state: {other}"),
            })?;
        if state.media_identity != self.main_cpu.media_identity_sha256() {
            return Err("CPS2 state media mismatch".to_owned());
        }
        let mut candidate = self.clone();
        candidate.main_cpu.restore_runtime(state.main)?;
        candidate.audio_cpu.restore_runtime(state.audio)?;
        if candidate.main_cpu.frame() != candidate.audio_cpu.frame() {
            return Err("CPS2 CPU frame counters disagree".to_owned());
        }
        for (index, byte) in state.shared_ram.into_iter().enumerate() {
            candidate.main_audio_qsound_ram.write(index, byte);
        }
        candidate.fault_reason = Fault::restore(state.fault_reason)?;
        *self = candidate;
        Ok(())
    }
}

#[cfg(test)]
#[path = "state_tests.rs"]
mod tests;
