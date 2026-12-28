use std::path::PathBuf;

use lgemu_cps::{ArcadeButtons, CpsCartridge, CpsConsole, CpsFrameInput, framebuffer_hash};

// The title sequence reaches a stable, varied product raster after the legal and fade phases.
// This remains configurable for local timing diagnosis without changing the product frame clock.
const NEUTRAL_PREFIX_FRAMES: u64 = 1_200;
const MAX_NEUTRAL_PREFIX_FRAMES: u64 = 3_600;
const INPUT_PULSE_FRAMES: u64 = 4;
const INPUT_SETTLE_FRAMES: u64 = 120;
const PCM_ACTIVITY_THRESHOLD: f32 = 1.0e-5;
const MIN_ACTIVE_PCM_SAMPLES: u64 = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GuestVisibleObservation {
    program_counter: u32,
    vram_nonzero_bytes: u64,
    framebuffer_hash: u64,
}

fn cps1_1941_rom_path() -> PathBuf {
    let path = PathBuf::from(
        std::env::var_os("LANGAMEOS_CPS_1941_ROM")
            .expect("LANGAMEOS_CPS_1941_ROM must name a legally supplied 1941 ZIP"),
    );
    assert!(
        path.is_file(),
        "LANGAMEOS_CPS_1941_ROM must name an existing archive: {}",
        path.display()
    );
    assert_eq!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("zip"),
        "LANGAMEOS_CPS_1941_ROM must name a ZIP archive"
    );
    path
}

fn neutral_prefix_frames() -> u64 {
    let Some(value) = std::env::var_os("LANGAMEOS_CPS_1941_BOOT_FRAMES") else {
        return NEUTRAL_PREFIX_FRAMES;
    };
    let value = value.to_string_lossy();
    let frames = value.parse::<u64>().unwrap_or_else(|error| {
        panic!(
            "LANGAMEOS_CPS_1941_BOOT_FRAMES must be an integer between 1 and {MAX_NEUTRAL_PREFIX_FRAMES}: {error}"
        )
    });
    assert!(
        (1..=MAX_NEUTRAL_PREFIX_FRAMES).contains(&frames),
        "LANGAMEOS_CPS_1941_BOOT_FRAMES must be between 1 and {MAX_NEUTRAL_PREFIX_FRAMES}, got {frames}"
    );
    frames
}

fn advance(console: &mut CpsConsole, input: CpsFrameInput, stage: &str) -> u64 {
    console
        .run_frame(input)
        .unwrap_or_else(|error| panic!("1941 {stage} frame failed: {error}"));
    console
        .drain_audio_samples()
        .into_iter()
        .map(|sample| {
            assert!(
                sample.is_finite() && (-1.0..=1.0).contains(&sample),
                "1941 {stage} emitted invalid PCM: {sample}"
            );
            u64::from(sample.abs() > PCM_ACTIVITY_THRESHOLD)
        })
        .sum()
}

fn observe(console: &CpsConsole) -> GuestVisibleObservation {
    GuestVisibleObservation {
        program_counter: console.cpu().pc(),
        vram_nonzero_bytes: console.vram_nonzero_bytes(),
        framebuffer_hash: framebuffer_hash(console.framebuffer()),
    }
}

fn pulse_and_settle(
    candidate: &mut CpsConsole,
    neutral_control: &mut CpsConsole,
    mut input: impl FnMut() -> CpsFrameInput,
    stage: &str,
) -> (u64, u64) {
    let mut candidate_active_pcm = 0_u64;
    let mut control_active_pcm = 0_u64;
    for frame in 0..INPUT_PULSE_FRAMES + INPUT_SETTLE_FRAMES {
        let candidate_input = if frame < INPUT_PULSE_FRAMES {
            input()
        } else {
            CpsFrameInput::default()
        };
        candidate_active_pcm =
            candidate_active_pcm.saturating_add(advance(candidate, candidate_input, stage));
        control_active_pcm = control_active_pcm.saturating_add(advance(
            neutral_control,
            CpsFrameInput::default(),
            stage,
        ));
    }
    (candidate_active_pcm, control_active_pcm)
}

fn assert_input_diverges_visibly(
    stage: &str,
    candidate: &CpsConsole,
    neutral_control: &CpsConsole,
) {
    assert_eq!(
        candidate.frame(),
        neutral_control.frame(),
        "{stage} frame clocks diverged"
    );
    let candidate_observation = observe(candidate);
    let control_observation = observe(neutral_control);
    assert_ne!(
        candidate_observation, control_observation,
        "{stage} pulse caused no guest-visible state divergence from the neutral control"
    );
    assert_ne!(
        candidate.framebuffer(),
        neutral_control.framebuffer(),
        "{stage} pulse caused no visible framebuffer divergence from the neutral control"
    );
    eprintln!(
        "1941 {stage} pulse: candidate={candidate_observation:?} neutral={control_observation:?}"
    );
}

#[test]
#[ignore = "requires a legally supplied LANGAMEOS_CPS_1941_ROM local 1941 ZIP"]
fn local_1941_boot_renders_and_coin_start_pulses_diverge_from_neutral_control() {
    let path = cps1_1941_rom_path();
    let cartridge = CpsCartridge::from_zip_with_layout(path.as_path(), "1941")
        .expect("1941 archive must pass the exact registered media contract");
    assert_eq!(cartridge.layout_id.as_deref(), Some("1941"));
    assert_eq!(cartridge.board.as_deref(), Some("CPS-B-05/YI24B"));

    let mut candidate = CpsConsole::from_cartridge(cartridge)
        .expect("1941 registered runtime profile must construct");
    let neutral_prefix_frames = neutral_prefix_frames();
    for _ in 0..neutral_prefix_frames {
        let _ = advance(&mut candidate, CpsFrameInput::default(), "neutral prefix");
    }

    let prefix_probe = candidate.boot_probe();
    eprintln!(
        "1941 neutral-prefix probe after {neutral_prefix_frames} frames:\n{}",
        prefix_probe.format_summary(),
    );
    assert!(
        prefix_probe.pc_changed,
        "1941 boot did not move the 68000 PC"
    );
    assert!(
        prefix_probe.framebuffer_nonzero_pixels > 1_000,
        "1941 boot did not paint visible title pixels: {}",
        prefix_probe.framebuffer_nonzero_pixels
    );
    assert!(
        prefix_probe.framebuffer_distinct_colors >= 8
            && prefix_probe.framebuffer_non_dominant_pixels > 1_000,
        "1941 boot did not produce a varied frame: {} colors, {} non-dominant pixels",
        prefix_probe.framebuffer_distinct_colors,
        prefix_probe.framebuffer_non_dominant_pixels
    );
    assert!(
        prefix_probe.vram_nonzero_bytes > 256 && prefix_probe.layer_enable_writes > 0,
        "1941 boot did not initialize visible board state: {} VRAM bytes, {} layer writes",
        prefix_probe.vram_nonzero_bytes,
        prefix_probe.layer_enable_writes
    );

    let mut coin_control = candidate.clone();
    let (coin_active_pcm, coin_control_active_pcm) = pulse_and_settle(
        &mut candidate,
        &mut coin_control,
        || CpsFrameInput {
            player1: ArcadeButtons {
                coin: true,
                ..ArcadeButtons::default()
            },
            ..CpsFrameInput::default()
        },
        "coin",
    );
    assert_input_diverges_visibly("P1 coin", &candidate, &coin_control);

    let mut start_control = candidate.clone();
    let (start_active_pcm, start_control_active_pcm) = pulse_and_settle(
        &mut candidate,
        &mut start_control,
        || CpsFrameInput {
            player1: ArcadeButtons {
                start: true,
                ..ArcadeButtons::default()
            },
            ..CpsFrameInput::default()
        },
        "start",
    );
    assert_input_diverges_visibly("P1 start", &candidate, &start_control);
    assert!(
        start_active_pcm >= MIN_ACTIVE_PCM_SAMPLES && start_active_pcm > start_control_active_pcm,
        "1941 start did not activate guest PCM: candidate={start_active_pcm} control={start_control_active_pcm}"
    );

    let final_probe = candidate.boot_probe();
    eprintln!(
        "1941 coin/start probe: coin_pcm={coin_active_pcm}/{coin_control_active_pcm} start_pcm={start_active_pcm}/{start_control_active_pcm}\n{}",
        final_probe.format_summary(),
    );
}
