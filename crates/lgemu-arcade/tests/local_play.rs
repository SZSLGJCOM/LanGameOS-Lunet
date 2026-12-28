//! Local, opt-in review with the product loader. Works with the same test binary
//! on an Android device. Results are evidence for review, never an allowlist.
//! LUNET_ARCADE_REVIEW is a fresh output directory containing sets.txt, one
//! "zip_stem [coin_frame [last_frame [coins]]]" per line. LANGAME_ARCADE_INBOX points
//! to the owner's read-only ROM and firmware directory.
use lgemu_arcade::{ArcadeCabinetFrameInput as Input, ArcadeMachine, ArcadeMedia};
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug)]
struct Case {
    stem: String,
    coin: u64,
    last: u64,
    coins: u64,
}

fn cases(list: &str) -> Result<Vec<Case>, String> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for row in list.lines().filter(|line| !line.trim().is_empty()) {
        let mut fields = row.split_ascii_whitespace();
        let stem = fields.next().ok_or("empty name")?;
        let number = |field: Option<&str>, default| {
            field.map_or(Ok(default), |s| s.parse::<u64>().map_err(|e| e.to_string()))
        };
        let coin = number(fields.next(), 1500)?;
        let last = number(fields.next(), 3300)?;
        let coins = number(fields.next(), 1)?;
        if fields.next().is_some()
            || !stem.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            || stem.len() > 48
            || !seen.insert(stem)
            || !(1..=12000).contains(&coin)
            || !(coin + 600..=36000).contains(&last)
            || !(1..=3).contains(&coins)
        {
            return Err(format!("Invalid or duplicate review case: {row}"));
        }
        result.push(Case {
            stem: stem.to_owned(),
            coin,
            last,
            coins,
        });
    }
    if result.is_empty() {
        return Err("No games to review".into());
    }
    Ok(result)
}

fn controls(t: u64, coins: u64) -> Input {
    let mut input = Input::default();
    let pad = &mut input.player1;
    // Separate edges for cabinets that charge more than one coin per credit.
    pad.coin = t / 30 < coins && t % 30 < 6;
    pad.start = (90..96).contains(&t) || (180..186).contains(&t);
    if t >= 210 {
        pad.right = t % 300 < 160;
        pad.left = t % 300 >= 240;
        pad.action1 = t % 16 < 5;
        pad.action2 = t > 620 && t % 103 < 5;
    }
    input
}

fn screenshot(m: &ArcadeMachine, dir: &Path, label: &str) -> Result<(), String> {
    let v = m.board_descriptor().video;
    let mut bytes = format!("P6\n{} {}\n255\n", v.width, v.height).into_bytes();
    let pixels = m.framebuffer();
    if pixels.len() != usize::from(v.width) * usize::from(v.height) * 4 {
        return Err(format!("Unexpected framebuffer size {}", pixels.len()));
    }
    let (rgba, _) = pixels.as_chunks::<4>();
    bytes.reserve(rgba.len() * 3);
    for &[r, g, b, _] in rgba {
        bytes.extend_from_slice(&[r, g, b]);
    }
    fs::File::create_new(dir.join(format!("{label}.ppm")))
        .and_then(|mut file| file.write_all(&bytes))
        .map_err(|e| e.to_string())
}

fn play(m: &mut ArcadeMachine, input: Input) -> Result<Vec<f32>, String> {
    let frame = m.frame();
    m.run_frame(input)
        .map_err(|e| format!("frame {frame}: {e}"))?;
    let pcm = m.drain_audio_samples();
    if m.frame() != frame + 1
        || pcm.iter().any(|x| !x.is_finite())
        || !pcm
            .len()
            .is_multiple_of(usize::from(m.audio_spec().channels))
    {
        return Err(format!("Invalid frame or PCM at {frame}"));
    }
    Ok(pcm)
}

// Compare visible output with the same machine left idle. An attract
// animation alone will not cause two deterministic runs to diverge.
fn branch(
    m: &ArcadeMachine,
    count: u64,
    input: impl Fn(u64) -> Input,
) -> Result<(Vec<u8>, Vec<f32>), String> {
    let mut other = m.clone();
    let mut sound = Vec::new();
    for t in 0..count {
        sound.extend(play(&mut other, input(t))?);
    }
    Ok((other.framebuffer().to_vec(), sound))
}

fn review(case: &Case, inbox: &Path, dir: &Path) -> Result<String, String> {
    let path = inbox.join(format!("{}.zip", case.stem));
    let start = Instant::now();
    let media = ArcadeMedia::from_path(&path)?;
    let layout = media.layout_id().ok_or("No registered layout")?.to_owned();
    let mut m = media.into_machine()?;
    let board = m.board_id();
    if m.media_layout_id() != Some(layout.as_str()) {
        return Err("Layout changed after loading".into());
    }
    let load_ms = start.elapsed().as_millis();
    let mut peak = 0f32;
    let mut audible = 0;
    let mut timed = Duration::ZERO;
    let mut changes = 0;
    let mut prev = Vec::new();
    let mut idle = Vec::new();
    let mut start_seen = false;
    let initial = m.cpu_cycles();
    for frame in 1..=case.last {
        if frame == case.coin {
            idle = branch(&m, 300, |_| Input::default())?.0;
            // A shared coin input alone can change the picture. Compare
            // each additional seat against both idle and coin-only play.
            if m.board_descriptor().input.local_player_count >= 4 {
                for seat in [3, 4] {
                    let run = |start: bool| {
                        branch(&m, 300, |t| {
                            let mut input = Input::default();
                            let pad = if seat == 3 {
                                &mut input.player3
                            } else {
                                &mut input.player4
                            };
                            let controls = controls(t, case.coins).player1;
                            pad.coin = controls.coin;
                            pad.start = start && controls.start;
                            input
                        })
                    };
                    let coin = run(false)?.0;
                    let start = run(true)?.0;
                    println!(
                        "PANEL_CHECK\t{}\tP{seat}\tcoin_changes_video={}\tstart_changes_video={}",
                        case.stem,
                        coin != idle,
                        start != coin,
                    );
                }
            }
        }
        let input = frame
            .checked_sub(case.coin)
            .map(|t| controls(t, case.coins))
            .unwrap_or_default();
        let tick = Instant::now();
        let pcm = play(&mut m, input)?;
        timed += tick.elapsed();
        let amplitude = pcm.iter().fold(0f32, |a, s| a.max(s.abs()));
        peak = peak.max(amplitude);
        audible += u64::from(amplitude > 0.0001);
        if frame % 300 == 0 {
            println!(
                "PROGRESS\t{}\t{frame}\tpc={:08x}\tcycles={}\taudible={audible}",
                case.stem,
                m.diagnostic_program_counter(),
                m.cpu_cycles()
            );
        }
        if frame == case.coin + 299 {
            start_seen = m.framebuffer() != idle;
            screenshot(&m, dir, "start")?;
        }
        if frame == case.coin + (case.last - case.coin) / 2 {
            screenshot(&m, dir, "mid")?;
        }
        if frame > case.coin + 300 && frame % 60 == 0 {
            changes += usize::from(!prev.is_empty() && m.framebuffer() != prev);
            prev.clear();
            prev.extend_from_slice(m.framebuffer());
        }
    }
    if m.cpu_cycles() <= initial {
        return Err("No CPU progress".into());
    }
    screenshot(&m, dir, "play")?;
    let quiet = branch(&m, 90, |_| Input::default())?;
    let attack = |t| controls(case.last - case.coin + t + 1, case.coins);
    let snapshot = m.save_state()?;
    let before = m.frame();
    let mut pcm = Vec::new();
    for t in 0..90 {
        pcm.extend(play(&mut m, attack(t))?);
    }
    let video = m.framebuffer().to_vec();
    let action_seen = video != quiet.0;
    m.load_state(&snapshot)?;
    if m.frame() != before {
        return Err("Save state did not rewind".into());
    }
    let mut replay = Vec::new();
    for t in 0..90 {
        replay.extend(play(&mut m, attack(t))?);
    }
    let restored = video == m.framebuffer() && pcm == replay;
    let p2 = if m.board_descriptor().input.local_player_count >= 2 {
        let control = branch(&m, 210, |_| Input::default())?;
        for t in 0..210 {
            let mut input = Input {
                player2: controls(t, case.coins).player1,
                ..Default::default()
            };
            input.player2.action1 = t > 115 && t % 16 < 5;
            play(&mut m, input)?;
        }
        screenshot(&m, dir, "p2")?;
        if m.framebuffer() != control.0 {
            "different"
        } else {
            "same"
        }
    } else {
        "single"
    };
    let fps = case.last as f64 / timed.as_secs_f64();
    Ok(format!(
        "{board}\t{layout}\t{load_ms}\t{}\t{fps:.1}\t{start_seen}\t{action_seen}\t{changes}\t{audible}\t{peak:.6}\t{restored}\t{p2}",
        case.last
    ))
}

#[test]
#[ignore = "Requires local ROMs, firmware and a fresh review directory"]
fn local_play() -> Result<(), String> {
    let path = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .ok_or_else(|| format!("Missing {name}"))
    };
    let dir = path("LUNET_ARCADE_REVIEW")?;
    let inbox = path("LANGAME_ARCADE_INBOX")?;
    let list = cases(&fs::read_to_string(dir.join("sets.txt")).map_err(|e| e.to_string())?)?;
    let mut failed = Vec::new();
    for item in list {
        let name = &item.stem;
        let folder = dir.join(name);
        fs::create_dir(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        println!("BEGIN\t{name}");
        let result = std::panic::catch_unwind(|| review(&item, &inbox, &folder))
            .unwrap_or_else(|_| Err("Panic in board session".to_owned()));
        let line = match result {
            Ok(metrics) => format!("OBSERVED\t{name}\t{metrics}"),
            Err(error) => {
                failed.push(name.clone());
                format!("ERROR\t{name}\t{}", error.replace(['\t', '\n', '\r'], " "))
            }
        };
        fs::write(folder.join("result.tsv"), &line).map_err(|e| e.to_string())?;
        println!("{line}");
    }
    if !failed.is_empty() {
        return Err(format!("Incomplete sessions: {}", failed.join(", ")));
    }
    Ok(())
}

#[test]
#[ignore = "Requires the local Tekken 3 World archive"]
fn local_tekken3_panel() -> Result<(), String> {
    let path = PathBuf::from(std::env::var_os("LANGAME_ARCADE_INBOX").ok_or("Missing inbox")?)
        .join("tekken3.zip");
    let mut machine = ArcadeMedia::from_path(&path)?.into_machine()?;
    assert_eq!(machine.media_layout_id(), Some("tekken3"));
    assert_eq!(machine.board_descriptor().input.action_button_count, 4);
    // Select a character and fork the same active round. A fighter may be
    // stunned or recovering, so sample multiple points in the round. All
    // four strikes must produce different pictures from each other and idle
    // at the same instant, with no stick or second-player input.
    let mut strikes = false;
    for at in [2160, 2280, 2400, 2520, 2640, 2760] {
        while machine.frame() < at {
            let input = (machine.frame() + 1)
                .checked_sub(1500)
                .map(|t| controls(t, 1))
                .unwrap_or_default();
            play(&mut machine, input)?;
        }
        let mut neutral = machine.clone();
        for _ in 0..32 {
            play(&mut neutral, Input::default())?;
        }
        let mut images = HashSet::new();
        for button in 0..=4 {
            let (frame, _) = branch(&neutral, 14, |t| {
                let mut input = Input::default();
                input.player1.action1 = t < 5 && button == 1;
                input.player1.action2 = t < 5 && button == 2;
                input.player1.action3 = t < 5 && button == 3;
                input.player1.action4 = t < 5 && button == 4;
                input
            })?;
            images.insert(frame);
        }
        println!("PANEL frame={at} distinct={}", images.len());
        if images.len() == 5 {
            strikes = true;
            break;
        }
    }
    assert!(strikes, "the four attacks and idle did not separate");
    let idle = branch(&machine, 210, |_| Input::default())?.0;
    let join = branch(&machine, 210, |t| Input {
        player2: controls(t, 1).player1,
        ..Default::default()
    })?
    .0;
    assert!(
        idle != join,
        "second player did not affect the running match"
    );
    Ok(())
}

#[test]
fn coinage_has_separate_pulses_before_start() {
    for n in 1..=3 {
        let keys: Vec<_> = (0..100).map(|t| controls(t, n).player1).collect();
        let coins = keys.split(|k| !k.coin).filter(|p| !p.is_empty()).count();
        assert_eq!(coins as u64, n);
        let last = keys.iter().rposition(|k| k.coin).unwrap();
        let first = keys.iter().position(|k| k.start).unwrap();
        assert!(last < first);
    }
}

#[test]
fn review_list_requires_distinct_local_sets_and_a_play_window() {
    assert!(cases("sf2\nmslug 1600 3400\n").is_ok());
    assert_eq!(cases("sfa2 1500 3600 2").unwrap()[0].coins, 2);
    for bad in [
        "",
        "../sf2",
        "sf2\nsf2 500 3600",
        "mslug 1400 1000",
        "sf2 0",
        "sfa2 1500 3300 0",
        "sfa2 1500 3300 4",
    ] {
        assert!(cases(bad).is_err(), "{bad:?}");
    }
}
