use super::*;

impl System16SoundBoard {
    pub(crate) fn restore_media(&mut self, runtime: &Self) -> Result<(), String> {
        self.cpu.state().validate_runtime_state()?;
        runtime.z80_frame.validate_state(&self.z80_frame)?;
        runtime.sample_frame.validate_state(&self.sample_frame)?;
        runtime.ym_clock.validate_state(&self.ym_clock)?;
        runtime.upd7759_clock.validate_state(&self.upd7759_clock)?;
        runtime.n7751_clock.validate_state(&self.n7751_clock)?;
        // The longest legal Z80 step is bounded by the core's u16 timing
        // result. A real frame consumes <84k clocks and <=735 samples.
        if self.frame_budget > 84_000
            || self.frame_cycles > 84_000 + u64::from(u16::MAX)
            || self.cycle_overrun > u64::from(u16::MAX)
            || self.frame_samples > 735
            || self.audio.len() > 735
            || self.source_audio.len() > 735
            || self
                .audio
                .iter()
                .chain(&self.source_audio)
                .any(|v| !v.is_finite())
            || self.frame_latch_reads > self.bus.latch_reads
            || self.frame_ym_writes > self.bus.ym_register_writes
        {
            return Err("System16 sound state has invalid frame cursor, counters or PCM".into());
        }
        self.bus.ym_frame.validate_state(self.frame_samples)?;
        self.bus.restore_media(&runtime.bus)?;
        Ok(())
    }
}

// System16Error includes media-loader variants with static ROM names. Only
// SoundCpuStep is a runtime fault that can be stored by System16SoundBoard.
pub(super) mod fault {
    use crate::error::System16Error;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(
        value: &Option<System16Error>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            None => Option::<&str>::None.serialize(serializer),
            Some(System16Error::SoundCpuStep { reason }) => {
                Some(reason.as_str()).serialize(serializer)
            }
            Some(_) => Err(serde::ser::Error::custom(
                "unsupported System16 runtime fault",
            )),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<System16Error>, D::Error> {
        let reason = Option::<String>::deserialize(deserializer)?;
        if reason.as_ref().is_some_and(|s| s.len() > 4096) {
            return Err(serde::de::Error::custom(
                "System16 sound fault exceeds limit",
            ));
        }
        Ok(reason.map(|reason| System16Error::SoundCpuStep { reason }))
    }
}

pub(super) mod ram {
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &[u8; 0x800], serializer: S) -> Result<S::Ok, S::Error> {
        langameos_codec::serde_array::serialize(value, serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Box<[u8; 0x800]>, D::Error> {
        langameos_codec::serde_array::deserialize(deserializer).map(Box::new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::System16SoundBanking;
    use langameos_codec::serde_bridge::{decode_exact_bounded, encode_bounded};
    const LIMIT: usize = 1024 * 1024;

    fn board(family: System16BoardFamily) -> System16SoundBoard {
        let mut program = vec![0; 0x70];
        program[0] = 0x76;
        if family == System16BoardFamily::System16B {
            program[..17].copy_from_slice(&[
                0x31, 0x00, 0x00, 0x21, 0x00, 0x80, 0x3e, 0x40, 0xd3, 0x40, 0x3e, 0xc0, 0xd3, 0x40,
                0x76, 0x18, 0xfd,
            ]);
            program[0x66..0x6e].copy_from_slice(&[0xf5, 0x7e, 0xd3, 0x80, 0x23, 0xf1, 0xed, 0x45]);
        }
        let mut board = super::super::tests::board_with_n7751(
            family,
            if family == System16BoardFamily::System16A {
                System16SoundBanking::Fixed
            } else {
                System16SoundBanking::Board171_5521
            },
            0x50000,
            &program,
            &[0x23, 0x40, 0x39, 0x17, 0x04, 0x02],
        );
        let stream = [0xff, 0, 0x12, 0x34, 0, 0x8f, 0xff];
        let rom = std::sync::Arc::get_mut(&mut board.bus.rom).unwrap();
        rom[0x10000..0x10007].copy_from_slice(&stream);
        rom[0x10007..0x10087].fill(0x77);
        board
    }

    fn encode(board: &System16SoundBoard) -> Vec<u8> {
        encode_bounded::<LIMIT, _>(board, LIMIT).unwrap()
    }

    #[test]
    fn sound_state_preserves_partial_frame_cursors_pending_voice_and_pcm() {
        for family in [
            System16BoardFamily::System16A,
            System16BoardFamily::System16B,
        ] {
            let mut original = board(family);
            original.bus.ym.write(0x20, 0xc7);
            original.bus.ym.write(0x28, 0x4a);
            original.bus.ym.write(0x40, 1);
            original.bus.ym.write(0x80, 0x1f);
            original.begin_frame();
            original.run_until(1, 4);
            original
                .bus
                .ym_frame
                .write(&mut original.bus.ym, 0x08, 0x08);
            if let Some(voice) = &original.bus.n7751 {
                assert!(voice.pending_samples() > 0);
            } else {
                assert!(original.bus.upd7759.drq_assertion_count() > 0);
            }
            let bytes = encode(&original);
            let mut restored: System16SoundBoard =
                decode_exact_bounded::<LIMIT, _>(&bytes, LIMIT).unwrap();
            restored.restore_media(&board(family)).unwrap();
            assert_eq!(bytes, encode(&restored));
            assert_eq!(original.finish_frame(), restored.finish_frame());
            assert!(original.audio_samples().iter().any(|v| *v != 0.0));
            assert_eq!(original.audio_samples(), restored.audio_samples());
            for _ in 0..3 {
                original.begin_frame();
                restored.begin_frame();
                assert_eq!(original.finish_frame(), restored.finish_frame());
                assert_eq!(encode(&original), encode(&restored));
            }
        }
    }

    #[test]
    fn sound_state_rejects_invalid_cursors_counters_and_sample_data() {
        let runtime = board(System16BoardFamily::System16A);
        let corruptions: [fn(&mut System16SoundBoard); 5] = [
            |s| s.frame_cycles = u64::MAX,
            |s| s.frame_samples = 736,
            |s| s.frame_latch_reads = 1,
            |s| s.audio.push(f32::NAN),
            |s| s.bus.bank_base = usize::MAX,
        ];
        for corrupt in corruptions {
            let mut candidate = runtime.clone();
            corrupt(&mut candidate);
            assert!(candidate.restore_media(&runtime).is_err());
        }
    }
}
