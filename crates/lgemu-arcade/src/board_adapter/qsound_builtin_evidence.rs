//! Real-media evidence for the QSound table source selected at runtime.
//!
//! Each test opens a local set through the product facade (no override
//! variables), runs it with a scripted coin/start/attack sequence, requires
//! audible PCM, then proves save/load and clone rollback replay bit-exactly
//! (video and PCM) over a scripted input window. Timings are printed with the
//! frame counts they cover; they are local observations, not thresholds.

use crate::machine::{ArcadeCabinetButtons, ArcadeCabinetFrameInput};
use crate::{ArcadeMachine, ArcadeMedia};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const WARMUP_FRAMES: u64 = 900;
const REPLAY_FRAMES: u64 = 180;

fn scripted_input(frame: u64) -> ArcadeCabinetFrameInput {
    let player1 = ArcadeCabinetButtons {
        coin: (300..306).contains(&frame),
        start: (420..426).contains(&frame) || (480..486).contains(&frame),
        right: frame > 540 && (frame / 20).is_multiple_of(3),
        left: frame > 540 && (frame / 20) % 3 == 1,
        action1: frame > 540 && frame % 9 < 3,
        action2: frame > 540 && frame % 13 < 3,
        ..ArcadeCabinetButtons::default()
    };
    ArcadeCabinetFrameInput {
        player1,
        ..ArcadeCabinetFrameInput::default()
    }
}

struct Warmup {
    elapsed: Duration,
    audible_samples: usize,
    total_samples: usize,
    peak: f32,
}

fn warm_up(machine: &mut ArcadeMachine, set: &str) -> Warmup {
    let mut warmup = Warmup {
        elapsed: Duration::ZERO,
        audible_samples: 0,
        total_samples: 0,
        peak: 0.0,
    };
    for frame in 1..=WARMUP_FRAMES {
        let started = Instant::now();
        machine
            .run_frame(scripted_input(frame))
            .unwrap_or_else(|error| panic!("{set} frame {frame}: {error}"));
        let audio = machine.drain_audio_samples();
        warmup.elapsed += started.elapsed();
        warmup.total_samples += audio.len();
        for sample in audio {
            if sample != 0.0 {
                warmup.audible_samples += 1;
            }
            warmup.peak = warmup.peak.max(sample.abs());
        }
    }
    warmup
}

/// Digest of every frame's video and PCM over the replay window.
fn replay_digest(machine: &mut ArcadeMachine, set: &str) -> [u8; 32] {
    let start = machine.frame();
    let mut digest = Sha256::new();
    for offset in 1..=REPLAY_FRAMES {
        let frame = start + offset;
        machine
            .run_frame(scripted_input(frame))
            .unwrap_or_else(|error| panic!("{set} replay frame {frame}: {error}"));
        digest.update(machine.framebuffer());
        for sample in machine.drain_audio_samples() {
            digest.update(sample.to_bits().to_le_bytes());
        }
    }
    digest.finalize().into()
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn run_evidence(path: &Path, set: &str) -> Option<ArcadeMachine> {
    if !path.is_file() {
        eprintln!("skip: missing {}", path.display());
        return None;
    }
    let mut machine = ArcadeMedia::from_zip(path)
        .and_then(ArcadeMedia::into_machine)
        .unwrap_or_else(|error| panic!("{set} admission failed: {error}"));
    let mode = machine
        .qsound_mode()
        .unwrap_or_else(|| panic!("{set} product runtime must expose its QSound mode"));
    let identity = machine
        .system_firmware_identity()
        .unwrap_or_else(|| panic!("{set} must bind its QSound table source into room identity"));
    let warmup = warm_up(&mut machine, set);
    eprintln!(
        "{set}: qsound_mode={} identity={} warmup {WARMUP_FRAMES} frames {:.1} ms ({:.3} ms/frame) samples={} audible={} peak={:.4}",
        mode.as_str(),
        hex(&identity[..8]),
        ms(warmup.elapsed),
        ms(warmup.elapsed) / WARMUP_FRAMES as f64,
        warmup.total_samples,
        warmup.audible_samples,
        warmup.peak,
    );
    assert!(warmup.total_samples > 0, "{set} produced no PCM frames");
    assert!(
        warmup.audible_samples > 0,
        "{set} PCM stayed silent for {WARMUP_FRAMES} frames"
    );

    let checkpoint_frame = machine.frame();
    let started = Instant::now();
    let state = machine
        .save_state()
        .unwrap_or_else(|error| panic!("{set} save: {error}"));
    let save_time = started.elapsed();
    let started = Instant::now();
    let snapshot = machine.clone();
    let clone_time = started.elapsed();

    let reference = replay_digest(&mut machine, set);

    let started = Instant::now();
    machine
        .load_state(&state)
        .unwrap_or_else(|error| panic!("{set} load: {error}"));
    let load_time = started.elapsed();
    assert_eq!(machine.frame(), checkpoint_frame);
    assert_eq!(
        replay_digest(&mut machine, set),
        reference,
        "{set} save/load replay diverged"
    );

    let mut restored = snapshot.clone();
    let started = Instant::now();
    let replayed = replay_digest(&mut restored, set);
    let replay_time = started.elapsed();
    assert_eq!(replayed, reference, "{set} clone replay diverged");

    eprintln!(
        "{set}: rollback state {} bytes save {:.3} ms load {:.3} ms clone {:.3} ms; {REPLAY_FRAMES}-frame replay {:.1} ms ({:.3} ms/frame); replay digest {}",
        state.len(),
        ms(save_time),
        ms(load_time),
        ms(clone_time),
        ms(replay_time),
        ms(replay_time) / REPLAY_FRAMES as f64,
        hex(&reference[..8]),
    );
    Some(machine)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn inbox(set: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("LANGAME_ARCADE_INBOX").expect("LANGAME_ARCADE_INBOX")).join(format!("{set}.zip"))
}

/// Runs the same scripted warm-up on the silent local diagnostic runtime, the
/// per-frame baseline without any QSound PCM generation.
fn silent_baseline(path: &Path, set: &str) {
    let mut machine = ArcadeMedia::from_zip(path)
        .and_then(ArcadeMedia::into_local_diagnostic_machine)
        .unwrap_or_else(|error| panic!("{set} diagnostic admission failed: {error}"));
    let warmup = warm_up(&mut machine, set);
    eprintln!(
        "{set}: silent baseline {WARMUP_FRAMES} frames {:.1} ms ({:.3} ms/frame) qsound_mode={:?}",
        ms(warmup.elapsed),
        ms(warmup.elapsed) / WARMUP_FRAMES as f64,
        machine.qsound_mode().map(|mode| mode.as_str()),
    );
}

macro_rules! cps2_evidence {
    ($($name:ident => $set:literal,)*) => {$(
        #[test]
        #[ignore = "real-media QSound evidence; run explicitly with the local inbox"]
        fn $name() {
            let path = inbox($set);
            if run_evidence(&path, $set).is_some() {
                silent_baseline(&path, $set);
            }
        }
    )*};
}

cps2_evidence! {
    qsound_evidence_cps2_ssf2 => "ssf2",
    qsound_evidence_cps2_sfa3 => "sfa3",
    qsound_evidence_cps2_vsav => "vsav",
}

#[test]
#[ignore = "real-media QSound evidence; run explicitly with the local packages"]
fn qsound_evidence_cps1_dino() {
    run_evidence(
        &inbox("dino"),
        "dino",
    );
}

#[test]
#[ignore = "real-media QSound evidence; run explicitly with the local packages"]
fn qsound_evidence_cps1_wof() {
    run_evidence(
        &inbox("wof"),
        "wof",
    );
}
