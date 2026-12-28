use super::*;
use crate::*;
use arcade_set_media::{ResolvedArcadeSet, ResolvedRom};

fn fixture(identity: u8) -> Cps3NoCdResearchSession {
    let member = |path: &str| Cps3ArchiveMember::new("state_fixture", path).unwrap();
    let location = |slot, lane| Cps3SimmLocation::new(slot, lane).unwrap();
    let mut boot = vec![0; 64];
    boot[..4].copy_from_slice(&0x20u32.to_be_bytes());
    boot[4..8].copy_from_slice(&0x0208_0000u32.to_be_bytes());
    // ADD #1,R0; BRA back to ADD; NOP (delay slot).
    boot[0x20..0x26].copy_from_slice(&[0x70, 0x01, 0xaf, 0xfd, 0x00, 0x09]);
    let rom = |path: &str, bytes: Vec<u8>| ResolvedRom {
        id: path.to_owned(),
        bytes,
        sha256: "self-authored-fixture".to_owned(),
        crc32: 0,
        source_archive_id: "state_fixture".to_owned(),
        source_member_path: path.to_owned(),
    };
    let mut roms = vec![rom("boot", boot)];
    let mut lanes = Vec::new();
    for lane in 0..4 {
        let path = format!("simm1.{lane}");
        lanes.push(Cps3SimmLaneMember::new(location(1, lane), member(&path)));
        roms.push(rom(
            &path,
            vec![0xff; crate::program_flash::CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN],
        ));
    }
    for lane in 0..2 {
        let path = format!("simm3.{lane}");
        lanes.push(Cps3SimmLaneMember::new(location(3, lane), member(&path)));
        roms.push(rom(
            &path,
            (0..4096)
                .map(|index| ((index * 7 + lane as usize) % 63 + 1) as u8)
                .collect(),
        ));
    }
    let media = Cps3InstalledMedia::from_resolved_set(
        ResolvedArcadeSet {
            selected_set_id: "state_fixture".to_owned(),
            board_id: "capcom_cps3".to_owned(),
            roms,
            disks: Vec::new(),
            content_identity_sha256: [identity; 32],
        },
        &Cps3InstalledMediaManifest::preinstalled(member("boot"), lanes),
    )
    .unwrap();
    let profile = Cps3SecurityProfile::new(
        Cps3SecurityKey::new(0, 0),
        Cps3SecurityRange::new(
            Cps3SecurityDevice::BootFlash,
            0,
            64,
            Cps3SecurityTransform::Raw,
        )
        .unwrap(),
        Cps3SecuritySimmRange::new(
            Cps3SecurityRange::new(
                Cps3SecurityDevice::Simm1,
                CPS3_SIMM1_BASE_ADDRESS,
                8 * 1024 * 1024,
                Cps3SecurityTransform::Raw,
            )
            .unwrap(),
            [
                location(1, 0),
                location(1, 1),
                location(1, 2),
                location(1, 3),
            ],
        )
        .unwrap(),
        None,
    )
    .unwrap();
    let views = profile
        .prepare_program_flash_views(media)
        .unwrap()
        .with_graphics_simm_sources(vec![Cps3GraphicsSimmPairMapping::new(
            0,
            location(3, 0),
            location(3, 1),
        )])
        .unwrap();
    let mut board = Cps3MainCpuBoard::from_program_views(
        views,
        Cps3WritableRam::new(0x0200_0000, 0x80000).unwrap(),
        Sh2Endianness::Big,
    )
    .unwrap();
    board.reset_from_boot_vectors().unwrap();
    Cps3NoCdResearchSession::from_prepared_board("state_fixture.v1", "state_fixture", board)
}

fn write32(session: &mut Cps3NoCdResearchSession, address: u32, value: u32) {
    session
        .board
        .poke_bus_u16(address, (value >> 16) as u16)
        .unwrap();
    session
        .board
        .poke_bus_u16(address + 2, value as u16)
        .unwrap();
}

fn program_flash_arm(session: &mut Cps3NoCdResearchSession) {
    for (offset, value) in [(0x555, 0xaa), (0x2aa, 0x55), (0x555, 0xa0)] {
        session
            .board
            .poke_ram_byte(CPS3_SIMM1_BASE_ADDRESS + offset * 4, value)
            .unwrap();
    }
}

fn graphics_flash_arm(session: &mut Cps3NoCdResearchSession) {
    for (offset, value) in [(0x555, 0xaa), (0x2aa, 0x55), (0x555, 0xa0)] {
        session
            .board
            .poke_ram_byte(CPS3_GRAPHICS_FLASH_BASE_ADDRESS + offset * 2, value)
            .unwrap();
    }
}

fn seed_devices(session: &mut Cps3NoCdResearchSession) {
    session.board.poke_ram_byte(0x0200_0003, 0x67).unwrap();
    session
        .board
        .poke_ram_byte(CPS3_FRAM_BASE_ADDRESS + 7, 0x84)
        .unwrap();
    session
        .board
        .poke_ram_byte(CPS3_CACHE_RAM_BASE_ADDRESS + 2, 0x09)
        .unwrap();
    write32(session, CPS3_EEPROM_BASE_ADDRESS + 0x80, 0x1234_5678);
    for (offset, value) in [
        (0, 0x0001_0002),
        (4, (7 << 16) | 998),
        (16, 0x8000_0000),
        (32, 0),
        (36, 0),
        (40, (15 << 24) | (15 << 16) | (1 << 2) | 1),
    ] {
        write32(session, CPS3_SPRITE_RAM_BASE_ADDRESS + offset, value);
    }
    session
        .board
        .poke_ram_byte(CPS3_CHARACTER_RAM_WINDOW_BASE_ADDRESS + 3, 1)
        .unwrap();
    session
        .board
        .poke_bus_u16(CPS3_COLOUR_RAM_BASE_ADDRESS + 2, 0x7c00)
        .unwrap();
    session
        .board
        .poke_bus_u16(CPS3_PPU_SPRITE_LIST_DMA_CONTROL_ADDRESS + 2, 9)
        .unwrap();
    session
        .board
        .poke_bus_u16(CPS3_PPU_SPRITE_LIST_DMA_CONTROL_ADDRESS + 2, 8)
        .unwrap();
    // Loop an audible sample range with a fractional pitch increment.
    for (register, value) in [
        (1, 0x0000_0040),
        (2, 1),
        (3, 0x1801_0000),
        (4, 0x40),
        (5, 0x0010_0040),
        (7, 0x0100_0200),
    ] {
        write32(session, CPS3_SOUND_BASE_ADDRESS + register * 4, value);
    }
    session
        .board
        .poke_bus_u16(CPS3_SOUND_KEY_ADDRESS, 1)
        .unwrap();
    program_flash_arm(session);
    session
        .board
        .poke_ram_byte(CPS3_SIMM1_BASE_ADDRESS + 4 * 0x100, 0x53)
        .unwrap();
    graphics_flash_arm(session);
    session
        .board
        .poke_ram_byte(CPS3_GRAPHICS_FLASH_BASE_ADDRESS + 2 * 0x100, 0)
        .unwrap();
}

#[test]
fn state_disk_roundtrip_rebuilds_cpu_frame_pcm_and_flash_continuation() {
    let mut original = fixture(0x71);
    seed_devices(&mut original);
    original.run_frame(Cps3CabinetInput::default()).unwrap();
    assert!(
        original
            .rgba_framebuffer()
            .unwrap()
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[..3] != [0, 0, 0])
    );
    assert!(
        original
            .stereo_audio_i16()
            .unwrap()
            .iter()
            .any(|sample| *sample != 0)
    );
    // Capture in the middle of a flash command and a CPU delay slot, with nonzero clock residue.
    program_flash_arm(&mut original);
    graphics_flash_arm(&mut original);
    for _ in 0..3 {
        if original.board.cpu().pending_branch_target().is_some() {
            break;
        }
        original.step(Cps3CabinetInput::default(), 1).unwrap();
    }
    assert!(original.board.cpu().pending_branch_target().is_some());
    let bytes = original.save_state().unwrap();
    assert!(bytes.len() < CPS3_MAX_STATE_BYTES);
    let path = std::env::temp_dir().join(format!(
        "langameos-cps3-state-{}-{}.bin",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::write(&path, &bytes).unwrap();
    let disk = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let mut restored = fixture(0x71);
    restored.load_state(&disk).unwrap();
    assert_eq!(
        original.save_state().unwrap(),
        restored.save_state().unwrap()
    );
    for session in [&mut original, &mut restored] {
        session
            .board
            .poke_ram_byte(CPS3_SIMM1_BASE_ADDRESS + 4 * 0x104, 0x35)
            .unwrap();
        session
            .board
            .poke_ram_byte(CPS3_GRAPHICS_FLASH_BASE_ADDRESS + 2 * 0x104, 0)
            .unwrap();
    }
    for _ in 0..3 {
        let a = original.run_frame(Cps3CabinetInput::default()).unwrap();
        let b = restored.run_frame(Cps3CabinetInput::default()).unwrap();
        assert_eq!(a, b);
        assert_eq!(original.board.cpu(), restored.board.cpu());
        assert_eq!(original.rgba_framebuffer(), restored.rgba_framebuffer());
        assert_eq!(original.stereo_audio_i16(), restored.stereo_audio_i16());
    }
    assert_eq!(
        original.save_state().unwrap(),
        restored.save_state().unwrap()
    );
}

#[test]
fn state_rejects_wrong_content_version_corruption_and_invalid_state_without_mutation() {
    let mut live = fixture(0x72);
    seed_devices(&mut live);
    live.step(Cps3CabinetInput::default(), 2).unwrap();
    let before = live.save_state().unwrap();
    let other = fixture(0x73).save_state().unwrap();
    assert!(live.load_state(&other).is_err());
    let mut wrong_version = before.clone();
    wrong_version[12] ^= 1;
    let mut corrupt = before.clone();
    *corrupt.last_mut().unwrap() ^= 1;
    let mut trailing = before.clone();
    trailing.push(0);
    let mut oversized = before.clone();
    oversized[16..24].copy_from_slice(&(CPS3_MAX_STATE_BYTES as u64).to_le_bytes());
    for bytes in [
        wrong_version,
        corrupt,
        trailing,
        oversized,
        before[..80].to_vec(),
    ] {
        assert!(live.load_state(&bytes).is_err());
    }
    let mut invalid: SessionState = STATE_FORMAT
        .decode_native::<CPS3_MAX_STATE_PAYLOAD_BYTES, _>(&before)
        .unwrap();
    invalid.published_stereo_frames = usize::MAX;
    let invalid = STATE_FORMAT
        .encode_native::<CPS3_MAX_STATE_PAYLOAD_BYTES, _>(&invalid)
        .unwrap();
    assert!(live.load_state(&invalid).is_err());
    assert_eq!(before, live.save_state().unwrap());
}

#[test]
fn cloned_board_replays_second_player_and_restores_the_next_frame() {
    let mut live = fixture(0x74);
    seed_devices(&mut live);
    let idle = Cps3CabinetInput::default();
    live.run_frame(idle).unwrap();
    let before = live.clone();
    let mut reference = before.clone();
    let mut pressed = idle;
    pressed.player2.left = true;
    pressed.player2.button6 = true;
    reference.run_frame(pressed).unwrap();
    live.run_frame(idle).unwrap();
    assert!(live.save_room_state().unwrap() != reference.save_room_state().unwrap());

    live = before;
    live.run_frame_without_presentation(pressed).unwrap();
    assert_eq!(live.stereo_audio_i16(), reference.stereo_audio_i16());
    assert!(live.save_room_state().unwrap() == reference.save_room_state().unwrap());
    live.run_frame(idle).unwrap();
    reference.run_frame(idle).unwrap();
    assert_eq!(live.rgba_framebuffer(), reference.rgba_framebuffer());
    assert_eq!(live.stereo_audio_i16(), reference.stereo_audio_i16());
    assert!(live.save_room_state().unwrap() == reference.save_room_state().unwrap());
}

#[test]
fn room_image_excludes_presentation_and_matches_headless_frames() {
    let mut rendered = fixture(0x72);
    seed_devices(&mut rendered);
    let mut headless = rendered.clone();
    assert_eq!(
        rendered.save_room_state().unwrap(),
        headless.save_room_state().unwrap()
    );
    for frame in 0..4 {
        let a = rendered.run_frame(Cps3CabinetInput::default()).unwrap();
        let b = headless
            .run_frame_without_presentation(Cps3CabinetInput::default())
            .unwrap();
        assert_eq!(a.frame, b.frame);
        assert_eq!(a.steps, b.steps);
        assert_eq!(a.last_step, b.last_step);
        assert_eq!(a.stereo_sample_frames, b.stereo_sample_frames);
        // Headless frames still publish (and advance) the research PCM.
        assert_eq!(rendered.stereo_audio_i16(), headless.stereo_audio_i16());
        assert_eq!(
            rendered.save_room_state().unwrap(),
            headless.save_room_state().unwrap(),
            "frame {frame}"
        );
    }
    // The full save state differs only by presentation: the headless session never drew.
    assert_ne!(
        rendered.save_state().unwrap(),
        headless.save_state().unwrap()
    );
    assert_ne!(rendered.rgba_framebuffer(), headless.rgba_framebuffer());
    // A composed frame after headless ones matches an always-composed session exactly.
    rendered.run_frame(Cps3CabinetInput::default()).unwrap();
    headless.run_frame(Cps3CabinetInput::default()).unwrap();
    assert_eq!(rendered.rgba_framebuffer(), headless.rgba_framebuffer());
    assert_eq!(
        rendered.save_room_state().unwrap(),
        headless.save_room_state().unwrap()
    );
    let image = rendered.save_room_state().unwrap();
    assert_eq!(&image[..8], b"LGCPS3R1");
    assert!(image.len() < rendered.save_state().unwrap().len());
}
