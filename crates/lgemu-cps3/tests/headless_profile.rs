//! Headless (rollback re-simulation) cost profile over a real inbox archive.
//!
//! `cargo test --locked -p lgemu-cps3 --test headless_profile -- --ignored --nocapture`
//! Env: `LANGAME_ARCADE_INBOX` (default `test_roms`),
//! `LANGAMEOS_PROFILE_SET` (`layout=archive`, default `sfiii3n=sfiii3`),
//! `LANGAMEOS_PROFILE_WARMUP` (default 1200), `LANGAMEOS_PROFILE_FRAMES` (default 300),
//! `LANGAMEOS_PROFILE_PC_FRAMES` (default 30).
//! Reports per-frame instruction counts, host ns per retired instruction, SH-2 block-cache
//! statistics, and an instruction-granular PC histogram (hot loops) with their opcodes.

use lgemu_cps3::{Cps3CabinetInput, Cps3NoCdResearchSession};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn manifest(layout: &str) -> lgemu_cps3::Cps3NoCdResearchBoardManifest {
    match layout {
        "sfiiin" => lgemu_cps3::sfiiin_research_board_manifest(),
        "sfiii2n" => lgemu_cps3::sfiii2n_research_board_manifest(),
        "sfiii3n" => lgemu_cps3::sfiii3n_research_board_manifest(),
        "jojon" => lgemu_cps3::jojon_research_board_manifest(),
        "jojobanr1" => lgemu_cps3::jojobanr1_research_board_manifest(),
        other => panic!("unknown layout {other}"),
    }
    .expect("manifest")
}

fn resolve(layout: &str, archive: &str) -> lgemu_cps3::Cps3NoCdResearchBoundMedia {
    let inbox = std::env::var_os("LANGAME_ARCADE_INBOX").map_or_else(
        || PathBuf::from("test_roms"),
        PathBuf::from,
    );
    let path = inbox.join(format!("{archive}.zip"));
    let mut file = std::fs::File::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let bytes = file.metadata().expect("stat").len();
    manifest(layout)
        .resolve_from_zip_reader(&mut file, bytes)
        .expect("resolve")
}

fn input_for(frame: u64, coin_frame: u64) -> Cps3CabinetInput {
    let mut input = Cps3CabinetInput::default();
    input.player1.coin = (coin_frame..coin_frame + 6).contains(&frame);
    input.player1.start = (coin_frame + 60..coin_frame + 66).contains(&frame);
    if frame > coin_frame + 180 {
        let phase = (frame / 30) % 4;
        input.player1.left = phase == 0;
        input.player1.right = phase == 2;
        input.player1.button1 = frame % 20 < 3;
    }
    input
}

fn percentile(values: &mut [f64], p: f64) -> f64 {
    values.sort_by(f64::total_cmp);
    values[((values.len() - 1) as f64 * p / 100.0).round() as usize]
}

#[test]
#[ignore = "profiling over a real inbox archive"]
fn cps3_headless_profile() {
    let set = std::env::var("LANGAMEOS_PROFILE_SET").unwrap_or_else(|_| "sfiii3n=sfiii3".into());
    let (layout, archive) = set.split_once('=').expect("layout=archive");
    let warmup = env_u64("LANGAMEOS_PROFILE_WARMUP", 1200);
    let frames = env_u64("LANGAMEOS_PROFILE_FRAMES", 300);
    let pc_frames = env_u64("LANGAMEOS_PROFILE_PC_FRAMES", 30);
    let coin = 600;
    let views = resolve(layout, archive)
        .prepare_program_views()
        .expect("views");
    let mut s = Cps3NoCdResearchSession::new(resolve(layout, archive)).expect("session");
    for f in 1..=warmup {
        s.run_frame(input_for(f, coin)).expect("warmup");
    }

    let mut ms = Vec::new();
    let mut instr = Vec::new();
    let c0 = s.sh2_block_cache_stats();
    let i0 = s.total_instructions();
    let k0 = s.total_minimum_core_cycles();
    let irq0 = s.total_interrupts_accepted();
    let started = Instant::now();
    for f in warmup + 1..=warmup + frames {
        let before = s.total_instructions();
        let t = Instant::now();
        s.run_frame_without_presentation(input_for(f, coin))
            .expect("headless");
        ms.push(t.elapsed().as_secs_f64() * 1e3);
        instr.push((s.total_instructions() - before) as f64);
    }
    let total_ms = started.elapsed().as_secs_f64() * 1e3;
    let c1 = s.sh2_block_cache_stats();
    let retired = s.total_instructions() - i0;
    let cycles = s.total_minimum_core_cycles() - k0;
    let blocks = c1.blocks - c0.blocks;
    eprintln!(
        "PROFILE set={layout} warmup={warmup} frames={frames} headlessMs avg={:.3} p50={:.3} p95={:.3} max={:.3}",
        total_ms / frames as f64,
        percentile(&mut ms.clone(), 50.0),
        percentile(&mut ms.clone(), 95.0),
        percentile(&mut ms, 100.0),
    );
    eprintln!(
        "PROFILE instr/frame avg={:.0} p50={:.0} max={:.0} nsPerInstr={:.2} minCoreCycles/frame={:.0} irq/frame={:.2}",
        retired as f64 / frames as f64,
        percentile(&mut instr.clone(), 50.0),
        percentile(&mut instr, 100.0),
        total_ms * 1e6 / retired.max(1) as f64,
        cycles as f64 / frames as f64,
        (s.total_interrupts_accepted() - irq0) as f64 / frames as f64,
    );
    eprintln!(
        "PROFILE cache hits={} misses={} uncacheable={} epochInvalidations={} blocks={} instrPerBlock={:.2}",
        c1.hits - c0.hits,
        c1.misses - c0.misses,
        c1.uncacheable - c0.uncacheable,
        c1.epoch_invalidations - c0.epoch_invalidations,
        blocks,
        retired as f64 / blocks.max(1) as f64,
    );

    // Instruction-granular PC histogram (single-instruction steps; counts only, not timing).
    let mut hist: HashMap<u32, u64> = HashMap::new();
    let mut sleeping_steps = 0u64;
    let mut sampled = 0u64;
    for f in warmup + frames + 1..=warmup + frames + pc_frames {
        let input = input_for(f, coin);
        loop {
            let cp = s.cpu_checkpoint();
            if cp.sleeping {
                sleeping_steps += 1;
            } else {
                *hist.entry(cp.pc).or_default() += 1;
                sampled += 1;
            }
            if s.step(input, 1).expect("step").vblank_risen {
                break;
            }
        }
    }
    let mut hot: Vec<_> = hist.into_iter().collect();
    hot.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    eprintln!(
        "PROFILE pcSampled={sampled} sleepingSteps={sleeping_steps} distinctPcs={}",
        hot.len()
    );
    let mut cumulative = 0u64;
    for (pc, n) in hot.iter().take(40) {
        cumulative += n;
        let ops: Vec<String> = (0..4)
            .filter_map(|i| {
                let a = pc + i * 2;
                Some(format!(
                    "{:04x}",
                    u16::from_be_bytes([views.fetch_opcode_u8(a)?, views.fetch_opcode_u8(a + 1)?])
                ))
            })
            .collect();
        eprintln!(
            "PROFILE hot pc={pc:08x} n={n} share={:.2}% cum={:.2}% ops={}",
            *n as f64 * 100.0 / sampled as f64,
            cumulative as f64 * 100.0 / sampled as f64,
            ops.join(" ")
        );
    }
}
