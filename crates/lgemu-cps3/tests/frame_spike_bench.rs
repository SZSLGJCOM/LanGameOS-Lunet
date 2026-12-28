//! Release-mode per-frame CPS-3 timing over real inbox archives, with a phase split
//! (SH-2 + devices stepping vs. research video) for every over-budget frame.
//!
//! `cargo test --release --offline -p lgemu-cps3 --test frame_spike_bench -- --ignored --nocapture`
//! Env: `LANGAMEOS_CPS3_BENCH_SETS` (`layout=archive` list), `LANGAMEOS_BENCH_WARMUP`,
//! `LANGAMEOS_BENCH_FRAMES`, `LANGAMEOS_BENCH_PPM_DIR`, `LANGAME_ARCADE_INBOX`.
//! Input mirrors `lgemu-arcade` `frame_bench` (coin, start, light play) so numbers compare.

use lgemu_cps3::{
    CPS3_NO_CD_RESEARCH_FRAME_STEP_INSTRUCTION_BUDGET, CPS3_SPRITE_PREVIEW_FRAME_HEIGHT,
    CPS3_SPRITE_PREVIEW_FRAME_WIDTH, Cps3CabinetInput, Cps3NoCdResearchSession,
};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const DEFAULT_SETS: &str =
    "sfiii3n=sfiii3,jojon=jojo,sfiiin=sfiii,sfiii2n=sfiii2,jojobanr1=jojoba,redearthn=redearth";
const BUDGET_MS: f64 = 1000.0 / 59.599_491;

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn open(layout: &str, archive: &str) -> Result<Cps3NoCdResearchSession, String> {
    let inbox = std::env::var_os("LANGAME_ARCADE_INBOX").map_or_else(
        || PathBuf::from("test_roms"),
        PathBuf::from,
    );
    let path = inbox.join(format!("{archive}.zip"));
    let mut file = std::fs::File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let bytes = file.metadata().map_err(|e| e.to_string())?.len();
    let manifest = match layout {
        "sfiiin" => lgemu_cps3::sfiiin_research_board_manifest(),
        "sfiii2n" => lgemu_cps3::sfiii2n_research_board_manifest(),
        "sfiii3n" => lgemu_cps3::sfiii3n_research_board_manifest(),
        "jojon" => lgemu_cps3::jojon_research_board_manifest(),
        "jojobanr1" => lgemu_cps3::jojobanr1_research_board_manifest(),
        "redearthn" => lgemu_cps3::redearthn_research_board_manifest(),
        other => return Err(format!("unknown layout {other}")),
    }
    .map_err(|e| e.to_string())?;
    let media = manifest
        .resolve_from_zip_reader(&mut file, bytes)
        .map_err(|e| format!("resolve: {e}"))?;
    Cps3NoCdResearchSession::new(media).map_err(|e| format!("session: {e}"))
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

struct Sample {
    frame: u64,
    total: Duration,
    cpu: Duration,
    steps: u32,
    instructions: u64,
    character_dmas: u32,
    palette_dmas: u32,
}

fn dma_counts(session: &Cps3NoCdResearchSession) -> (u32, u32) {
    session.ppu_state().map_or((0, 0), |state| {
        (
            state.character_dma_trigger_count(),
            state.palette_dma_trigger_count(),
        )
    })
}

/// Mirrors `Cps3NoCdResearchSession::run_frame` stepping so the CPU share of a spike can
/// be separated; the full `run_frame` is what is timed for the reported total.
fn bench(layout: &str, archive: &str, warmup: u64, frames: u64) -> Result<String, String> {
    let mut session = open(layout, archive)?;
    // A/B: LANGAMEOS_SH2_BLOCK_CACHE=0 disables the SH-2 block cache.
    let cache_enabled = std::env::var("LANGAMEOS_SH2_BLOCK_CACHE").map_or(true, |v| v != "0");
    session.set_sh2_block_cache_enabled(cache_enabled);
    let coin_frame = warmup.saturating_sub(300).max(1);
    for frame in 1..=warmup {
        session
            .run_frame(input_for(frame, coin_frame))
            .map_err(|e| format!("warmup frame {frame}: {e}"))?;
    }
    let mut probe = session.clone();
    let mut samples = Vec::with_capacity(frames as usize);
    // FNV chain over every timed frame so optimizations can be checked for bit-exact video.
    let mut chain = 0xcbf2_9ce4_8422_2325_u64;
    for frame in warmup + 1..=warmup + frames {
        let input = input_for(frame, coin_frame);
        // CPU-only split on a lockstep clone (identical state, so identical work).
        let cpu_started = Instant::now();
        let before = probe.total_instructions();
        let mut steps = 0;
        loop {
            let s = probe
                .step(input, CPS3_NO_CD_RESEARCH_FRAME_STEP_INSTRUCTION_BUDGET)
                .map_err(|e| format!("probe frame {frame}: {e}"))?;
            steps += 1;
            if s.vblank_risen {
                break;
            }
        }
        let cpu = cpu_started.elapsed();
        let instructions = probe.total_instructions() - before;
        let (character_before, palette_before) = dma_counts(&session);
        let started = Instant::now();
        session
            .run_frame(input)
            .map_err(|e| format!("frame {frame}: {e}"))?;
        let rgba = session.rgba_framebuffer().ok_or("no RGBA")?;
        let total = started.elapsed();
        for chunk in rgba.as_chunks::<8>().0 {
            chain ^= u64::from_le_bytes(*chunk);
            chain = chain.wrapping_mul(0x0000_0100_0000_01b3);
        }
        let (character_after, palette_after) = dma_counts(&session);
        // Keep the probe aligned with the published session state.
        probe = session.clone();
        samples.push(Sample {
            frame,
            total,
            cpu,
            steps,
            instructions,
            character_dmas: character_after.wrapping_sub(character_before),
            palette_dmas: palette_after.wrapping_sub(palette_before),
        });
    }
    if let Some(dir) = std::env::var_os("LANGAMEOS_BENCH_PPM_DIR") {
        let rgba = session.rgba_framebuffer().ok_or("no RGBA")?;
        let mut ppm = format!(
            "P6\n{CPS3_SPRITE_PREVIEW_FRAME_WIDTH} {CPS3_SPRITE_PREVIEW_FRAME_HEIGHT}\n255\n"
        )
        .into_bytes();
        for px in rgba.as_chunks::<4>().0 {
            ppm.extend_from_slice(&px[..3]);
        }
        std::fs::write(
            PathBuf::from(dir).join(format!("{layout}_frame{}.ppm", warmup + frames)),
            ppm,
        )
        .map_err(|e| e.to_string())?;
    }
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let mut sorted: Vec<f64> = samples.iter().map(|s| ms(s.total)).collect();
    sorted.sort_by(f64::total_cmp);
    let pick = |q: f64| sorted[((sorted.len() - 1) as f64 * q).round() as usize];
    let mean = sorted.iter().sum::<f64>() / sorted.len() as f64;
    let mean_instr =
        samples.iter().map(|s| s.instructions).sum::<u64>() as f64 / samples.len() as f64;
    let mut out = format!(
        "{layout:<9} mean {mean:6.3} p50 {:6.3} p99 {:6.3} max {:6.3} ms | over {}/{frames} | {mean_instr:.0} instr/frame | hash {chain:016x}",
        pick(0.5),
        pick(0.99),
        sorted[sorted.len() - 1],
        samples.iter().filter(|s| ms(s.total) > BUDGET_MS).count(),
    );
    let stats = session.sh2_block_cache_stats();
    out.push_str(&format!(
        " | sh2 cache {} hits {} misses {} uncacheable {} epochs {} blocks {}",
        if cache_enabled { "on" } else { "off" },
        stats.hits,
        stats.misses,
        stats.uncacheable,
        stats.epoch_invalidations,
        stats.blocks
    ));
    let dma_frames = samples.iter().filter(|s| s.character_dmas > 0).count();
    let dma_mean = |with: bool| {
        let picked: Vec<f64> = samples
            .iter()
            .filter(|s| (s.character_dmas > 0) == with)
            .map(|s| ms(s.total))
            .collect();
        picked.iter().sum::<f64>() / picked.len().max(1) as f64
    };
    out.push_str(&format!(
        " | char-dma frames {dma_frames} mean {:.3} ms vs {:.3} ms without",
        dma_mean(true),
        dma_mean(false)
    ));
    let mut worst: Vec<&Sample> = samples.iter().collect();
    worst.sort_by_key(|a| std::cmp::Reverse(a.total));
    for s in worst.iter().take(5) {
        out.push_str(&format!(
            "\n    frame {:5} total {:6.3} cpu(probe) {:6.3} steps {:3} instr {} char-dma {} pal-dma {}",
            s.frame,
            ms(s.total),
            ms(s.cpu),
            s.steps,
            s.instructions,
            s.character_dmas,
            s.palette_dmas
        ));
    }
    Ok(out)
}

#[test]
#[ignore = "release-mode timing over real inbox archives; run with --ignored --nocapture"]
fn cps3_frame_spike_bench() {
    let sets =
        std::env::var("LANGAMEOS_CPS3_BENCH_SETS").unwrap_or_else(|_| DEFAULT_SETS.to_owned());
    let warmup = env_u64("LANGAMEOS_BENCH_WARMUP", 900);
    let frames = env_u64("LANGAMEOS_BENCH_FRAMES", 600);
    eprintln!("cps3_frame_spike_bench: warmup {warmup} timed {frames} budget {BUDGET_MS:.3} ms");
    for set in sets.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (layout, archive) = set.split_once('=').unwrap_or((set, set));
        match bench(layout, archive, warmup, frames) {
            Ok(line) => eprintln!("{line}"),
            Err(error) => eprintln!("{layout:<9} FAILED: {error}"),
        }
    }
}
