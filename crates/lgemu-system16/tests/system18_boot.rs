//! System 18 runtime boot evidence for `shdancer` (MAME segas18.cpp:3424):
//! 68000 + 315-5195 + Z80 sound board (2x YM3438, RF5C68) run frame by frame.
//! This test checks a board-state digest (main RAMs + palette + sound RAM).
//! Framebuffer evidence lives in system18_frames.rs.

use lgemu_system16::{System16ProductMedia, System18Machine};
use std::path::PathBuf;

fn media() -> System16ProductMedia {
    let dir = std::env::var("LANGAME_S16_ROMS")
        .unwrap_or_else(|_| "test_roms".to_owned());
    let path = PathBuf::from(dir).join("shdancer.zip");
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    System16ProductMedia::assemble_from_zip_bytes("shdancer", &bytes).unwrap()
}

#[test]
#[ignore = "requires caller-provided shdancer.zip in LANGAME_S16_ROMS"]
fn shdancer_boots_main_and_sound_cpus() {
    let mut machine = System18Machine::new(&media()).expect("shdancer System 18 machine");
    for _ in 0..240 {
        machine.run_frame();
    }
    let summary = machine.summary();
    println!("shdancer 240 frames: {summary:?}");
    assert!(
        summary.main_fault.is_none(),
        "main fault: {:?}",
        summary.main_fault
    );
    assert!(
        summary.sound_fault.is_none(),
        "sound fault: {:?}",
        summary.sound_fault
    );
    assert_eq!(summary.frames, 240);
    assert!(
        summary.vblank_irqs_taken >= 200,
        "vblank IRQ4 taken: {}",
        summary.vblank_irqs_taken
    );
    assert!(summary.sound_t_states > 0);
    assert!(summary.palette_nonzero > 0, "boot code wrote the palette");
    let again = {
        let mut m = System18Machine::new(&media()).unwrap();
        for _ in 0..240 {
            m.run_frame();
        }
        m.summary().state_digest
    };
    assert_eq!(summary.state_digest, again, "deterministic");
}

#[test]
#[ignore = "requires caller-provided shdancer.zip in LANGAME_S16_ROMS"]
fn shdancer_machine_state_roundtrips() {
    let mut machine = System18Machine::new(&media()).unwrap();
    for _ in 0..60 {
        machine.run_frame();
    }
    let bytes = machine.save_state().unwrap();
    let mut restored = System18Machine::new(&media()).unwrap();
    restored.load_state(&bytes).unwrap();
    for _ in 0..30 {
        machine.run_frame();
        restored.run_frame();
    }
    assert_eq!(
        machine.summary().state_digest,
        restored.summary().state_digest
    );
}
