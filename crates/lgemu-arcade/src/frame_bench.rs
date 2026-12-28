//! Release-mode per-frame timing over real inbox archives.
//!
//! Run with
//! `cargo test --release --offline -p lgemu-arcade --lib frame_bench -- --ignored --nocapture`.
//! `LANGAMEOS_BENCH_SETS` (comma list), `LANGAMEOS_BENCH_WARMUP`,
//! `LANGAMEOS_BENCH_FRAMES`, `LANGAMEOS_BENCH_PPM_DIR` and `LANGAME_ARCADE_INBOX`
//! tune the run. Each frame measures `run_frame`, the audio drain and the
//! validated RGBA buffer borrow. A video hash chain over every timed frame is printed so
//! optimizations can be checked for bit-exact output.

use crate::{ArcadeCabinetFrameInput, ArcadeMachine, ArcadeMedia};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const DEFAULT_SETS: &str =
    "forgottn,pang3,slammast,ssf2,vsav,sfiii3n=sfiii3,jojon=jojo,mslug,kof98,shinobi,goldnaxe";

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

fn inbox() -> PathBuf {
    std::env::var_os("LANGAME_ARCADE_INBOX").map_or_else(
        || PathBuf::from("test_roms"),
        PathBuf::from,
    )
}

/// Opens `set`, or `layout=archive` to bind a merged inbox archive (for
/// example `sfiii3n=sfiii3`) to the layout identity its parser expects.
/// Boards without product admission (CPS-3) or without local firmware
/// (CPS-2 QSound) fall back to the local diagnostic runtime, which is noted.
fn open(set: &str) -> Result<(ArcadeMachine, String), String> {
    let (layout, archive) = set.split_once('=').unwrap_or((set, set));
    // An archive ending in `.zip` is a full path (for example an installed
    // package); otherwise it is a stem inside the inbox.
    let path = if archive.ends_with(".zip") {
        PathBuf::from(archive)
    } else {
        inbox().join(format!("{archive}.zip"))
    };
    if !path.is_file() {
        return Err(format!("{} missing", path.display()));
    }
    // Firmware lookups (CPS-2 QSound, Neo Geo BIOS) use the identity's folder.
    let identity = path.with_file_name(format!("{layout}.zip"));
    let open_media = || {
        let file = std::fs::File::open(&path).map_err(|error| error.to_string())?;
        let bytes = file.metadata().map_err(|error| error.to_string())?.len();
        ArcadeMedia::from_zip_reader(&identity, std::io::BufReader::new(file), bytes)
    };
    match open_media()?.into_machine() {
        Ok(machine) => Ok((machine, String::new())),
        Err(product_error) => open_media()?
            .into_local_diagnostic_machine()
            .map(|machine| {
                let reason: String = product_error.chars().take(60).collect();
                (machine, format!(" [local runtime: {reason}]"))
            }),
    }
}

fn fnv(hash: &mut u64, bytes: &[u8]) {
    for chunk in bytes.as_chunks::<8>().0 {
        *hash ^= u64::from_le_bytes(*chunk);
        *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
}

fn input_for(frame: u64, coin_frame: u64) -> ArcadeCabinetFrameInput {
    let mut input = ArcadeCabinetFrameInput::default();
    input.player1.coin = (coin_frame..coin_frame + 6).contains(&frame);
    input.player1.start = (coin_frame + 60..coin_frame + 66).contains(&frame);
    // Light, deterministic play input after start so gameplay paths run.
    if frame > coin_frame + 180 {
        let phase = (frame / 30) % 4;
        input.player1.left = phase == 0;
        input.player1.right = phase == 2;
        input.player1.action1 = frame % 20 < 3;
    }
    input
}

fn bench_set(set: &str, warmup: u64, frames: u64) -> Result<String, String> {
    let name = set.split_once('=').map_or(set, |(layout, _)| layout);
    let load_started = Instant::now();
    let (mut machine, note) = open(set)?;
    let load = load_started.elapsed();
    let descriptor = machine.board_descriptor();
    let timing = descriptor.timing;
    let budget_ms =
        f64::from(timing.frame_rate_denominator) * 1000.0 / f64::from(timing.frame_rate_numerator);
    let coin_frame = warmup.saturating_sub(300).max(1);
    for frame in 1..=warmup {
        machine
            .run_frame(input_for(frame, coin_frame))
            .map_err(|error| format!("{set} warmup frame {frame}: {error}"))?;
        machine.drain_audio_samples();
    }
    let mut samples = Vec::with_capacity(frames as usize);
    let mut chain = 0xcbf2_9ce4_8422_2325_u64;
    for frame in warmup + 1..=warmup + frames {
        let input = input_for(frame, coin_frame);
        let started = Instant::now();
        machine
            .run_frame(input)
            .map_err(|error| format!("{set} frame {frame}: {error}"))?;
        let audio = machine.drain_audio_samples();
        let pixels = machine.framebuffer();
        let video = descriptor.video;
        if pixels.len() != usize::from(video.width) * usize::from(video.height) * 4 {
            return Err(format!("{set} frame {frame}: unexpected RGBA buffer length"));
        }
        let elapsed = started.elapsed();
        std::hint::black_box((audio.len(), pixels.as_ptr()));
        samples.push(elapsed);
        fnv(&mut chain, pixels);
    }
    if let Some(dir) = std::env::var_os("LANGAMEOS_BENCH_PPM_DIR") {
        let video = descriptor.video;
        let (width, height) = (usize::from(video.width), usize::from(video.height));
        let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
        for pixel in machine.framebuffer().as_chunks::<4>().0 {
            ppm.extend_from_slice(&pixel[..3]);
        }
        std::fs::write(PathBuf::from(dir).join(format!("{name}_bench.ppm")), ppm)
            .map_err(|error| error.to_string())?;
    }
    let mut sorted = samples.clone();
    sorted.sort_unstable();
    let ms = |duration: Duration| duration.as_secs_f64() * 1000.0;
    let mean = ms(samples.iter().sum::<Duration>()) / samples.len() as f64;
    let pick = |q: f64| ms(sorted[((sorted.len() - 1) as f64 * q).round() as usize]);
    let (p50, p99, max) = (pick(0.5), pick(0.99), ms(*sorted.last().unwrap()));
    let over = samples.iter().filter(|d| ms(**d) > budget_ms).count();
    Ok(format!(
        "{name:<9} {board:<15} mean {mean:6.3} p50 {p50:6.3} p99 {p99:6.3} max {max:6.3} ms | budget {budget_ms:6.3} ms ({hz:.3} Hz) mean {load_pct:5.1}% p99 {p99_pct:5.1}% | over {over}/{frames} | load {load:.2}s | hash {chain:016x}{note}",
        board = descriptor.id.to_string(),
        hz = 1000.0 / budget_ms,
        load_pct = mean / budget_ms * 100.0,
        p99_pct = p99 / budget_ms * 100.0,
        load = load.as_secs_f64(),
    ))
}

#[test]
#[ignore = "release-mode timing over real inbox archives; run with --ignored --nocapture"]
fn frame_bench() {
    let sets = std::env::var("LANGAMEOS_BENCH_SETS").unwrap_or_else(|_| DEFAULT_SETS.to_owned());
    let warmup = env_u64("LANGAMEOS_BENCH_WARMUP", 900);
    let frames = env_u64("LANGAMEOS_BENCH_FRAMES", 1200);
    eprintln!(
        "frame_bench: warmup {warmup} timed {frames} (debug_assertions={})",
        cfg!(debug_assertions)
    );
    for set in sets.split(',').map(str::trim).filter(|set| !set.is_empty()) {
        match bench_set(set, warmup, frames) {
            Ok(line) => eprintln!("{line}"),
            Err(error) => eprintln!("{set:<9} SKIPPED: {error}"),
        }
    }
}

/// CPS-3 split timing: SH-2 + device stepping versus research video render.
#[test]
#[ignore = "release-mode CPS-3 split timing over the inbox sfiii3.zip"]
fn cps3_split_bench() {
    use lgemu_cps3::{
        CPS3_NO_CD_RESEARCH_FRAME_STEP_INSTRUCTION_BUDGET, Cps3CabinetInput,
        Cps3NoCdResearchSession,
    };
    let path = inbox().join("sfiii3.zip");
    let mut file = std::fs::File::open(&path).expect("sfiii3.zip");
    let bytes = file.metadata().unwrap().len();
    let media = lgemu_cps3::sfiii3n_research_board_manifest()
        .unwrap()
        .resolve_from_zip_reader(&mut file, bytes)
        .unwrap();
    let mut session = Cps3NoCdResearchSession::new(media).unwrap();
    let warmup = env_u64("LANGAMEOS_BENCH_WARMUP", 900);
    let frames = env_u64("LANGAMEOS_BENCH_FRAMES", 600);
    for _ in 0..warmup {
        session.run_frame(Cps3CabinetInput::default()).unwrap();
    }
    let (mut cpu, mut video) = (Duration::ZERO, Duration::ZERO);
    let (mut steps, mut sleeping_steps, mut instructions) = (0_u64, 0_u64, 0_u64);
    for _ in 0..frames {
        let before = session.total_instructions();
        let started = Instant::now();
        loop {
            let summary = session
                .step(
                    Cps3CabinetInput::default(),
                    CPS3_NO_CD_RESEARCH_FRAME_STEP_INSTRUCTION_BUDGET,
                )
                .unwrap();
            steps += 1;
            if matches!(
                summary.timing,
                lgemu_cps3::Cps3NoCdResearchSessionStepTiming::VblankWakeBoundary { .. }
            ) {
                sleeping_steps += 1;
            }
            if summary.vblank_risen {
                break;
            }
        }
        let stepped = Instant::now();
        session.render_sprite_preview().unwrap();
        video += stepped.elapsed();
        cpu += stepped - started;
        instructions += session.total_instructions() - before;
    }
    let per_frame = |duration: Duration| duration.as_secs_f64() * 1000.0 / frames as f64;
    eprintln!(
        "cps3 sfiii3n: cpu+devices {:.3} ms/frame, video {:.3} ms/frame, {:.0} instr/frame, {:.1} ns/instr, {:.1} steps/frame ({} sleeping)",
        per_frame(cpu),
        per_frame(video),
        instructions as f64 / frames as f64,
        cpu.as_secs_f64() * 1e9 / instructions.max(1) as f64,
        steps as f64 / frames as f64,
        sleeping_steps
    );
}

fn frame_hash(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    fnv(&mut hash, bytes);
    hash
}

/// Save -> load round trip over real inbox archives: a loaded state publishes the frame that
/// was published when it was saved, re-saves byte-identically, and continues frame-exactly,
/// both in a freshly opened machine and in one that has already moved on.
fn save_load_set(set: &str, warmup: u64, frames: u64) -> Result<String, String> {
    let name = set.split_once('=').map_or(set, |(layout, _)| layout);
    let (mut live, note) = open(set)?;
    let coin_frame = warmup.saturating_sub(300).max(1);
    let run = |machine: &mut ArcadeMachine, from: u64| -> Result<u64, String> {
        let mut chain = 0xcbf2_9ce4_8422_2325_u64;
        for frame in from..from + frames {
            machine.run_frame(input_for(frame, coin_frame))?;
            machine.drain_audio_samples();
            fnv(&mut chain, machine.framebuffer());
        }
        Ok(chain)
    };
    for frame in 1..=warmup {
        live.run_frame(input_for(frame, coin_frame))?;
        live.drain_audio_samples();
    }
    let saved_frame = frame_hash(live.framebuffer());
    let state = live.save_state()?;
    let live_chain = run(&mut live, warmup + 1)?;
    let live_end = live.save_state()?;

    let (mut fresh, _) = open(set)?;
    fresh.load_state(&state)?;
    let fresh_frame = frame_hash(fresh.framebuffer());
    let fresh_resave = fresh.save_state()? == state;
    let fresh_chain = run(&mut fresh, warmup + 1)?;
    let fresh_end = fresh.save_state()? == live_end;

    live.load_state(&state)?;
    let rewound_frame = frame_hash(live.framebuffer());
    let rewound_resave = live.save_state()? == state;
    let rewound_chain = run(&mut live, warmup + 1)?;

    let ok = fresh_frame == saved_frame
        && rewound_frame == saved_frame
        && fresh_resave
        && rewound_resave
        && fresh_chain == live_chain
        && rewound_chain == live_chain
        && fresh_end;
    Ok(format!(
        "{name:<9} {} saved-frame {saved_frame:016x} state {:016x} ({} bytes) chain {live_chain:016x} | fresh frame/resave/chain/end {}/{}/{}/{} rewound frame/resave/chain {}/{}/{}{note}",
        if ok { "OK  " } else { "FAIL" },
        frame_hash(&state),
        state.len(),
        fresh_frame == saved_frame,
        fresh_resave,
        fresh_chain == live_chain,
        fresh_end,
        rewound_frame == saved_frame,
        rewound_resave,
        rewound_chain == live_chain,
    ))
}

#[test]
#[ignore = "save/load round trip over real inbox archives; run with --ignored --nocapture"]
fn save_load_bench() {
    let sets = std::env::var("LANGAMEOS_BENCH_SETS").unwrap_or_else(|_| DEFAULT_SETS.to_owned());
    let warmup = env_u64("LANGAMEOS_BENCH_WARMUP", 600);
    let frames = env_u64("LANGAMEOS_BENCH_FRAMES", 120);
    let mut failed = Vec::new();
    for set in sets.split(',').map(str::trim).filter(|set| !set.is_empty()) {
        match save_load_set(set, warmup, frames) {
            Ok(line) => {
                if line.contains(" FAIL ") {
                    failed.push(set.to_owned());
                }
                eprintln!("{line}");
            }
            Err(error) => eprintln!("{set:<9} SKIPPED: {error}"),
        }
    }
    assert!(failed.is_empty(), "save/load mismatches: {failed:?}");
}
