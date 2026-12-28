//! Local paired-timing harness: per-frame `run_frame` p50/p95 plus an output hash for SF2.
//! Runs only when `LANGAME_CPS1_TIMING_ROM` names a legally supplied sf2.zip.

use std::time::Instant;

use lgemu_cps::{CpsConsole, CpsFrameInput};
use sha2::{Digest, Sha256};

const WARMUP: u64 = 300;
const MEASURED: u64 = 1200;

fn input(frame: u64) -> CpsFrameInput {
    let mut input = CpsFrameInput::default();
    input.player1.coin = (180..184).contains(&frame);
    input.player1.start = (240..244).contains(&frame) || (420..424).contains(&frame);
    if frame >= 480 {
        let phase = (frame / 20) % 6;
        input.player1.right = phase == 0 || phase == 1;
        input.player1.left = phase == 3;
        input.player1.lp = phase == 2 && frame.is_multiple_of(4);
        input.player1.lk = phase == 4 && frame.is_multiple_of(6);
    }
    input
}

#[test]
fn sf2_frame_timing() {
    let Some(rom) = std::env::var_os("LANGAME_CPS1_TIMING_ROM") else {
        return;
    };
    let mut console = CpsConsole::from_rom_path(std::path::Path::new(&rom)).expect("load sf2");
    let mut digest = Sha256::new();
    let mut samples = Vec::with_capacity(MEASURED as usize);
    for frame in 0..WARMUP + MEASURED {
        let start = Instant::now();
        console.run_frame(input(frame)).expect("run sf2 frame");
        if frame >= WARMUP {
            samples.push(start.elapsed().as_micros() as u64);
        }
        digest.update(console.framebuffer());
        console.drain_audio_samples();
    }
    samples.sort_unstable();
    let sha: String = digest.finalize().iter().map(|b| format!("{b:02x}")).collect();
    println!(
        "CPS1_TIMING p50={} p95={} frames_sha256={sha}",
        samples[samples.len() / 2],
        samples[samples.len() * 95 / 100]
    );
}
