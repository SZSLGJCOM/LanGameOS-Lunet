//! Verify YM2151 channel isolation before the board mixes its mono speaker.

use super::tests::blank_sound;
use super::ym_tests::configure_carrier;
use super::*;

const FRAME_SAMPLES: usize = 512;

fn program_carrier(sound: &mut CpsSound, rl: u8) {
    configure_carrier(&mut sound.memory.ym);
    sound.memory.ym.write(0x20, rl | 0x07);
    sound.memory.ym.write(0x08, 0x78);
}

fn render(rl: u8) -> (Vec<f32>, Vec<[i16; 2]>) {
    let mut sound = blank_sound();
    program_carrier(&mut sound, rl);
    sound.begin_frame(FRAME_SAMPLES, 0);
    let mut mono = Vec::new();
    let _ = sound.write_samples(&mut mono);
    (mono, sound.memory.ym_frame.samples().to_vec())
}

fn assert_isolated(stereo: &[[i16; 2]], left_only: bool) {
    assert_eq!(stereo.len(), FRAME_SAMPLES);
    let mut audible = false;
    for frame in stereo {
        if left_only {
            audible |= frame[0] != 0;
            assert_eq!(frame[1], 0, "right must be silent for RL=0x40");
        } else {
            audible |= frame[1] != 0;
            assert_eq!(frame[0], 0, "left must be silent for RL=0x80");
        }
        if frame[0] != 0 || frame[1] != 0 {
            assert_ne!(
                frame[0], frame[1],
                "old mono write_samples duplicated onto both channels would force L==R"
            );
        }
    }
    assert!(audible, "programmed carrier must be audible on the open side");
}

#[test]
fn ym2151_rl_left_only_is_silent_on_the_right_channel() {
    let (mono, stereo) = render(0x40);
    assert_eq!(mono.len(), FRAME_SAMPLES);
    assert!(mono.iter().any(|sample| *sample != 0.0));
    assert_isolated(&stereo, true);
}

#[test]
fn ym2151_rl_right_only_is_silent_on_the_left_channel() {
    let (mono, stereo) = render(0x80);
    assert_eq!(mono.len(), FRAME_SAMPLES);
    assert!(mono.iter().any(|sample| *sample != 0.0));
    assert_isolated(&stereo, false);
}
