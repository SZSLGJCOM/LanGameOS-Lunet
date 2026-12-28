use lgemu_arcade::{ArcadeConsole, ArcadeFrameInput, build_synthetic_arcade_rom};

#[test]
fn arcade_guest_audio_is_available_after_a_frame() {
    let mut console = ArcadeConsole::from_rom_bytes(&build_synthetic_arcade_rom()).unwrap();
    let summary = console.run_frame(ArcadeFrameInput::default()).unwrap();
    assert!(summary.sound_sample_count > 0);
    let samples = console.drain_audio_samples();
    assert_eq!(samples.len(), summary.sound_sample_count);
    assert!(samples.iter().any(|sample| *sample != 0.0));
}
