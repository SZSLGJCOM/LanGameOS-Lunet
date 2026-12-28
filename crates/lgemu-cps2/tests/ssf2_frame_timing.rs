//! Paired-timing evidence for CPS-2 frame composition on a local `ssf2.zip`.
//! Runs only when `LANGAME_CPS2_TIMING_ROMS` names the directory holding it.

use lgemu_cps2::*;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::time::Instant;

const WARMUP: u64 = 300;
const MEASURED: u64 = 1200;

fn input(frame: u64) -> Cps2ExecutionProbeInput {
    let mut p1 = Cps2ExecutionProbePlayerInput {
        coin: (600..608).contains(&frame),
        start: (660..668).contains(&frame),
        ..Cps2ExecutionProbePlayerInput::default()
    };
    if frame > 720 {
        p1.right = (frame / 30).is_multiple_of(2);
        p1.left = !p1.right;
        p1.button_1 = frame % 16 < 4;
    }
    Cps2ExecutionProbeInput {
        player1: p1,
        ..Cps2ExecutionProbeInput::default()
    }
}

fn percentile(sorted: &[u128], p: usize) -> u128 {
    sorted[(sorted.len() * p).div_ceil(100).max(1) - 1]
}

fn run(media: &Cps2Media, presentation: Cps2FramePresentation) -> (u128, u128, String) {
    let mut probe = ssf2_research_board_manifest()
        .expect("manifest")
        .bind_media(media)
        .expect("bind")
        .prepare()
        .expect("prepare")
        .open_main_audio_probe()
        .expect("probe");
    let mut frames = Sha256::new();
    let mut times = Vec::new();
    for frame in 1..=WARMUP + MEASURED {
        let start = Instant::now();
        probe
            .run_frame_with_presentation(input(frame), presentation)
            .expect("frame");
        if frame > WARMUP {
            times.push(start.elapsed().as_micros());
        }
        frames.update(probe.main_cpu().output().rgba);
    }
    times.sort_unstable();
    let sha = frames
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    (percentile(&times, 50), percentile(&times, 95), sha)
}

#[test]
fn ssf2_frame_timing() {
    let Some(dir) = std::env::var_os("LANGAME_CPS2_TIMING_ROMS").map(PathBuf::from) else {
        return;
    };
    let path = dir.join("ssf2.zip");
    let bytes = std::fs::read(&path).expect("ssf2.zip");
    let manifest =
        Cps2ContentManifest::new("ssf2", bytes.len() as u64, Sha256::digest(&bytes).into())
            .expect("content manifest");
    let media = Cps2Media::parse_candidate_from_path(&path, &manifest).expect("media");
    let (compose_p50, compose_p95, sha) = run(&media, Cps2FramePresentation::Compose);
    let (skip_p50, skip_p95, _) = run(&media, Cps2FramePresentation::Skip);
    println!(
        "CPS2_TIMING compose_p50={compose_p50} compose_p95={compose_p95} skip_p50={skip_p50} skip_p95={skip_p95} frames_sha256={sha}"
    );
}
