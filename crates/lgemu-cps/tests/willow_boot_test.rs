use std::path::PathBuf;

use lgemu_cps::{ArcadeButtons, CpsCartridge, CpsConsole, CpsFrameInput, framebuffer_hash};

const NEUTRAL_PREFIX_FRAMES: u64 = 600;
const MAX_NEUTRAL_PREFIX_FRAMES: u64 = 3_600;
const INPUT_PULSE_FRAMES: u64 = 4;
const INPUT_SETTLE_FRAMES: u64 = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GuestVisibleObservation {
    program_counter: u32,
    vram_nonzero_bytes: u64,
    framebuffer_hash: u64,
}

fn willow_rom_path() -> PathBuf {
    let path = PathBuf::from(
        std::env::var_os("LANGAMEOS_CPS_WILLOW_ROM")
            .expect("LANGAMEOS_CPS_WILLOW_ROM must name a legally supplied Willow ZIP"),
    );
    assert!(
        path.is_file(),
        "LANGAMEOS_CPS_WILLOW_ROM must name an existing archive: {}",
        path.display()
    );
    assert_eq!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("zip"),
        "LANGAMEOS_CPS_WILLOW_ROM must name a ZIP archive"
    );
    assert_eq!(
        path.file_stem().and_then(|stem| stem.to_str()),
        Some("willow"),
        "the real-media diagnostic is bound to the canonical Willow archive identity"
    );
    path
}

fn neutral_prefix_frames() -> u64 {
    let Some(value) = std::env::var_os("LANGAMEOS_CPS_WILLOW_BOOT_FRAMES") else {
        return NEUTRAL_PREFIX_FRAMES;
    };
    let value = value.to_string_lossy();
    let frames = value.parse::<u64>().unwrap_or_else(|error| {
        panic!(
            "LANGAMEOS_CPS_WILLOW_BOOT_FRAMES must be an integer between 1 and {MAX_NEUTRAL_PREFIX_FRAMES}: {error}"
        )
    });
    assert!(
        (1..=MAX_NEUTRAL_PREFIX_FRAMES).contains(&frames),
        "LANGAMEOS_CPS_WILLOW_BOOT_FRAMES must be between 1 and {MAX_NEUTRAL_PREFIX_FRAMES}, got {frames}"
    );
    frames
}

fn advance(console: &mut CpsConsole, input: CpsFrameInput, stage: &str) {
    console
        .run_frame(input)
        .unwrap_or_else(|error| panic!("Willow {stage} frame failed: {error}"));
    let _ = console.drain_audio_samples();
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
) {
    for frame in 0..INPUT_PULSE_FRAMES + INPUT_SETTLE_FRAMES {
        let candidate_input = if frame < INPUT_PULSE_FRAMES {
            input()
        } else {
            CpsFrameInput::default()
        };
        advance(candidate, candidate_input, stage);
        advance(neutral_control, CpsFrameInput::default(), stage);
    }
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
        "Willow {stage} pulse: candidate={candidate_observation:?} neutral={control_observation:?}"
    );
}

#[test]
#[ignore = "requires a legally supplied LANGAMEOS_CPS_WILLOW_ROM local willow ZIP"]
fn local_willow_boot_renders_and_coin_start_pulses_diverge_from_neutral_control() {
    let path = willow_rom_path();
    let cartridge = CpsCartridge::from_zip_with_layout(path.as_path(), "willow")
        .expect("Willow archive must pass the exact registered media contract");
    assert_eq!(cartridge.layout_id.as_deref(), Some("willow"));
    assert_eq!(cartridge.board.as_deref(), Some("CPS-B-03/WL24B"));

    let mut candidate = CpsConsole::from_cartridge(cartridge)
        .expect("Willow registered runtime profile must construct");
    let neutral_prefix_frames = neutral_prefix_frames();
    for _ in 0..neutral_prefix_frames {
        advance(&mut candidate, CpsFrameInput::default(), "neutral prefix");
    }

    let prefix_probe = candidate.boot_probe();
    eprintln!(
        "Willow neutral-prefix probe after {neutral_prefix_frames} frames:\n{}",
        prefix_probe.format_summary(),
    );
    assert!(
        prefix_probe.pc_changed,
        "Willow boot did not move the 68000 PC"
    );
    assert!(
        prefix_probe.framebuffer_nonzero_pixels > 1_000,
        "Willow boot did not paint visible title pixels: {}",
        prefix_probe.framebuffer_nonzero_pixels
    );
    assert!(
        prefix_probe.framebuffer_distinct_colors >= 8
            && prefix_probe.framebuffer_non_dominant_pixels > 1_000,
        "Willow boot did not produce a varied frame: {} colors, {} non-dominant pixels",
        prefix_probe.framebuffer_distinct_colors,
        prefix_probe.framebuffer_non_dominant_pixels
    );
    assert!(
        prefix_probe.vram_nonzero_bytes > 256 && prefix_probe.layer_enable_writes > 0,
        "Willow boot did not initialize visible board state: {} VRAM bytes, {} layer writes",
        prefix_probe.vram_nonzero_bytes,
        prefix_probe.layer_enable_writes
    );

    let mut coin_control = candidate.clone();
    pulse_and_settle(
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
    pulse_and_settle(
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

    let final_probe = candidate.boot_probe();
    eprintln!("Willow coin/start probe:\n{}", final_probe.format_summary());
}
