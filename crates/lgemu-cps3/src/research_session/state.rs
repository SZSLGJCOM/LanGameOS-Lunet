use super::*;
use crate::state::{
    CPS3_MAX_STATE_PAYLOAD_BYTES, Cps3StateError, ROOM_STATE_FORMAT, STATE_FORMAT, require,
};

#[derive(langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
struct SessionState {
    manifest_id: String,
    selected_set_id: String,
    board: crate::board::state::Cps3MainCpuBoardState,
    reference_clock: Cps3ReferenceBoardClock,
    sprite_preview_renderer: Cps3SpritePreviewRenderer,
    sprite_preview_rendered: bool,
    audio_mixer: Cps3ResearchAudioMixer,
    audio_frame_clock: crate::research_audio::Cps3AudioFrameClock,
    published_stereo: Vec<i16>,
    published_stereo_frames: usize,
    research_frame_published: bool,
    next_step: u64,
    next_frame: u64,
    last_step: Option<u64>,
    last_frame: Option<u64>,
    first_opaque_pixels_instructions: Option<u64>,
    first_tiles_drawn_instructions: Option<u64>,
    total_interrupts_accepted: u64,
    total_minimum_core_cycles: u64,
    fault_reason: Option<String>,
}

/// Room-digest image: [`SessionState`] without presentation. The research framebuffer and its
/// palette-index buffer, the published PCM, the "published"/"rendered" flags and the first-drawn
/// diagnostics are outputs of composing or publishing a frame, never inputs to emulation, so
/// rendered and headless frames produce the same image.
#[derive(langameos_codec::SchemaWrite)]
#[wincode(crate = "langameos_codec::__wincode")]
struct RoomSessionState {
    manifest_id: String,
    selected_set_id: String,
    board: crate::board::state::Cps3MainCpuBoardState,
    reference_clock: Cps3ReferenceBoardClock,
    audio_mixer: Cps3ResearchAudioMixer,
    audio_frame_clock: crate::research_audio::Cps3AudioFrameClock,
    next_step: u64,
    next_frame: u64,
    last_step: Option<u64>,
    last_frame: Option<u64>,
    total_interrupts_accepted: u64,
    total_minimum_core_cycles: u64,
    fault_reason: Option<String>,
}

impl Cps3NoCdResearchSession {
    /// Serializes the emulation state peers digest in rooms (`LGCPS3R1`). It is never loaded;
    /// local saves keep [`Self::save_state`].
    pub fn save_room_state(&self) -> Result<Vec<u8>, Cps3StateError> {
        let Self {
            manifest_id,
            selected_set_id,
            board,
            reference_clock,
            sprite_preview_renderer: _,
            sprite_preview_rendered: _,
            audio_mixer,
            audio_frame_clock,
            published_stereo: _,
            published_stereo_frames: _,
            research_frame_published: _,
            next_step,
            next_frame,
            last_step,
            last_frame,
            first_opaque_pixels_instructions: _,
            first_tiles_drawn_instructions: _,
            total_interrupts_accepted,
            total_minimum_core_cycles,
            fault_reason,
        } = self;
        let state = RoomSessionState {
            manifest_id: (*manifest_id).to_owned(),
            selected_set_id: (*selected_set_id).to_owned(),
            board: board.capture_state()?,
            reference_clock: *reference_clock,
            audio_mixer: audio_mixer.clone(),
            audio_frame_clock: *audio_frame_clock,
            next_step: *next_step,
            next_frame: *next_frame,
            last_step: *last_step,
            last_frame: *last_frame,
            total_interrupts_accepted: *total_interrupts_accepted,
            total_minimum_core_cycles: *total_minimum_core_cycles,
            fault_reason: fault_reason.clone(),
        };
        ROOM_STATE_FORMAT
            .encode_native::<CPS3_MAX_STATE_PAYLOAD_BYTES, _>(&state)
            .map_err(Cps3StateError::Codec)
    }

    /// Serializes all mutable core state, bound to the verified ROM content. Immutable media is
    /// retained by the caller and never embedded in the state file.
    pub fn save_state(&self) -> Result<Vec<u8>, Cps3StateError> {
        let Self {
            manifest_id,
            selected_set_id,
            board,
            reference_clock,
            sprite_preview_renderer,
            sprite_preview_rendered,
            audio_mixer,
            audio_frame_clock,
            published_stereo,
            published_stereo_frames,
            research_frame_published,
            next_step,
            next_frame,
            last_step,
            last_frame,
            first_opaque_pixels_instructions,
            first_tiles_drawn_instructions,
            total_interrupts_accepted,
            total_minimum_core_cycles,
            fault_reason,
        } = self;
        let state = SessionState {
            manifest_id: (*manifest_id).to_owned(),
            selected_set_id: (*selected_set_id).to_owned(),
            board: board.capture_state()?,
            reference_clock: *reference_clock,
            sprite_preview_renderer: sprite_preview_renderer.clone(),
            sprite_preview_rendered: *sprite_preview_rendered,
            audio_mixer: audio_mixer.clone(),
            audio_frame_clock: *audio_frame_clock,
            published_stereo: published_stereo.clone(),
            published_stereo_frames: *published_stereo_frames,
            research_frame_published: *research_frame_published,
            next_step: *next_step,
            next_frame: *next_frame,
            last_step: *last_step,
            last_frame: *last_frame,
            first_opaque_pixels_instructions: *first_opaque_pixels_instructions,
            first_tiles_drawn_instructions: *first_tiles_drawn_instructions,
            total_interrupts_accepted: *total_interrupts_accepted,
            total_minimum_core_cycles: *total_minimum_core_cycles,
            fault_reason: fault_reason.clone(),
        };
        STATE_FORMAT
            .encode_native::<CPS3_MAX_STATE_PAYLOAD_BYTES, _>(&state)
            .map_err(Cps3StateError::Codec)
    }

    /// Validates on a private clone and commits only after every component has been accepted.
    pub fn load_state(&mut self, bytes: &[u8]) -> Result<(), Cps3StateError> {
        let state: SessionState = STATE_FORMAT
            .decode_native::<CPS3_MAX_STATE_PAYLOAD_BYTES, _>(bytes)
            .map_err(Cps3StateError::Codec)?;
        require(
            state.manifest_id == self.manifest_id && state.selected_set_id == self.selected_set_id,
            "state belongs to a different CPS-3 set or manifest",
        )?;
        state.reference_clock.validate_state()?;
        state.audio_frame_clock.validate_state()?;
        state.audio_mixer.validate_state()?;
        state.sprite_preview_renderer.validate_state()?;
        let max_frames = crate::CPS3_RESEARCH_AUDIO_SAMPLES_PER_FRAME;
        require(
            state.published_stereo.len() <= max_frames * 2
                && state.published_stereo.len().is_multiple_of(2)
                && state.published_stereo_frames <= max_frames
                && state.published_stereo_frames * 2 <= state.published_stereo.len(),
            "published PCM dimensions",
        )?;
        require(
            state.last_step.map_or(state.next_step == 0, |n| {
                n.saturating_add(1) == state.next_step
            }),
            "step sequence",
        )?;
        require(
            state.last_frame.map_or(state.next_frame == 0, |n| {
                n.saturating_add(1) == state.next_frame
            }),
            "frame sequence",
        )?;
        require(
            state
                .fault_reason
                .as_ref()
                .is_none_or(|reason| reason.len() <= 4096),
            "fault diagnostic length",
        )?;
        let mut staged = self.clone();
        staged.board.restore_state(state.board)?;
        staged.reference_clock = state.reference_clock;
        staged.sprite_preview_renderer = state.sprite_preview_renderer;
        staged.sprite_preview_rendered = state.sprite_preview_rendered;
        staged.audio_mixer = state.audio_mixer;
        staged.audio_frame_clock = state.audio_frame_clock;
        staged.published_stereo = state.published_stereo;
        staged.published_stereo_frames = state.published_stereo_frames;
        staged.research_frame_published = state.research_frame_published;
        staged.next_step = state.next_step;
        staged.next_frame = state.next_frame;
        staged.last_step = state.last_step;
        staged.last_frame = state.last_frame;
        staged.first_opaque_pixels_instructions = state.first_opaque_pixels_instructions;
        staged.first_tiles_drawn_instructions = state.first_tiles_drawn_instructions;
        staged.total_interrupts_accepted = state.total_interrupts_accepted;
        staged.total_minimum_core_cycles = state.total_minimum_core_cycles;
        staged.fault_reason = state.fault_reason;
        *self = staged;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
