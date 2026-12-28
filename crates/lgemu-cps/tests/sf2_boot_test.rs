use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::Arc;

use lgemu_cps::{
    ArcadeButtons, CpsBootProbe, CpsCartridge, CpsConsole, CpsFrameInput, framebuffer_hash,
    verify_sf2_playability_evidence,
};

const COIN_INPUT_START_FRAME: u64 = 180;
const START_INPUT_START_FRAME: u64 = 240;
const INPUT_PULSE_FRAMES: u64 = 4;
const NON_SILENT_AUDIO_THRESHOLD: f32 = 1.0e-5;
const DETERMINISM_CHECKPOINT_FRAMES: u64 = 300;

fn sf2_rom_path() -> std::path::PathBuf {
    if let Some(configured) = std::env::var_os("LANGAMEOS_CPS_SF2_ROM") {
        let path = std::path::PathBuf::from(configured);
        assert!(
            path.is_file(),
            "LANGAMEOS_CPS_SF2_ROM must name an existing ROM file: {}",
            path.display()
        );
        return path;
    }

    let candidates = [
        Path::new("test_roms/sf2.zip"),
        Path::new("test_roms/sf2ua.zip"),
        Path::new("../test_roms/sf2.zip"),
        Path::new("../test_roms/sf2ua.zip"),
        Path::new("../../test_roms/sf2.zip"),
        Path::new("../../test_roms/sf2ua.zip"),
    ];
    candidates
        .into_iter()
        .map(Path::to_path_buf)
        .find(|path| path.exists())
        .expect(
            "ignored SF2 hardware test requires a legally supplied test_roms/sf2.zip or sf2ua.zip",
        )
}

fn coin_start_input(frame: u64) -> CpsFrameInput {
    let mut input = CpsFrameInput::default();
    input.player1.coin =
        (COIN_INPUT_START_FRAME..COIN_INPUT_START_FRAME + INPUT_PULSE_FRAMES).contains(&frame);
    input.player1.start =
        (START_INPUT_START_FRAME..START_INPUT_START_FRAME + INPUT_PULSE_FRAMES).contains(&frame);
    input
}

fn made_progress_since(probe: &CpsBootProbe, baseline: &CpsBootProbe) -> bool {
    probe.pc != baseline.pc
        || probe.pc_move_count > baseline.pc_move_count
        || probe.z80_pc != baseline.z80_pc
        || probe.framebuffer_hash != baseline.framebuffer_hash
        || probe.vram_nonzero_bytes != baseline.vram_nonzero_bytes
        || probe.layer_enable_writes > baseline.layer_enable_writes
        || probe.sound_latch_consumptions > baseline.sound_latch_consumptions
        || probe.sound_latch2_consumptions > baseline.sound_latch2_consumptions
}

fn sf2_checkpoint() -> (Arc<CpsCartridge>, Vec<u8>) {
    let cartridge = Arc::new(
        CpsCartridge::from_rom_path(&sf2_rom_path()).expect("load sf2 checkpoint cartridge"),
    );
    let mut console =
        CpsConsole::from_cartridge(Arc::clone(&cartridge)).expect("create sf2 checkpoint console");
    for frame in 0..DETERMINISM_CHECKPOINT_FRAMES {
        console
            .run_frame(coin_start_input(frame))
            .expect("advance sf2 checkpoint frame");
        let _ = console.drain_audio_samples();
    }
    let checkpoint = console.save_state().expect("save sf2 checkpoint");
    (cartridge, checkpoint)
}

fn console_from_checkpoint(cartridge: &Arc<CpsCartridge>, checkpoint: &[u8]) -> CpsConsole {
    let mut console =
        CpsConsole::from_cartridge(Arc::clone(cartridge)).expect("create checkpointed sf2 console");
    console
        .load_state(checkpoint)
        .expect("restore sf2 checkpoint");
    console
}

fn deterministic_input(frame: u64) -> CpsFrameInput {
    CpsFrameInput {
        player1: ArcadeButtons {
            down: frame % 29 < 3,
            right: frame % 17 < 4,
            lp: frame.is_multiple_of(11),
            mp: frame % 23 < 2,
            hk: frame.is_multiple_of(41),
            ..ArcadeButtons::default()
        },
        player2: ArcadeButtons {
            up: frame % 31 < 2,
            left: frame % 19 < 3,
            hp: frame.is_multiple_of(13),
            lk: frame % 37 < 2,
            ..ArcadeButtons::default()
        },
    }
}

fn pcm_bits(console: &mut CpsConsole) -> Vec<u32> {
    console
        .drain_audio_samples()
        .into_iter()
        .map(f32::to_bits)
        .collect()
}

#[test]
#[ignore = "requires a legally supplied test_roms/sf2.zip"]
fn sf2_checkpoint_replay_is_bit_exact_per_frame() {
    let (cartridge, checkpoint) = sf2_checkpoint();
    let mut first = console_from_checkpoint(&cartridge, &checkpoint);
    let mut second = console_from_checkpoint(&cartridge, &checkpoint);

    for replay_frame in 0..120u64 {
        let input = deterministic_input(replay_frame);
        let first_summary = first.run_frame(input).expect("run first sf2 replay");
        let second_summary = second.run_frame(input).expect("run second sf2 replay");

        assert_eq!(
            first_summary, second_summary,
            "SF2 frame summary diverged at replay frame {replay_frame}"
        );
        assert_eq!(
            first.framebuffer(),
            second.framebuffer(),
            "SF2 framebuffer diverged at replay frame {replay_frame}"
        );
        assert_eq!(
            pcm_bits(&mut first),
            pcm_bits(&mut second),
            "SF2 PCM bits diverged at replay frame {replay_frame}"
        );
    }

    assert_eq!(
        first.save_state().expect("save first sf2 replay"),
        second.save_state().expect("save second sf2 replay"),
        "SF2 replay ended in different machine states"
    );
}

#[test]
#[ignore = "requires a legally supplied test_roms/sf2.zip"]
fn sf2_boot_probe_records_activity() {
    let path = sf2_rom_path();

    let mut console = CpsConsole::from_rom_path(&path).expect("load sf2 cartridge");
    let mut post_input_baseline = None;
    let mut neutral_control = None;
    let mut non_silent_audio_samples = 0u64;
    for frame in 0..300u64 {
        if frame == COIN_INPUT_START_FRAME {
            let checkpoint = console
                .save_state()
                .expect("save neutral branch checkpoint");
            let mut control = CpsConsole::from_rom_path(&path).expect("load neutral sf2 control");
            control
                .load_state(&checkpoint)
                .expect("restore neutral sf2 control");
            neutral_control = Some(control);
        }
        console
            .run_frame(coin_start_input(frame))
            .expect("sf2 boot probe frame");
        for sample in console.drain_audio_samples() {
            assert!(
                sample.is_finite() && (-1.0..=1.0).contains(&sample),
                "SF2 boot emitted invalid PCM {sample}"
            );
            if sample.abs() > NON_SILENT_AUDIO_THRESHOLD {
                non_silent_audio_samples = non_silent_audio_samples.saturating_add(1);
            }
        }
        if frame + 1 == START_INPUT_START_FRAME {
            post_input_baseline = Some(console.boot_probe());
        }
        if let Some(control) = neutral_control.as_mut() {
            control
                .run_frame(CpsFrameInput::default())
                .expect("neutral sf2 control frame");
            let _ = control.drain_audio_samples();
        }
    }

    let probe = console.boot_probe();
    eprintln!("SF2 boot probe: {probe:#?}");
    assert!(probe.pc_changed, "SF2 boot should move PC");
    assert!(matches!(probe.layout_id.as_deref(), Some("sf2" | "sf2ua")));
    assert!(
        probe.framebuffer_nonzero_pixels > 1000,
        "SF2 boot should paint title pixels, got {}",
        probe.framebuffer_nonzero_pixels
    );
    assert!(
        probe.framebuffer_distinct_colors >= 8 && probe.framebuffer_non_dominant_pixels > 1000,
        "SF2 boot should render a varied frame, got {} colors and {} non-dominant pixels",
        probe.framebuffer_distinct_colors,
        probe.framebuffer_non_dominant_pixels
    );
    assert!(
        probe.vram_nonzero_bytes > 256 && probe.layer_enable_writes > 0,
        "SF2 boot should initialize video state, got {} VRAM bytes and {} layer writes",
        probe.vram_nonzero_bytes,
        probe.layer_enable_writes
    );
    assert!(
        made_progress_since(
            &probe,
            post_input_baseline
                .as_ref()
                .expect("SF2 boot test must capture its post-input baseline")
        ),
        "SF2 boot made no observable progress after Start input"
    );
    assert!(
        probe.sound_latch_count > 0 || probe.sound_latch2_count > 0,
        "SF2 boot issued no sound commands"
    );
    assert!(
        probe.sound_latch_consumptions > 0 || probe.sound_latch2_consumptions > 0,
        "SF2 Z80 consumed no issued sound commands"
    );
    assert!(
        probe.sound_latch_consumptions <= u64::from(probe.sound_latch_count)
            && probe.sound_latch2_consumptions <= u64::from(probe.sound_latch2_count),
        "SF2 sound consumption exceeded issued commands"
    );
    assert_ne!(
        console.save_state().expect("save input candidate"),
        neutral_control
            .expect("SF2 test must create its neutral input control")
            .save_state()
            .expect("save neutral input control"),
        "SF2 Coin/Start input did not diverge from the neutral control"
    );
    assert!(
        non_silent_audio_samples >= 128,
        "SF2 boot produced only {non_silent_audio_samples} non-silent PCM samples"
    );
}

/// Tier-2: title screen should evolve toward character select after sustained input.
#[test]
#[ignore = "requires a legally supplied test_roms/sf2.zip"]
fn sf2_title_to_select_progress() {
    let path = sf2_rom_path();

    let mut console = CpsConsole::from_rom_path(&path).expect("load sf2 cartridge");

    for frame in 0..300u64 {
        console
            .run_frame(coin_start_input(frame))
            .expect("sf2 title frame");
    }
    let title_hash = framebuffer_hash(console.framebuffer());
    let title_probe = console.boot_probe();
    eprintln!(
        "SF2 title probe: pc={:#06x} hash={title_hash:016x}",
        title_probe.pc
    );

    for frame in 300..1800u64 {
        let mut input = coin_start_input(frame);
        if frame % 30 < 8 {
            input.player1.right = true;
            input.player1.lp = true;
        }
        if frame % 60 < 8 {
            input.player1.down = true;
            input.player1.mp = true;
        }
        console.run_frame(input).expect("sf2 select frame");
    }

    let select_probe = console.boot_probe();
    let select_hash = framebuffer_hash(console.framebuffer());
    eprintln!(
        "SF2 select probe: pc={:#06x} hash={select_hash:016x} pc_range={:#06x}..={:#06x}",
        select_probe.pc, select_probe.pc_min, select_probe.pc_max
    );

    let progressed = select_hash != title_hash
        || select_probe.pc_max.saturating_sub(select_probe.pc_min) > 0x1000
        || select_probe.vram_nonzero_bytes > title_probe.vram_nonzero_bytes.saturating_add(512);
    assert!(
        progressed,
        "SF2 should progress past title (hash/title={title_hash:016x} select={select_hash:016x}, vram title={} select={})",
        title_probe.vram_nonzero_bytes, select_probe.vram_nonzero_bytes
    );
}

/// Tier-3: character select should evolve toward fight after extended input.
#[test]
#[ignore = "requires a legally supplied test_roms/sf2.zip"]
fn sf2_select_to_fight_progress() {
    let path = sf2_rom_path();
    let mut console = CpsConsole::from_rom_path(&path).expect("load sf2 cartridge");
    let evidence = verify_sf2_playability_evidence(&mut console)
        .unwrap_or_else(|error| panic!("SF2 active-fight evidence failed: {error}"));

    eprintln!("SF2 playability evidence: {evidence:#?}");
    assert!(evidence.coin_changed_guest_observation);
    assert!(evidence.start_changed_guest_observation);
    assert!(evidence.action_changed_guest_observation);
    assert_eq!(evidence.active_fight_frames, 180);
    assert!(evidence.gameplay_frame_hashes >= 30);
    assert!(evidence.audio_active_frames >= 30);
}

#[test]
#[ignore = "requires a legally supplied test_roms/sf2.zip"]
fn sf2_boot_soak_advances_pc() {
    let path = sf2_rom_path();

    let mut console = CpsConsole::from_rom_path(&path).expect("load sf2 cartridge");
    let start_pc = console.cpu().pc();
    for _ in 0..60 {
        console
            .run_soak_frame(lgemu_cps::CpsFrameInput::default())
            .expect("sf2 soak frame");
    }
    let end_pc = console.cpu().pc();
    assert_ne!(
        start_pc, end_pc,
        "SF2 should advance PC during first second of soak"
    );
}

#[test]
#[ignore = "requires a legally supplied test_roms/sf2.zip"]
fn sf2_title_framebuffer_has_pixels() {
    let path = sf2_rom_path();

    let mut console = CpsConsole::from_rom_path(&path).expect("load sf2 cartridge");
    for frame in 0..300u64 {
        console
            .run_frame(coin_start_input(frame))
            .expect("sf2 frame");
    }
    let nonzero = console
        .framebuffer()
        .chunks(4)
        .filter(|px| px[0] > 8 || px[1] > 8 || px[2] > 8)
        .count();
    assert!(
        nonzero > 1000,
        "SF2 title should paint more than backdrop pixels, got {nonzero}"
    );

    if std::env::var("LANGAME_CPS_SNAPSHOT_HASH").is_ok_and(|v| v == "1") {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        console.framebuffer().hash(&mut hasher);
        let hash = hasher.finish();
        eprintln!("SF2 title framebuffer hash: {hash:016x}");
        assert_ne!(hash, 0, "framebuffer hash should be non-zero");
    }
}
