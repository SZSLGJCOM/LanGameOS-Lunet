//! QSound execution state; media bytes remain owned by the target machine.
use super::*;
use sha2::{Digest, Sha256};
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct QSoundState {
    /// [`Cps2QSoundProgram::identity_sha256`]: firmware words or builtin revision.
    program_digest: [u8; 32],
    sample_digest: [u8; 32],
    data_latch: u16,
    output: [i16; OUTPUT_CHANNELS],
    pcm: [PcmVoice; PCM_VOICE_COUNT],
    adpcm: [AdpcmVoice; ADPCM_VOICE_COUNT],
    pan: [u16; MIXED_VOICE_COUNT],
    voice_output: [i16; MIXED_VOICE_COUNT],
    echo: Echo,
    filter: [Fir; OUTPUT_CHANNELS],
    alternate_filter: [Fir; OUTPUT_CHANNELS],
    wet: [Delay; OUTPUT_CHANNELS],
    dry: [Delay; OUTPUT_CHANNELS],
    state: u16,
    next_state: u16,
    delay_update: u16,
    state_counter: u8,
    ready: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    const MAX: usize = 128 * 1024;
    #[test]
    fn persistent_qsound_state_continues_nonzero_pcm() {
        let mut bytes = vec![0; CPS2_QSOUND_DSP_REGION_BYTES];
        for address in [
            DATA_PAN_TABLE + 0x10,
            DATA_PAN_TABLE + 0x10 + PAN_CHANNEL_OFFSET,
        ] {
            bytes[usize::from(address) * 2..usize::from(address) * 2 + 2]
                .copy_from_slice(&(-0x4000_i16).to_le_bytes());
        }
        let firmware = Cps2QSoundDspFirmware::from_dump_bytes(&bytes).unwrap();
        let mut source = Cps2QSoundHle::new(firmware.clone(), Arc::from([0x40_u8]));
        for _ in 0..5 {
            source.render_sample();
        }
        for (reg, value) in [(0x78, 0x8000), (1, 0), (2, 0), (4, 0), (5, 1), (6, 0x4000)] {
            source.write_register(reg, value);
        }
        for _ in 0..73 {
            source.render_sample();
        }
        let encoded =
            langameos_codec::serde_bridge::encode_bounded::<MAX, _>(&source.save_runtime(), MAX)
                .unwrap();
        let state =
            langameos_codec::serde_bridge::decode_exact_bounded::<MAX, QSoundState>(&encoded, MAX)
                .unwrap();
        let mut restored = Cps2QSoundHle::new(firmware, Arc::from([0x40_u8]));
        restored.restore_runtime(state).unwrap();
        let mut heard = false;
        for _ in 0..1024 {
            let pcm = source.render_sample();
            heard |= pcm != [0, 0];
            assert_eq!(pcm, restored.render_sample());
        }
        assert!(heard);
        let mut invalid = source.save_runtime();
        invalid.state_counter = u8::MAX;
        assert!(restored.restore_runtime(invalid).is_err());
    }

    fn builtin_voice_device() -> Cps2QSoundHle {
        let mut device = Cps2QSoundHle::new(Cps2QSoundProgram::Builtin, Arc::from([0x40_u8, 0xc0]));
        for _ in 0..5 {
            device.render_sample();
        }
        for (reg, value) in [
            (0x78, 0x8000),
            (1, 0),
            (2, 0x0800),
            (4, 2),
            (5, 2),
            (6, 0x4000),
        ] {
            device.write_register(reg, value);
        }
        device.write_register(0x80, DATA_PAN_TABLE + 4);
        device
    }

    #[test]
    fn builtin_state_round_trips_and_continues_identically() {
        let mut source = builtin_voice_device();
        for _ in 0..97 {
            source.render_sample();
        }
        let encoded =
            langameos_codec::serde_bridge::encode_bounded::<MAX, _>(&source.save_runtime(), MAX)
                .unwrap();
        let state =
            langameos_codec::serde_bridge::decode_exact_bounded::<MAX, QSoundState>(&encoded, MAX)
                .unwrap();
        let mut restored =
            Cps2QSoundHle::new(Cps2QSoundProgram::Builtin, Arc::from([0x40_u8, 0xc0]));
        restored.restore_runtime(state).unwrap();
        let mut heard = false;
        for _ in 0..2048 {
            let pcm = source.render_sample();
            heard |= pcm != [0, 0];
            assert_eq!(pcm, restored.render_sample());
        }
        assert!(heard);
        let reencoded =
            langameos_codec::serde_bridge::encode_bounded::<MAX, _>(&restored.save_runtime(), MAX)
                .unwrap();
        let continued =
            langameos_codec::serde_bridge::encode_bounded::<MAX, _>(&source.save_runtime(), MAX)
                .unwrap();
        assert_eq!(reencoded, continued);
    }

    #[test]
    fn state_from_one_table_source_is_rejected_by_the_other() {
        let builtin = builtin_voice_device();
        let firmware =
            Cps2QSoundDspFirmware::from_dump_bytes(&vec![0; CPS2_QSOUND_DSP_REGION_BYTES]).unwrap();
        let mut firmware_device = Cps2QSoundHle::new(firmware, Arc::from([0x40_u8, 0xc0]));
        let error = firmware_device
            .restore_runtime(builtin.save_runtime())
            .unwrap_err();
        assert!(error.contains("firmware tables"), "{error}");
        let mut builtin_device =
            Cps2QSoundHle::new(Cps2QSoundProgram::Builtin, Arc::from([0x40_u8, 0xc0]));
        let error = builtin_device
            .restore_runtime(firmware_device.save_runtime())
            .unwrap_err();
        assert!(error.contains("builtin tables"), "{error}");
        assert_ne!(
            Cps2QSoundProgram::Builtin.identity_sha256(),
            firmware_device.program_identity_sha256()
        );
    }
}

/// Opaque, serializable QSound device state for board runtimes outside this
/// crate (CPS-1 QSound). It binds the table source and the sample ROM; media
/// bytes are never part of it.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct Cps2QSoundHleState(QSoundState);

impl Cps2QSoundHle {
    pub fn export_state(&self) -> Cps2QSoundHleState {
        Cps2QSoundHleState(self.save_runtime())
    }

    /// Restores a state exported by a device with the same table source and
    /// sample ROM; anything else is rejected without mutating `self`.
    pub fn import_state(&mut self, state: Cps2QSoundHleState) -> Result<(), String> {
        self.restore_runtime(state.0)
    }

    pub(crate) fn save_runtime(&self) -> QSoundState {
        QSoundState {
            program_digest: self.program.identity_sha256(),
            sample_digest: Sha256::digest(&self.sample_rom).into(),
            data_latch: self.data_latch,
            output: self.output,
            pcm: self.pcm,
            adpcm: self.adpcm,
            pan: self.pan,
            voice_output: self.voice_output,
            echo: self.echo.clone(),
            filter: self.filter.clone(),
            alternate_filter: self.alternate_filter.clone(),
            wet: self.wet.clone(),
            dry: self.dry.clone(),
            state: self.state,
            next_state: self.next_state,
            delay_update: self.delay_update,
            state_counter: self.state_counter,
            ready: self.ready,
        }
    }
    pub(crate) fn restore_runtime(&mut self, state: QSoundState) -> Result<(), String> {
        if state.program_digest != self.program.identity_sha256() {
            return Err(format!(
                "CPS2 QSound state belongs to a different table source (this device runs {} tables)",
                self.program.mode().as_str()
            ));
        }
        if state.sample_digest != <[u8; 32]>::from(Sha256::digest(&self.sample_rom)) {
            return Err("CPS2 QSound sample ROM mismatch".into());
        }
        if !state.echo.valid_state()
            || !state.adpcm.iter().all(AdpcmVoice::valid_state)
            || !state
                .filter
                .iter()
                .chain(state.alternate_filter.iter())
                .all(Fir::valid_state)
            || !state
                .wet
                .iter()
                .chain(state.dry.iter())
                .all(Delay::valid_state)
            || state.state_counter > 5
        {
            return Err("Invalid QSound device state".into());
        }
        self.data_latch = state.data_latch;
        self.output = state.output;
        self.pcm = state.pcm;
        self.adpcm = state.adpcm;
        self.pan = state.pan;
        self.voice_output = state.voice_output;
        self.echo = state.echo;
        self.filter = state.filter;
        self.alternate_filter = state.alternate_filter;
        self.wet = state.wet;
        self.dry = state.dry;
        self.state = state.state;
        self.next_state = state.next_state;
        self.delay_update = state.delay_update;
        self.state_counter = state.state_counter;
        self.ready = state.ready;
        Ok(())
    }
}
