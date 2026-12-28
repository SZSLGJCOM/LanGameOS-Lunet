//! Portable machine state. Immutable cartridge and firmware bytes stay on the
//! receiving machine; their combined digest is required before any replacement.
use super::*;
use langameos_codec::ArtifactFormat;
use serde::{Deserialize, Serialize};

pub const NEOGEO_STATE_MAX_BYTES: usize = 8 * 1024 * 1024;
/// `LGNEOST1` local save payload version (`langameos.neogeo.state.v6`). v5 replaced the f64
/// YM2610 FM envelope with ymfm's integer envelope, SSG-EG and LFO state; v6 replaced the f64
/// operator output with ymfm's log-sin / power tables and two-sample operator-1 feedback, and
/// latches the 0xa4 / 0xac frequency high bytes. v4 and v5 saves are rejected by the format
/// version check.
pub const NEOGEO_STATE_SCHEMA_VERSION: u32 = 6;
const FORMAT: ArtifactFormat = ArtifactFormat::new(
    *b"LGNEOST1",
    NEOGEO_STATE_SCHEMA_VERSION,
    NEOGEO_STATE_MAX_BYTES,
);
/// `LGNEORS1` room-digest image version (`langameos.neogeo.room-state.v3`): the `LGNEOST1` v6
/// fields without the presentation framebuffer. It is digested by room peers, never loaded.
pub const NEOGEO_ROOM_STATE_SCHEMA_VERSION: u32 = 3;
const ROOM_FORMAT: ArtifactFormat = ArtifactFormat::new(
    *b"LGNEORS1",
    NEOGEO_ROOM_STATE_SCHEMA_VERSION,
    NEOGEO_STATE_MAX_BYTES,
);

#[derive(Serialize, Deserialize)]
struct State {
    media: [u8; 32],
    main_cpu: Cpu68000Lite,
    main_bus: crate::main_cpu::MainBusState,
    main_cpu_reset_applied: bool,
    audio_cpu: Z80Cpu,
    audio_bus: crate::audio_cpu::AudioBusState,
    audio_nmi_line_high: bool,
    latches: [u16; 8],
    frame: u64,
    total_main_cycles: u64,
    audio_cycle_debt: u32,
    main_cycle_debt: u64,
    pixel_clock_phase: u64,
    #[serde(
        deserialize_with = "langameos_codec::serde_bounded::vec::<_, _, MVS_PRODUCT_FRAME_RGBA_BYTES>"
    )]
    framebuffer: Vec<u8>,
    watchdog: crate::watchdog::NeoGeoMvsWatchdog,
}

impl NeoGeoMvsExecutionProbe {
    pub fn save_state(&self) -> Result<Vec<u8>, String> {
        FORMAT
            .encode_serde::<NEOGEO_STATE_MAX_BYTES, _>(
                &self.capture_state(self.framebuffer_rgba.clone()),
            )
            .map_err(|error| format!("Encode NeoGeo state: {error}"))
    }

    /// Core emulation state for room digests: every `save_state` field except the composed
    /// framebuffer, so a frame re-simulated without presentation digests like a rendered one.
    pub fn save_room_state(&self) -> Result<Vec<u8>, String> {
        ROOM_FORMAT
            .encode_serde::<NEOGEO_STATE_MAX_BYTES, _>(&self.capture_state(Vec::new()))
            .map_err(|error| format!("Encode NeoGeo room state: {error}"))
    }

    fn capture_state(&self, framebuffer: Vec<u8>) -> State {
        State {
            media: *self.wiring.media().identity_sha256(),
            main_cpu: self.main_cpu.clone(),
            main_bus: self.main_bus.save_runtime(),
            main_cpu_reset_applied: self.main_cpu_reset_applied,
            audio_cpu: self.audio_cpu.clone(),
            audio_bus: self.audio_bus.save_runtime(),
            audio_nmi_line_high: self.audio_nmi_line_high,
            latches: self.wiring.runtime_latches(),
            frame: self.frame,
            total_main_cycles: self.total_main_cycles,
            audio_cycle_debt: self.audio_cycle_debt,
            main_cycle_debt: self.main_cycle_debt,
            pixel_clock_phase: self.pixel_clock_phase,
            framebuffer,
            watchdog: self.watchdog,
        }
    }

    pub fn load_state(&mut self, bytes: &[u8]) -> Result<(), String> {
        let state: State = FORMAT
            .decode_serde::<NEOGEO_STATE_MAX_BYTES, _>(bytes)
            .map_err(|error| format!("Decode NeoGeo state: {error}"))?;
        self.restore_state(state)
    }

    fn restore_state(&mut self, state: State) -> Result<(), String> {
        if state.media != *self.wiring.media().identity_sha256() {
            return Err("NeoGeo state cartridge/firmware mismatch".to_owned());
        }
        if state.framebuffer.len() != MVS_PRODUCT_FRAME_RGBA_BYTES
            || state.audio_cycle_debt > 64
            || state.main_cycle_debt > 256
            || state.pixel_clock_phase > 1
            || !state.watchdog.valid_state()
        {
            return Err("Invalid NeoGeo frame/timing state".to_owned());
        }
        state.audio_cpu.state().validate_runtime_state()?;
        let mut candidate = self.clone();
        candidate.main_bus.restore_runtime(state.main_bus)?;
        candidate.audio_bus.restore_runtime(state.audio_bus)?;
        candidate.wiring.restore_runtime_latches(state.latches)?;
        candidate.main_cpu = state.main_cpu;
        candidate.main_cpu_reset_applied = state.main_cpu_reset_applied;
        candidate.audio_cpu = state.audio_cpu;
        candidate.audio_nmi_line_high = state.audio_nmi_line_high;
        candidate.frame = state.frame;
        candidate.total_main_cycles = state.total_main_cycles;
        candidate.audio_cycle_debt = state.audio_cycle_debt;
        candidate.main_cycle_debt = state.main_cycle_debt;
        candidate.pixel_clock_phase = state.pixel_clock_phase;
        candidate.framebuffer_rgba = state.framebuffer;
        candidate.watchdog = state.watchdog;
        *self = candidate;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn machine() -> NeoGeoMvsExecutionProbe {
        super::super::audio_tests::probe(&[
            0x3e, 0, 0xd3, 4, 0x3e, 60, 0xd3, 5, 0x3e, 7, 0xd3, 4, 0x3e, 0x3e, 0xd3, 5, 0x3e, 8,
            0xd3, 4, 0x3e, 15, 0xd3, 5, 0x76,
        ])
    }
    struct TempState(std::path::PathBuf);

    impl Drop for TempState {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    #[test]
    fn persistent_state_recreates_machine_and_continues_pcm() {
        let mut source = machine();
        for _ in 0..300 {
            source.step_audio_cpu().unwrap();
        }
        source.main_cpu.d[7] = 0x12345678;
        source.wiring.publish_audio_command(0x42);
        let bytes = source.save_state().unwrap();
        use std::io::Write;
        let path = std::env::temp_dir().join(format!(
            "langame-neogeo-state-{}-{}.bin",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .unwrap();
        let guard = TempState(path);
        file.write_all(&bytes).unwrap();
        file.sync_all().unwrap();
        drop(file);
        let mut restored = machine();
        restored
            .load_state(&std::fs::read(&guard.0).unwrap())
            .unwrap();
        assert_eq!(restored.save_state().unwrap(), bytes);
        assert_eq!(restored.main_cpu.d[7], 0x12345678);
        for _ in 0..1000 {
            assert_eq!(
                source.step_audio_cpu().unwrap(),
                restored.step_audio_cpu().unwrap()
            );
        }
        let pcm = source.drain_audio_samples();
        assert!(pcm.iter().any(|sample| *sample != 0.0));
        assert_eq!(pcm, restored.drain_audio_samples());
        assert_eq!(source.save_state().unwrap(), restored.save_state().unwrap());
    }
    #[test]
    fn room_image_omits_the_framebuffer_and_ignores_headless_frames() {
        let mut rendered = machine();
        rendered.apply_main_cpu_reset().unwrap();
        let mut headless = rendered.clone();
        for frame in 0..3 {
            rendered.run_frame().unwrap();
            if frame == 2 {
                headless.run_frame().unwrap();
            } else {
                headless.run_frame_without_presentation().unwrap();
            }
            assert_eq!(
                rendered.save_room_state().unwrap(),
                headless.save_room_state().unwrap(),
                "frame {frame}"
            );
            assert_eq!(
                rendered.drain_audio_samples(),
                headless.drain_audio_samples()
            );
        }
        assert_eq!(rendered.framebuffer_rgba, headless.framebuffer_rgba);
        assert_eq!(
            rendered.save_state().unwrap(),
            headless.save_state().unwrap()
        );
        let room = rendered.save_room_state().unwrap();
        let image: State = ROOM_FORMAT
            .decode_serde::<NEOGEO_STATE_MAX_BYTES, _>(&room)
            .unwrap();
        assert!(image.framebuffer.is_empty());
        rendered.framebuffer_rgba.fill(0x5a);
        assert_eq!(rendered.save_room_state().unwrap(), room);
        assert_ne!(
            rendered.save_state().unwrap(),
            headless.save_state().unwrap()
        );
        assert!(headless.load_state(&room).is_err());
    }
    #[test]
    fn invalid_or_foreign_state_never_changes_the_live_machine() {
        let mut live = machine();
        let before = live.save_state().unwrap();
        for invalid in [
            vec![],
            before[..before.len() - 1].to_vec(),
            {
                let mut b = before.clone();
                b[12] ^= 1;
                b
            },
            {
                let mut b = before.clone();
                *b.last_mut().unwrap() ^= 1;
                b
            },
        ] {
            assert!(live.load_state(&invalid).is_err());
            assert_eq!(live.save_state().unwrap(), before);
        }
        for kind in 0..4 {
            let mut state: State = FORMAT
                .decode_serde::<NEOGEO_STATE_MAX_BYTES, _>(&before)
                .unwrap();
            match kind {
                0 => state.media[0] ^= 1,
                1 => state.audio_cycle_debt = u32::MAX,
                2 => state.latches[0] = u16::MAX,
                _ => state.framebuffer.clear(),
            }
            let invalid = FORMAT
                .encode_serde::<NEOGEO_STATE_MAX_BYTES, _>(&state)
                .unwrap();
            assert!(live.load_state(&invalid).is_err());
            assert_eq!(live.save_state().unwrap(), before);
        }
    }
    #[test]
    fn previous_v4_and_v5_saves_are_rejected_without_mutation() {
        let mut live = machine();
        let before = live.save_state().unwrap();
        let state: State = FORMAT
            .decode_serde::<NEOGEO_STATE_MAX_BYTES, _>(&before)
            .unwrap();
        for version in [4, 5] {
            let old = ArtifactFormat::new(*b"LGNEOST1", version, NEOGEO_STATE_MAX_BYTES)
                .encode_serde::<NEOGEO_STATE_MAX_BYTES, _>(&state)
                .unwrap();
            assert!(live.load_state(&old).is_err(), "v{version}");
            assert_eq!(live.save_state().unwrap(), before);
        }
        assert_eq!(NEOGEO_STATE_SCHEMA_VERSION, 6);
        assert_eq!(NEOGEO_ROOM_STATE_SCHEMA_VERSION, 3);
    }
    #[test]
    fn distinct_rom_and_firmware_are_rejected_without_mutation() {
        use crate::{
            MVS_AUDIO_BIOS_VISIBLE_BYTES, MVS_MAIN_BIOS_VISIBLE_BYTES, NeoGeoMvsBoardWiring,
            NeoGeoMvsExecutableMedia,
        };
        let mut live = machine();
        let before = live.save_state().unwrap();
        let foreign_rom = super::super::audio_tests::probe(&[0x76])
            .save_state()
            .unwrap();
        assert!(
            live.load_state(&foreign_rom)
                .unwrap_err()
                .contains("mismatch")
        );
        assert_eq!(live.save_state().unwrap(), before);
        let media = live.wiring.media();
        let mut bios = media.main_bios_shared().unwrap().to_vec();
        bios[MVS_MAIN_BIOS_VISIBLE_BYTES - 1] ^= 1;
        let changed = NeoGeoMvsExecutableMedia::synthetic(
            media.main_program_shared().unwrap().to_vec(),
            media.audio_program_shared().unwrap().to_vec(),
            bios,
            vec![0; MVS_AUDIO_BIOS_VISIBLE_BYTES],
        )
        .unwrap();
        let foreign = NeoGeoMvsExecutionProbe::new(NeoGeoMvsBoardWiring::new(changed))
            .unwrap()
            .save_state()
            .unwrap();
        assert!(live.load_state(&foreign).unwrap_err().contains("mismatch"));
        assert_eq!(live.save_state().unwrap(), before);
    }
}
