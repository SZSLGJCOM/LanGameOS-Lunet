//! SF2 frame-output pin and run_frame cost report for the CPS-1 renderer.
//!
//! Requires a legally supplied `test_roms/sf2.zip` (or `LANGAMEOS_CPS_SF2_ROM`), like the other
//! SF2 hardware tests, so both tests are ignored by default.

use std::path::{Path, PathBuf};
use std::time::Instant;

use lgemu_cps::{CpsConsole, CpsFrameInput};
use sha2::{Digest, Sha256};

const TOTAL_FRAMES: u64 = 900;
const TIMED_FROM_FRAME: u64 = 300;

/// SHA-256 over every presented framebuffer of frames 1..=900 plus the final save state,
/// recorded with the renderer before batch 8. Renderer changes must reproduce it exactly.
const REFERENCE_OUTPUT_SHA256: &str =
    "22975a6b054d8a3cc550800e1111980e634e5290b020d775ccdc4085d69796d9";

fn sf2_rom_path() -> PathBuf {
    if let Some(configured) = std::env::var_os("LANGAMEOS_CPS_SF2_ROM") {
        return PathBuf::from(configured);
    }
    [
        "test_roms/sf2.zip",
        "../test_roms/sf2.zip",
        "../../test_roms/sf2.zip",
    ]
    .into_iter()
    .map(Path::new)
    .find(|path| path.exists())
    .map(Path::to_path_buf)
    .expect("requires a legally supplied test_roms/sf2.zip")
}

/// Coin, start, then a repeating stick/button pattern so title, select and fight screens
/// (scroll layers, row scroll and sprites) all contribute to the fingerprint.
fn scripted_input(frame: u64) -> CpsFrameInput {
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

struct Sf2Run {
    output_sha256: String,
    timed_run_frame_us: f64,
}

fn run_sf2() -> Sf2Run {
    let mut console = CpsConsole::from_rom_path(&sf2_rom_path()).expect("load sf2 cartridge");
    let mut digest = Sha256::new();
    let mut timed = std::time::Duration::ZERO;
    for frame in 0..TOTAL_FRAMES {
        let input = scripted_input(frame);
        let start = Instant::now();
        console.run_frame(input).expect("run sf2 frame");
        if frame >= TIMED_FROM_FRAME {
            timed += start.elapsed();
        }
        digest.update(console.framebuffer());
        console.drain_audio_samples();
    }
    digest.update(console.save_state().expect("save sf2 state"));
    Sf2Run {
        output_sha256: digest
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        timed_run_frame_us: timed.as_secs_f64() * 1e6 / (TOTAL_FRAMES - TIMED_FROM_FRAME) as f64,
    }
}

#[test]
#[ignore = "requires a legally supplied test_roms/sf2.zip"]
fn sf2_frame_output_is_pinned() {
    assert_eq!(run_sf2().output_sha256, REFERENCE_OUTPUT_SHA256);
}

#[test]
#[ignore = "requires a legally supplied test_roms/sf2.zip; timing report"]
fn sf2_run_frame_cost_report() {
    let run = run_sf2();
    println!(
        "CPS1_SF2_COST {{\"outputSha256\":\"{}\",\"frames\":{},\"timedFrames\":{},\"runFrameUs\":{:.1}}}",
        run.output_sha256,
        TOTAL_FRAMES,
        TOTAL_FRAMES - TIMED_FROM_FRAME,
        run.timed_run_frame_us
    );
}
