//! Verify YM2151 channel isolation before the board mixes its mono speaker.

use super::tests::board;
use super::*;
use crate::media::System16BoardFamily;

const RL_LEFT: u8 = 0x40;
const RL_RIGHT: u8 = 0x80;

fn program_carrier(board: &mut System16SoundBoard, rl: u8) {
    board.bus.ym.write(0x20, rl | 0x07);
    board.bus.ym.write(0x28, 0x4a);
    board.bus.ym.write(0x40, 0x01);
    board.bus.ym.write(0x80, 0x1f);
    board.bus.ym.write(0x08, 0x78);
}

fn render(rl: u8) -> System16SoundBoard {
    let mut board = board(
        System16BoardFamily::System16B,
        crate::media::System16SoundBanking::Board171_5521,
        0x5_0000,
        &[0x76], // Z80 HALT. Only the programmed YM carrier should be audible.
    );
    program_carrier(&mut board, rl);
    board.begin_frame();
    let _ = board.finish_frame();
    board
}

fn assert_isolated(stereo: &[[i16; 2]], left_only: bool) {
    assert!(!stereo.is_empty());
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
    let board = render(RL_LEFT);
    let mono = board.audio_samples();
    assert!(!mono.is_empty());
    assert_eq!(mono.len(), board.bus.ym_frame.samples().len());
    assert!(mono.iter().any(|sample| *sample != 0.0));
    assert_isolated(board.bus.ym_frame.samples(), true);
}

#[test]
fn ym2151_rl_right_only_is_silent_on_the_left_channel() {
    let board = render(RL_RIGHT);
    let mono = board.audio_samples();
    assert_eq!(mono.len(), board.bus.ym_frame.samples().len());
    assert!(mono.iter().any(|sample| *sample != 0.0));
    assert_isolated(board.bus.ym_frame.samples(), false);
}
