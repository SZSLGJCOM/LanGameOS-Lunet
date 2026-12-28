use super::*;
use crate::regions::Cps2ProgramProtection;
use std::sync::Arc;

fn media() -> Cps2BoardMedia {
    let mut main = vec![0; 0x400];
    main[..4].copy_from_slice(&0x00ff_fff0_u32.to_be_bytes());
    main[4..8].copy_from_slice(&0x100_u32.to_be_bytes());
    main[0x100..0x104].copy_from_slice(&[0x4e, 0x72, 0x27, 0]);
    let mut audio = vec![0; 0x14000];
    audio[..6].copy_from_slice(&[0x3e, 0x55, 0x32, 1, 0xc0, 0x76]);
    Cps2BoardMedia {
        selected_set_id: "state-fixture".into(),
        program_protection: Cps2ProgramProtection::PlaintextOpcodes,
        main_cpu_data: main.clone().into(),
        main_cpu_opcodes: Some(main.into()),
        graphics: vec![0; 0x200000].into(),
        audio_cpu: audio.into(),
        qsound_samples: Arc::from([0x40]),
        identity_sha256: [0x29; 32],
    }
}
fn machine(media: &Cps2BoardMedia, firmware_byte: u8) -> Cps2MainAudioExecutionProbe {
    let firmware = Cps2QSoundDspFirmware::from_dump_bytes(&vec![
        firmware_byte;
        crate::CPS2_QSOUND_DSP_REGION_BYTES
    ])
    .unwrap();
    Cps2MainAudioExecutionProbe::new_with_input_layout_and_qsound_firmware(
        media,
        Cps2InputLayout::TwoPlayerSixButtons,
        firmware,
    )
    .unwrap()
}
fn step(
    machine: &mut Cps2MainAudioExecutionProbe,
) -> (Cps2MainAudioExecutionProbeSummary, Vec<[i16; 2]>) {
    let mut pcm = vec![[0; 2]; machine.next_qsound_frame_plan().unwrap().sample_frames];
    (
        machine
            .run_frame_with_qsound_output(Cps2ExecutionProbeInput::default(), &mut pcm)
            .unwrap(),
        pcm,
    )
}
struct TempState(std::path::PathBuf);
impl TempState {
    fn write(bytes: &[u8]) -> Self {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!(
            "langame-cps2-state-{}-{}.bin",
            std::process::id(),
            rand::random::<u64>()
        ));
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .unwrap();
        let guard = Self(path);
        file.write_all(bytes).unwrap();
        file.sync_all().unwrap();
        guard
    }
}
impl Drop for TempState {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn step_presented(
    machine: &mut Cps2MainAudioExecutionProbe,
    presentation: Cps2FramePresentation,
) -> Vec<[i16; 2]> {
    let mut pcm = vec![[0; 2]; machine.next_qsound_frame_plan().unwrap().sample_frames];
    machine
        .run_frame_with_qsound_output_and_presentation(
            Cps2ExecutionProbeInput::default(),
            &mut pcm,
            presentation,
        )
        .unwrap();
    pcm
}

#[test]
fn headless_frames_leave_the_room_image_and_pcm_of_rendered_frames() {
    let media = media();
    let mut rendered = machine(&media, 0);
    let mut headless = machine(&media, 0);
    for frame in 0..4 {
        let presentation = if frame == 3 {
            Cps2FramePresentation::Compose
        } else {
            Cps2FramePresentation::Skip
        };
        assert_eq!(
            step_presented(&mut rendered, Cps2FramePresentation::Compose),
            step_presented(&mut headless, presentation),
            "frame {frame} PCM"
        );
        assert_eq!(
            rendered.save_room_state().unwrap(),
            headless.save_room_state().unwrap(),
            "frame {frame} room image"
        );
    }
    assert_eq!(
        rendered.main_cpu.output().rgba,
        headless.main_cpu.output().rgba
    );
    assert_eq!(
        rendered.save_state().unwrap(),
        headless.save_state().unwrap()
    );
    let room = rendered.save_room_state().unwrap();
    assert_eq!(&room[..8], b"LGCPS2R1");
    assert!(headless.load_state(&room).is_err());
}

#[test]
fn persistent_state_disk_rebuild_preserves_shared_ram_raster_and_clock() {
    let media = media();
    let mut source = machine(&media, 0);
    step(&mut source);
    source.main_audio_qsound_ram.write(9, 0xa6);
    let bytes = source.save_state().unwrap();
    let file = TempState::write(&bytes);
    let mut restored = machine(&media, 0);
    restored
        .load_state(&std::fs::read(&file.0).unwrap())
        .unwrap();
    assert_eq!(restored.save_state().unwrap(), bytes);
    assert_eq!(restored.main_audio_qsound_ram_byte(9), Some(0xa6));
    for _ in 0..4 {
        assert_eq!(step(&mut source), step(&mut restored));
        assert_eq!(
            source.main_cpu.output().rgba,
            restored.main_cpu.output().rgba
        );
    }
    assert_eq!(restored.save_state().unwrap(), source.save_state().unwrap());
    restored.main_audio_qsound_ram.write(9, 0x71);
    assert_eq!(source.main_audio_qsound_ram_byte(9), Some(0xa6));
}

#[test]
fn persistence_rejects_corruption_and_foreign_media_without_mutation() {
    let media = media();
    let mut live = machine(&media, 0);
    step(&mut live);
    let before = live.save_state().unwrap();
    for bad in [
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
        assert!(live.load_state(&bad).is_err());
        assert_eq!(live.save_state().unwrap(), before);
    }
    let other_firmware = machine(&media, 1).save_state().unwrap();
    let mut other_media = media.clone();
    other_media.identity_sha256[0] ^= 1;
    let other_identity = machine(&other_media, 0).save_state().unwrap();
    let mut rom = media.main_cpu_data.to_vec();
    rom[0x200] ^= 1;
    other_media = media.clone();
    other_media.main_cpu_data = rom.into();
    let other_rom = machine(&other_media, 0).save_state().unwrap();
    for bad in [other_firmware, other_identity, other_rom] {
        assert!(live.load_state(&bad).is_err());
        assert_eq!(live.save_state().unwrap(), before);
    }
    let mut invalid: State = FORMAT
        .decode_serde::<CPS2_STATE_MAX_BYTES, _>(&before)
        .unwrap();
    invalid.fault_reason = Some(Fault { bytes: vec![0xff] });
    invalid.shared_ram[9] = 1;
    let bad = FORMAT
        .encode_serde::<CPS2_STATE_MAX_BYTES, _>(&invalid)
        .unwrap();
    assert!(live.load_state(&bad).is_err());
    assert_eq!(live.save_state().unwrap(), before);
}

#[test]
fn persistence_rejects_older_state_versions_with_an_explicit_error_without_mutation() {
    assert_eq!(CPS2_STATE_SCHEMA_VERSION, 2);
    let media = media();
    let mut live = machine(&media, 0);
    step(&mut live);
    let before = live.save_state().unwrap();
    assert_eq!(
        &before[12..16],
        &2u32.to_le_bytes(),
        "header carries schema version 2"
    );
    for old in [0u32, 1, 3] {
        let mut stale = before.clone();
        stale[12..16].copy_from_slice(&old.to_le_bytes());
        let error = live.load_state(&stale).unwrap_err();
        assert!(
            error.contains(&format!("Unsupported CPS2 state version {old}"))
                && error.contains("version 2"),
            "unexpected error: {error}"
        );
        assert_eq!(
            live.save_state().unwrap(),
            before,
            "a rejected load must not mutate state"
        );
    }
    // A payload written under a version-1 header is rejected by version before any
    // field is decoded, so a v1 BusState layout can never be misread as v2.
    let v1 = ArtifactFormat::new(*b"LGCPS2S1", 1, CPS2_STATE_MAX_BYTES);
    let state: State = FORMAT
        .decode_serde::<CPS2_STATE_MAX_BYTES, _>(&before)
        .unwrap();
    let legacy = v1.encode_serde::<CPS2_STATE_MAX_BYTES, _>(&state).unwrap();
    let error = live.load_state(&legacy).unwrap_err();
    assert!(
        error.contains("Unsupported CPS2 state version 1"),
        "unexpected error: {error}"
    );
    assert_eq!(live.save_state().unwrap(), before);
    live.load_state(&before).unwrap();
}
