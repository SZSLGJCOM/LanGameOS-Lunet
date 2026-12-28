//! Exercise the real board behind the same object-safe boundary used by ArcadeMachine.
use super::super::*;
use lgemu_system16::{System16BoardFamily, System16DipSwitches, System16SoundBanking};

fn backend() -> Box<dyn ArcadeRuntimeBackend> {
    let mut program_rom = vec![0; 0x40000];
    program_rom[..4].copy_from_slice(&0x00ffff00_u32.to_be_bytes());
    program_rom[4..8].copy_from_slice(&0x400_u32.to_be_bytes());
    // Configure the PPI, enable the N7751 DAC, then keep advancing D0.
    let words = [
        0x13fc_u16, 0x0080, 0x00c4, 0x0007, 0x13fc, 0x0010, 0x00c4, 0x0003, 0x5280, 0x60fc,
    ];
    for (index, word) in words.into_iter().enumerate() {
        program_rom[0x400 + index * 2..0x402 + index * 2].copy_from_slice(&word.to_be_bytes());
    }
    let mut sound_rom = vec![0; 0x20000];
    sound_rom[..3].copy_from_slice(&[0x76, 0x18, 0xfd]);
    let mut n7751_program = vec![0; 0x400];
    n7751_program[..6].copy_from_slice(&[0x23, 0x40, 0x39, 0x17, 0x04, 0x02]);
    let mut probe = System16ExecutionProbe::new(System16ProductMedia {
        layout_id: "facade-state".into(),
        program_set: "facade-state",
        family: System16BoardFamily::System16A,
        program_rom,
        tile_rom: vec![0x55; 0x30000],
        sprite_rom: vec![0; 0x80000],
        sound_rom,
        sound_banking: System16SoundBanking::Fixed,
        n7751_program,
        n7751_data: vec![0xa5; 0x8000],
        dip_switches: System16DipSwitches {
            dsw1: 0xff,
            dsw2: 0xfd,
        },
        ..Default::default()
    });
    probe.apply_main_cpu_reset().unwrap();
    Box::new(System16ProductRuntimeBackend {
        layout_id: "facade-state".into(),
        probe,
        published: PublishedFrame::placeholder(vec![0; SYSTEM16_PRODUCT_FRAME_RGBA_BYTES]),
        audio_samples: Vec::new(),
        last_pc: 0,
        last_cycles: 0,
    })
}

#[test]
fn facade_state_file_restores_published_output_and_continues_real_board() {
    let mut live = backend();
    live.run_frame(ArcadeCabinetFrameInput::default()).unwrap();
    let saved = live.save_state().unwrap();
    let file = std::env::temp_dir().join(format!(
        "langame-arcade-facade-{}-{}.state",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::write(&file, &saved).unwrap();
    let disk = std::fs::read(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    let mut restored = backend();
    restored.load_state(&disk).unwrap();
    assert_eq!(restored.frame(), live.frame());
    assert_eq!(restored.cpu_cycles(), live.cpu_cycles());
    assert_eq!(
        restored.diagnostic_program_counter(),
        live.diagnostic_program_counter()
    );
    assert_eq!(restored.framebuffer(), live.framebuffer());
    let pcm = live.drain_audio_samples();
    assert!(!pcm.is_empty());
    assert!(pcm.iter().any(|sample| *sample != 0.0));
    assert_eq!(restored.drain_audio_samples(), pcm);
    assert!(restored.drain_audio_samples().is_empty());
    for frame in 0..3 {
        let mut input = ArcadeCabinetFrameInput::default();
        input.player2.action1 = frame % 2 == 0;
        assert_eq!(
            restored.run_frame(input).unwrap(),
            live.run_frame(input).unwrap()
        );
        assert_eq!(restored.save_state().unwrap(), live.save_state().unwrap());
    }
    // A completed frame publishes the core's own output buffer; the board keeps no copy.
    let board = restored
        .as_any_mut()
        .downcast_mut::<System16ProductRuntimeBackend>()
        .unwrap();
    assert_eq!(
        board.framebuffer().as_ptr(),
        board.probe.framebuffer_rgba().as_ptr()
    );
    // Re-checksum a broken inner artifact: the outer envelope parses, but failure must
    // leave both the core and its cached frame/audio/counters untouched.
    let before = restored.save_state().unwrap();
    let mut state = super::super::saved_state::BoardState::decode(
        &before,
        ArcadeBoardId::SegaSystem16,
        "facade-state",
    )
    .unwrap();
    state.core[0] ^= 1;
    let invalid = state
        .encode(ArcadeBoardId::SegaSystem16, "facade-state")
        .unwrap();
    assert!(restored.load_state(&invalid).is_err());
    assert_eq!(restored.save_state().unwrap(), before);
}
