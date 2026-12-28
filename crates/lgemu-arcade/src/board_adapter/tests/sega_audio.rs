//! Sega System 16 audio through the product runtime: the descriptor contract
//! and real-ROM checks (`LANGAME_ARCADE_INBOX`; a missing set is skipped).

use super::product_inbox;
use crate::{ArcadeBoardId, ArcadeCabinetFrameInput, ArcadeMachine, board_descriptor};
use lgemu_system16::SYSTEM16_AUDIO_SAMPLE_RATE;
use std::ops::Range;

/// Frames that must carry sound after a coin or start: RMS and peak-to-peak
/// span of the window's mono samples.
const MIN_WINDOW_RMS: f32 = 0.01;
const MIN_WINDOW_SPAN: f32 = 0.1;
/// Peak-to-peak span a voice window must exceed. The voice chip's samples
/// swing the mix to ~0.8-1.0 there, while the YM2151 music alone stays under
/// ~0.45 (measured with the voice route muted), so a silent voice path fails.
const MIN_VOICE_SPAN: f32 = 0.6;
/// Frames start is held, as a player's press lasts several frames.
const START_HOLD_FRAMES: u64 = 4;

/// When player 1 inserts a coin and presses start, how many frames after
/// each are checked for sound, and the frames where the voice chip (N7751 on
/// 16A, uPD7759 on 16B) plays a sample.
struct SegaAudioScript {
    coin_frame: u64,
    start_frame: u64,
    coin_window_frames: u64,
    start_window_frames: u64,
    voice_window: Option<Range<u64>>,
}

fn rms_and_span(samples: &[f32]) -> (f32, f32) {
    let rms = (samples.iter().map(|sample| sample * sample).sum::<f32>()
        / samples.len().max(1) as f32)
        .sqrt();
    let (low, high) = samples
        .iter()
        .fold((f32::MAX, f32::MIN), |(low, high), sample| {
            (low.min(*sample), high.max(*sample))
        });
    (rms, high - low)
}

#[test]
fn sega_descriptor_declares_the_system16_mono_output_rate() {
    let audio = board_descriptor(ArcadeBoardId::SegaSystem16).audio;
    // MAME `segas16a`/`segas16b` drive one mono speaker; the board renders it
    // at the rate CPS-1 uses.
    assert_eq!(
        (audio.sample_rate, audio.channels),
        (SYSTEM16_AUDIO_SAMPLE_RATE, 1)
    );
}

/// Runs the script through the unified machine. Every frame's drained audio
/// must match the summary's sample count and the descriptor rate (one frame
/// of 44.1 kHz at ~60 Hz, +-1 sample for the 16B 60.05 Hz refresh), and the
/// windows after the coin and after start must be audible and not constant,
/// and the voice window must carry the voice chip's peaks.
fn assert_sega_product_audio(layout_id: &str, script: &SegaAudioScript) {
    let path = product_inbox().join(format!("{layout_id}.zip"));
    if !path.is_file() {
        eprintln!("skip: missing {}", path.display());
        return;
    }
    let descriptor = board_descriptor(ArcadeBoardId::SegaSystem16);
    let nominal_samples = u64::from(descriptor.audio.sample_rate)
        * u64::from(descriptor.timing.frame_rate_denominator)
        / u64::from(descriptor.timing.frame_rate_numerator);
    let mut machine = ArcadeMachine::from_zip(&path)
        .unwrap_or_else(|error| panic!("expected Sega System 16 product admission: {error}"));
    let coin_window = script.coin_frame..script.coin_frame + script.coin_window_frames;
    let start_window = script.start_frame..script.start_frame + script.start_window_frames;
    let voice_window = script.voice_window.clone().unwrap_or(0..0);
    let last_frame = start_window.end.max(voice_window.end) - 1;
    let (mut coin_audio, mut start_audio, mut voice_audio) = (Vec::new(), Vec::new(), Vec::new());
    let mut total_samples = 0_u64;
    for frame in 1..=last_frame {
        let mut input = ArcadeCabinetFrameInput::default();
        input.player1.coin = frame == script.coin_frame;
        input.player1.start =
            (script.start_frame..script.start_frame + START_HOLD_FRAMES).contains(&frame);
        let summary = machine
            .run_frame(input)
            .unwrap_or_else(|error| panic!("expected Sega System 16 run_frame: {error}"));
        let samples = machine.drain_audio_samples();
        assert_eq!(
            samples.len(),
            summary.generated_audio_samples,
            "{layout_id} frame {frame}"
        );
        assert!(
            (samples.len() as u64).abs_diff(nominal_samples) <= 1,
            "{layout_id} frame {frame}: {} samples, nominal {nominal_samples}",
            samples.len()
        );
        total_samples += samples.len() as u64;
        if coin_window.contains(&frame) {
            coin_audio.extend_from_slice(&samples);
        }
        if start_window.contains(&frame) {
            start_audio.extend_from_slice(&samples);
        }
        if voice_window.contains(&frame) {
            voice_audio.extend_from_slice(&samples);
        }
    }
    // Totals track the board's exact refresh: within 0.1% of the nominal
    // count (16B runs at 60.05 Hz), and never more than one frame's worth off
    // per thousand frames.
    let nominal_total = nominal_samples * last_frame;
    assert!(
        total_samples.abs_diff(nominal_total) * 1000 <= nominal_total,
        "{layout_id}: {total_samples} samples over {last_frame} frames, nominal {nominal_total}"
    );
    for (label, audio) in [("coin", &coin_audio), ("start", &start_audio)] {
        let (rms, span) = rms_and_span(audio);
        assert!(
            rms > MIN_WINDOW_RMS && span > MIN_WINDOW_SPAN,
            "{layout_id} silent after {label}: rms {rms}, span {span}"
        );
        eprintln!("ok product sega audio {layout_id} after {label}: rms={rms:.4} span={span:.4}");
    }
    if script.voice_window.is_some() {
        let (_, span) = rms_and_span(&voice_audio);
        assert!(
            span > MIN_VOICE_SPAN,
            "{layout_id} voice missing: span {span}"
        );
        eprintln!("ok product sega audio {layout_id} voice: span={span:.4}");
    }
    eprintln!("ok product sega audio {layout_id} frames={last_frame} samples={total_samples}");
}

#[test]
fn product_sega_shinobi_plays_audio_after_coin_and_start_when_inbox_present() {
    // Coin chime (YM2151); from frame 410 the stage music and the N7751
    // voice samples play.
    assert_sega_product_audio(
        "shinobi",
        &SegaAudioScript {
            coin_frame: 300,
            start_frame: 360,
            coin_window_frames: 60,
            start_window_frames: 120,
            voice_window: Some(410..470),
        },
    );
}

#[test]
fn product_sega_altbeast_plays_audio_after_coin_and_start_when_inbox_present() {
    // Start is accepted once the warning screen has passed; from frame 868
    // the uPD7759 speaks the stage intro over the music.
    assert_sega_product_audio(
        "altbeast",
        &SegaAudioScript {
            coin_frame: 300,
            start_frame: 720,
            coin_window_frames: 60,
            start_window_frames: 80,
            voice_window: Some(868..928),
        },
    );
}

#[test]
fn product_sega_goldnaxe_plays_audio_after_coin_and_start_when_inbox_present() {
    // Start opens the player-select screen and its music. The game sends no
    // voice command this early; the uPD7759 route is covered by the board's
    // DRQ streaming test.
    assert_sega_product_audio(
        "goldnaxe",
        &SegaAudioScript {
            coin_frame: 150,
            start_frame: 250,
            coin_window_frames: 60,
            start_window_frames: 120,
            voice_window: None,
        },
    );
}
