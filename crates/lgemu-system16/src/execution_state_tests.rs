use super::*;
use crate::mapper::tests::SYSTEM16B_STANDARD_REGIONS;
use crate::media::{System16BoardFamily, System16DipSwitches, System16SoundBanking};

fn media(family: System16BoardFamily) -> System16ProductMedia {
    let mut program_rom = vec![0; 0x40000];
    program_rom[..4].copy_from_slice(&0x00ffff00_u32.to_be_bytes());
    program_rom[4..8].copy_from_slice(&0x400_u32.to_be_bytes());
    program_rom[0x400..0x402].copy_from_slice(&[0x60, 0xfe]);
    let mut sound_rom = vec![0; 0x50000];
    // HALT; JR HALT. N7751 keeps generating DAC samples independently.
    sound_rom[..3].copy_from_slice(&[0x76, 0x18, 0xfd]);
    let mut n7751_program = vec![0; 0x400];
    // MOV A,#40h; OUTL P1,A; INC A; JMP 002h: changing DAC output.
    n7751_program[..6].copy_from_slice(&[0x23, 0x40, 0x39, 0x17, 0x04, 0x02]);
    System16ProductMedia {
        layout_id: "state-fixture".into(),
        program_set: "state-fixture",
        family,
        program_rom,
        tile_rom: vec![0x55; 0x30000],
        sprite_rom: vec![0; 0x80000],
        sound_rom,
        sound_banking: if family == System16BoardFamily::System16A {
            System16SoundBanking::Fixed
        } else {
            System16SoundBanking::Board171_5521
        },
        n7751_program,
        n7751_data: vec![0xa5; 0x8000],
        dip_switches: System16DipSwitches {
            dsw1: 0xff,
            dsw2: 0xfd,
        },
        tilemap_16b_alt: false,
        fd1094_key: Vec::new(),
        extras: Default::default(),
    }
}

fn running(media: System16ProductMedia) -> System16ExecutionProbe {
    let family = media.family;
    let mut probe = System16ExecutionProbe::new(media);
    probe.apply_main_cpu_reset().unwrap();
    if family == System16BoardFamily::System16B {
        for (i, v) in SYSTEM16B_STANDARD_REGIONS.iter().enumerate() {
            probe.bus.write8(0xfe0021 + 2 * i as u32, *v).unwrap();
        }
        probe.bus.write16(0x410e80, 0x1234).unwrap();
        probe.bus.write16(0x410e98, 0xc0).unwrap();
        probe.bus.write8(0xc40001, 0x20).unwrap();
    } else {
        probe.bus.write8(0xc40007, 0x80).unwrap();
        probe.bus.write8(0xc40003, 0x10).unwrap();
    }
    probe.bus.write16(0x840002, 0x000f).unwrap();
    probe.bus.write16(0xffc000, 0xcafe).unwrap();
    probe
}

#[test]
fn saved_board_reopens_from_disk_and_continues_both_families() {
    for family in [
        System16BoardFamily::System16A,
        System16BoardFamily::System16B,
    ] {
        let media = media(family);
        let mut original = running(media.clone());
        let mut input = System16FrameInput::default();
        input.player1.coin = true;
        original.run_frame(input).unwrap();
        assert_eq!(original.bus.read16(0xffc000).unwrap(), 0xcafe);
        if family == System16BoardFamily::System16A {
            assert!(original.audio_samples().iter().any(|s| *s != 0.0));
        } else {
            assert_ne!(original.video.latched(), Default::default());
        }
        // A mirrored PPI write remains deferred at an instruction boundary.
        if family == System16BoardFamily::System16A {
            original.bus.write8(0xc4000f, 0x80).unwrap();
        }
        let state = original.save_state().unwrap();
        assert!(state.len() < SYSTEM16_MAX_SAVE_STATE_BYTES);
        let file = std::env::temp_dir().join(format!(
            "langame-system16-{}-{:?}-{}.state",
            std::process::id(),
            family,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&file, &state).unwrap();
        let bytes = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        let mut restored = System16ExecutionProbe::new(media);
        restored.load_state(&bytes).unwrap();
        assert_eq!(
            original.save_state().unwrap(),
            restored.save_state().unwrap()
        );
        assert_eq!(original.audio_samples(), restored.audio_samples());
        assert_eq!(original.framebuffer_rgba(), restored.framebuffer_rgba());
        for frame in 0..4 {
            let mut input = System16FrameInput::default();
            input.player2.button1 = frame % 2 == 0;
            assert_eq!(
                original.run_frame(input).unwrap(),
                restored.run_frame(input).unwrap()
            );
            assert_eq!(
                original.save_state().unwrap(),
                restored.save_state().unwrap()
            );
        }
        restored.bus.write16(0xffc000, 0xbeef).unwrap();
        assert_eq!(original.bus.read16(0xffc000).unwrap(), 0xcafe);
    }
}

#[test]
fn every_media_component_and_configuration_is_bound_to_the_state() {
    let media = media(System16BoardFamily::System16A);
    let original = running(media.clone());
    let state = original.save_state().unwrap();
    let changes: [fn(&mut System16ProductMedia); 10] = [
        |m| m.program_rom[0x100] ^= 1,
        |m| m.tile_rom[0] ^= 1,
        |m| m.sprite_rom[0] ^= 1,
        |m| m.sound_rom[0] ^= 1,
        |m| m.n7751_program[0] ^= 1,
        |m| m.n7751_data[0] ^= 1,
        |m| m.layout_id.push('x'),
        |m| m.program_set = "other-revision",
        |m| m.dip_switches.dsw1 ^= 1,
        |m| m.sound_banking = System16SoundBanking::Board171_5521,
    ];
    for change in changes {
        let mut other_media = media.clone();
        change(&mut other_media);
        let mut other = System16ExecutionProbe::new(other_media);
        let before = other.save_state().unwrap();
        assert!(other.load_state(&state).unwrap_err().contains("media"));
        assert_eq!(before, other.save_state().unwrap());
    }
}

#[test]
fn malformed_or_wrong_schema_state_does_not_modify_live_machine() {
    let mut probe = running(media(System16BoardFamily::System16A));
    probe.run_frame(System16FrameInput::default()).unwrap();
    let before = probe.save_state().unwrap();
    let mut wrong_version = before.clone();
    // Format 1 predates the System 18 family variant (format 2).
    wrong_version[12] = 1;
    let mut bad_hash = before.clone();
    *bad_hash.last_mut().unwrap() ^= 1;
    let mut bad_magic = before.clone();
    bad_magic[0] ^= 1;
    let mut candidate: System16ExecutionProbe = FORMAT
        .decode_serde::<MAX_PAYLOAD_BYTES, _>(&before)
        .unwrap();
    candidate.framebuffer_rgba.pop();
    let invalid_geometry = FORMAT
        .encode_serde::<MAX_PAYLOAD_BYTES, _>(&candidate)
        .unwrap();
    for invalid in [
        vec![],
        before[..before.len() - 1].to_vec(),
        wrong_version,
        bad_hash,
        bad_magic,
        invalid_geometry,
        vec![0; SYSTEM16_MAX_SAVE_STATE_BYTES + 1],
    ] {
        assert!(probe.load_state(&invalid).is_err());
        assert_eq!(probe.save_state().unwrap(), before);
    }
}

#[test]
fn decoded_device_failure_is_transactional_after_other_components_stage() {
    let mut probe = running(media(System16BoardFamily::System16A));
    probe.run_frame(System16FrameInput::default()).unwrap();
    let before = probe.save_state().unwrap();
    let mut candidate: System16ExecutionProbe = FORMAT
        .decode_serde::<MAX_PAYLOAD_BYTES, _>(&before)
        .unwrap();
    candidate.sound_board = System16SoundBoard::new(&media(System16BoardFamily::System16B));
    candidate.main_cpu.d[0] = 0xdeadbeef;
    let invalid = FORMAT
        .encode_serde::<MAX_PAYLOAD_BYTES, _>(&candidate)
        .unwrap();
    assert!(probe.load_state(&invalid).is_err());
    assert_eq!(probe.save_state().unwrap(), before);
}
