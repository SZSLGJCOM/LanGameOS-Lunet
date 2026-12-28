//! The facade's published frame belongs to the same checkpoint as the board.
//! Core state remains board-owned; this envelope also preserves undrained PCM
//! and the exact presentation/counter values observed before the next frame.

use crate::{ArcadeBoardId, board_descriptor};
use langameos_codec::{ArtifactFormat, SchemaRead, SchemaWrite};

const MAX_PAYLOAD: usize = 128 * 1024 * 1024;
const FORMAT: ArtifactFormat = ArtifactFormat::new(*b"LGABSTAT", 1, MAX_PAYLOAD);
/// Room-digest envelope: the `LGABSTAT` fields without the published frame and undrained PCM.
const ROOM_FORMAT: ArtifactFormat = ArtifactFormat::new(*b"LGABROOM", 1, MAX_PAYLOAD);
// These limits bound allocation before decoding elements. u64 preserves the
// schema's ordinary vector length representation; the limits count bytes.
// System 12 publishes 512x240 RGBA at 48 kHz stereo. `validate` still
// requires each board's exact size.
type FrameLen = langameos_codec::__wincode::len::FixIntLen<u64, { 512 * 240 * 4 }>;
type AudioLen = langameos_codec::__wincode::len::FixIntLen<u64, { 4_800 * 2 * 4 }>;

#[derive(SchemaRead, SchemaWrite)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(super) struct BoardState {
    board: String,
    layout: String,
    pub core: Vec<u8>,
    #[wincode(with = "langameos_codec::__wincode::containers::Vec<_, FrameLen>")]
    pub framebuffer: Vec<u8>,
    #[wincode(with = "langameos_codec::__wincode::containers::Vec<_, AudioLen>")]
    pub audio: Vec<f32>,
    pub last_pc: u32,
    pub last_cycles: u64,
    pub last_instructions: Option<u64>,
}

/// Last main-CPU diagnostics carried in a facade save state.
#[derive(Debug, Clone, Copy)]
pub struct CpuTrace {
    pub pc: u32,
    pub cycles: u64,
    pub instructions: Option<u64>,
}

impl BoardState {
    pub fn capture(
        board: ArcadeBoardId,
        layout: &str,
        core: Vec<u8>,
        framebuffer: &[u8],
        audio: &[f32],
        cpu: CpuTrace,
    ) -> Self {
        Self {
            board: board.as_str().into(),
            layout: layout.into(),
            core,
            framebuffer: framebuffer.to_vec(),
            audio: audio.to_vec(),
            last_pc: cpu.pc,
            last_cycles: cpu.cycles,
            last_instructions: cpu.instructions,
        }
    }

    pub fn encode(self, board: ArcadeBoardId, layout: &str) -> Result<Vec<u8>, String> {
        self.validate(board, layout)?;
        FORMAT
            .encode_native::<MAX_PAYLOAD, _>(&self)
            .map_err(|error| format!("encode {board} facade state: {error}"))
    }

    pub fn decode(bytes: &[u8], board: ArcadeBoardId, layout: &str) -> Result<Self, String> {
        let state: Self = FORMAT
            .decode_native::<MAX_PAYLOAD, _>(bytes)
            .map_err(|error| format!("decode {board} facade state: {error}"))?;
        state.validate(board, layout)?;
        Ok(state)
    }

    fn validate(&self, board: ArcadeBoardId, layout: &str) -> Result<(), String> {
        if self.board != board.as_str() || self.layout != layout {
            return Err("Arcade state belongs to a different board or layout".into());
        }
        let descriptor = board_descriptor(board);
        let pixels = usize::from(descriptor.video.width) * usize::from(descriptor.video.height) * 4;
        // Every adapter publishes at most its current frame. A 100 ms ceiling
        // accommodates clock remainders without accepting arbitrary audio queues.
        let max_audio = descriptor.audio.sample_rate.div_ceil(10) as usize
            * usize::from(descriptor.audio.channels);
        if self.core.is_empty()
            || self.framebuffer.len() != pixels
            || self.audio.len() > max_audio
            || !self
                .audio
                .len()
                .is_multiple_of(usize::from(descriptor.audio.channels))
            || self.audio.iter().any(|sample| !sample.is_finite())
        {
            return Err("Arcade state has invalid core or published frame dimensions".into());
        }
        Ok(())
    }
}

/// Presentation-free form of [`BoardState`] that room peers digest. Its core payload is the
/// board's own room image; it is never decoded or loaded.
#[derive(SchemaWrite)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(super) struct RoomState {
    board: String,
    layout: String,
    core: Vec<u8>,
    last_pc: u32,
    last_cycles: u64,
    last_instructions: Option<u64>,
}

impl RoomState {
    pub fn encode(
        board: ArcadeBoardId,
        layout: &str,
        core: Vec<u8>,
        last_pc: u32,
        last_cycles: u64,
        last_instructions: Option<u64>,
    ) -> Result<Vec<u8>, String> {
        if core.is_empty() {
            return Err(format!("{board} room state has no core payload"));
        }
        let state = Self {
            board: board.as_str().into(),
            layout: layout.into(),
            core,
            last_pc,
            last_cycles,
            last_instructions,
        };
        ROOM_FORMAT
            .encode_native::<MAX_PAYLOAD, _>(&state)
            .map_err(|error| format!("encode {board} room state: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> BoardState {
        BoardState::capture(
            ArcadeBoardId::CapcomCps2,
            "ssf2",
            vec![1],
            &vec![0; 384 * 224 * 4],
            &[0.25, -0.25],
            CpuTrace {
                pc: 0x40,
                cycles: 12,
                instructions: Some(3),
            },
        )
    }

    #[test]
    fn every_registered_board_fits_its_checkpoint_at_the_declared_limits() {
        for board in crate::ARCADE_BOARD_DESCRIPTORS {
            let pixels = usize::from(board.video.width) * usize::from(board.video.height);
            let samples =
                board.audio.sample_rate.div_ceil(10) as usize * usize::from(board.audio.channels);
            let mut state = sample();
            state.board = board.id.as_str().to_owned();
            state.layout = "roundtrip".into();
            state.framebuffer.resize(pixels * 4, 0x53);
            state.audio.resize(samples, -0.25);
            let bytes = state.encode(board.id, "roundtrip").unwrap();
            let restored = BoardState::decode(&bytes, board.id, "roundtrip").unwrap();
            assert_eq!(restored.framebuffer.len(), pixels * 4);
            assert_eq!(restored.audio.len(), samples);
        }
    }

    #[test]
    fn presentation_state_preserves_pcm_and_rejects_wrong_identity_and_corruption() {
        let bytes = sample().encode(ArcadeBoardId::CapcomCps2, "ssf2").unwrap();
        let restored = BoardState::decode(&bytes, ArcadeBoardId::CapcomCps2, "ssf2").unwrap();
        assert_eq!(restored.audio, [0.25, -0.25]);
        assert_eq!(
            (
                restored.last_pc,
                restored.last_cycles,
                restored.last_instructions
            ),
            (0x40, 12, Some(3))
        );
        assert!(BoardState::decode(&bytes, ArcadeBoardId::CapcomCps2, "vsav").is_err());
        assert!(BoardState::decode(&bytes, ArcadeBoardId::SnkNeoGeoMvs, "ssf2").is_err());
        assert!(
            BoardState::decode(&bytes[..bytes.len() - 1], ArcadeBoardId::CapcomCps2, "ssf2")
                .is_err()
        );
        let mut damaged = bytes;
        *damaged.last_mut().unwrap() ^= 1;
        assert!(BoardState::decode(&damaged, ArcadeBoardId::CapcomCps2, "ssf2").is_err());
    }

    #[test]
    fn correctly_checksummed_invalid_output_is_rejected() {
        for invalid in 0..4 {
            let mut state = sample();
            match invalid {
                0 => {
                    state.framebuffer.pop();
                }
                1 => state.audio.push(0.0),
                2 => state.audio[0] = f32::NAN,
                _ => state.audio.resize(20_000, 0.0),
            }
            // A tuple has the same ordered fields, but ordinary vector limits. It models
            // a hostile producer without using the production writer's tighter limits.
            let unchecked = (
                state.board,
                state.layout,
                state.core,
                state.framebuffer,
                state.audio,
                state.last_pc,
                state.last_cycles,
                state.last_instructions,
            );
            let bytes = FORMAT.encode_native::<MAX_PAYLOAD, _>(&unchecked).unwrap();
            assert!(BoardState::decode(&bytes, ArcadeBoardId::CapcomCps2, "ssf2").is_err());
        }
    }
}
