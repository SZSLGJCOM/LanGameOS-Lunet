//! Frame-time probe for the System 16 execution path on user-supplied sets.
//! Runs only with `LANGAME_S16_TIMING_ROMS` pointing at a directory holding
//! `shinobi.zip`. Coins and starts like `rom_frame_hashes`, discards the first
//! `WARMUP` frames, then prints per-frame p50/p95 (microseconds) of
//! `run_frame` and a sha256 over every measured frame so a renderer change can
//! be checked for identical output.

use lgemu_system16::{System16ExecutionProbe, System16FrameInput, System16ProductMedia};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

const WARMUP: u64 = 300;
const MEASURED: u64 = 900;

fn percentile(sorted: &[u128], p: usize) -> u128 {
    sorted[(sorted.len() * p).div_ceil(100).saturating_sub(1)]
}

#[test]
fn shinobi_frame_timing() {
    let Ok(root) = std::env::var("LANGAME_S16_TIMING_ROMS") else {
        return;
    };
    let bytes = std::fs::read(Path::new(&root).join("shinobi.zip")).unwrap();
    let media = System16ProductMedia::assemble_from_zip_bytes("shinobi", &bytes).unwrap();
    let mut probe = System16ExecutionProbe::new(media);
    probe.apply_main_cpu_reset().unwrap();
    let mut times = Vec::new();
    let mut frames = Sha256::new();
    for frame in 0..WARMUP + MEASURED {
        let mut input = System16FrameInput::default();
        input.player1.coin = (400..406).contains(&frame);
        input.player1.start = (500..506).contains(&frame);
        let started = Instant::now();
        probe.run_frame(input).unwrap();
        let elapsed = started.elapsed().as_micros();
        if frame >= WARMUP {
            times.push(elapsed);
            frames.update(probe.framebuffer_rgba());
        }
    }
    times.sort_unstable();
    let digest = frames.finalize().iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    });
    println!(
        "S16_TIMING p50={} p95={} frames_sha256={digest}",
        percentile(&times, 50),
        percentile(&times, 95)
    );
}
