//! Phase A coverage over local inbox archives (ignored; needs ROMs).
//! `cargo test -p lgemu-cps3 --test coverage_phase_a -- --ignored --nocapture --test-threads=1`
//! Env: CPS3_COV_DIR (PPM output dir), CPS3_COV_FRAMES (default 3000), CPS3_COV_SETS (comma list).
use lgemu_cps3::{Cps3CabinetInput, Cps3NoCdResearchSession};
use std::path::PathBuf;

const SETS: &[(&str, &str)] = &[
    ("sfiii3n", "sfiii3"),
    ("jojon", "jojo"),
    ("sfiiin", "sfiii"),
    ("sfiii2n", "sfiii2"),
    ("jojobanr1", "jojoba"),
    ("redearthn", "redearth"),
];
const SNAP_FRAMES: &[u64] = &[120, 400, 650, 900, 1200, 1500, 2000, 2500, 3000];
const SAVE_AT: u64 = 1500;
/// FNV chains of per-frame (video, audio) hashes over the 3000-frame script (2026-10-14, after
/// MAME-style audio accumulate-then-clip and flip-Y sprite offset fixes). Old (pre-fix) values:
/// sfiii3n 5a89c3191da2e528/0cae268f77a76c17, jojon 3f07c422d4da71a1/e6f2ae178e391aa3,
/// sfiiin 36c8e852c654b972/07535527841a9f92, sfiii2n ddeac25b7f3e46cd/aa3523335ab01637,
/// jojobanr1 a5c817dea8cf4e4d/c8832aed8c30fbd1.
const GOLDEN_CHAINS_F3000: &[(&str, u64, u64)] = &[
    // sfiii3n audio re-baselined 2026-10-24 for the MAME 8_590_909/144_144 Hz frame (625/626
    // PCM frames per video frame instead of 621/622); previous 60 Hz values: sfiii3n 1e6da351d782e168, jojon 20b929a89bc4d37d.
    // 因帧率正确化重定基线 (2026-10-25, 3000 frames, video chains unchanged): sfiiin, sfiii2n and
    // jojobanr1 audio re-measured; previous 60 Hz values: sfiiin dda47751ef4a18ca, sfiii2n 75f2d5914db7b64e, jojobanr1 d3c9386cc5ecf407.
    ("sfiii3n", 0x0bf8169593e60725, 0xc33941b80583bd30),
    ("jojon", 0x04e69b4b2159fa42, 0x5cca2171f2042832),
    ("sfiiin", 0x0b59a5a34fc64ab0, 0xd7f373f05f91b735),
    ("sfiii2n", 0x5d522fd12af36b59, 0x52e2b97e16d40589),
    ("jojobanr1", 0xa73892d68088bd24, 0xbe9347a4736d73b3),
];
const SAVE_CHECK: u64 = 300;

fn inbox() -> PathBuf {
    std::env::var_os("LANGAME_ARCADE_INBOX").map_or_else(
        || PathBuf::from("test_roms"),
        PathBuf::from,
    )
}

fn open(layout: &str, archive: &str) -> Result<Cps3NoCdResearchSession, String> {
    let path = inbox().join(format!("{archive}.zip"));
    let mut file =
        std::fs::File::open(&path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let bytes = file.metadata().unwrap().len();
    let manifest = match layout {
        "sfiiin" => lgemu_cps3::sfiiin_research_board_manifest(),
        "sfiii2n" => lgemu_cps3::sfiii2n_research_board_manifest(),
        "sfiii3n" => lgemu_cps3::sfiii3n_research_board_manifest(),
        "jojon" => lgemu_cps3::jojon_research_board_manifest(),
        "jojobanr1" => lgemu_cps3::jojobanr1_research_board_manifest(),
        "redearthn" => lgemu_cps3::redearthn_research_board_manifest(),
        _ => unreachable!(),
    }
    .map_err(|e| format!("manifest: {e:?}"))?;
    let media = manifest
        .resolve_from_zip_reader(&mut file, bytes)
        .map_err(|e| format!("resolve: {e:?}"))?;
    Cps3NoCdResearchSession::new(media).map_err(|e| format!("session: {e:?}"))
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}
fn fnv_i16(s: &[i16]) -> u64 {
    let b: Vec<u8> = s.iter().flat_map(|v| v.to_le_bytes()).collect();
    fnv(&b)
}
fn ppm(path: PathBuf, rgba: &[u8]) {
    let mut o = b"P6\n384 224\n255\n".to_vec();
    for p in rgba.as_chunks::<4>().0 {
        o.extend_from_slice(&p[..3]);
    }
    std::fs::write(path, o).unwrap();
}

/// Coin @600, start @660, LP taps (select/confirm) 700..1300, then QCF+LP / walk loop.
fn script(f: u64) -> Cps3CabinetInput {
    let mut i = Cps3CabinetInput::default();
    let p = &mut i.player1;
    p.coin = (600..606).contains(&f);
    p.start = (660..666).contains(&f);
    if f > 700 && f < 1300 {
        p.button1 = f % 60 < 4;
    }
    if f >= 1300 {
        match f % 48 {
            0..=2 | 9..=11 => p.down = true,
            3..=5 | 12..=14 => {
                p.down = true;
                p.right = true;
            }
            6..=8 => p.right = true,
            15..=18 => {
                p.right = true;
                p.button1 = true;
            }
            30..=40 => p.right = true,
            _ => {}
        }
    }
    i
}

struct Run {
    video: Vec<u64>,
    audio: Vec<u64>,
    err: Option<String>,
}

fn step(s: &mut Cps3NoCdResearchSession, f: u64) -> Result<(u64, u64, Vec<i16>), String> {
    s.run_frame(script(f))
        .map_err(|e| format!("frame {f}: {e:?}"))?;
    let v = s.rgba_framebuffer().map_or(0, fnv);
    let a = s
        .stereo_audio_i16()
        .map(<[i16]>::to_vec)
        .unwrap_or_default();
    Ok((v, fnv_i16(&a), a))
}

#[test]
#[ignore = "needs real inbox archives"]
fn cps3_phase_a_coverage() {
    let frames: u64 = std::env::var("CPS3_COV_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3000);
    let dir = std::env::var_os("CPS3_COV_DIR").map(PathBuf::from);
    let only = std::env::var("CPS3_COV_SETS").ok();
    for (layout, archive) in SETS {
        if only
            .as_ref()
            .is_some_and(|o| !o.split(',').any(|x| x == *layout))
        {
            continue;
        }
        let mut s = match open(layout, archive) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("COV {layout}: OPEN-FAIL {e}");
                continue;
            }
        };
        // Run 1: full script, snapshots, audio segments.
        let mut r1 = Run {
            video: vec![],
            audio: vec![],
            err: None,
        };
        let (mut sq, mut n, mut peak, mut nz, mut clip) = (0f64, 0u64, 0i32, 0u64, 0u64);
        let mut seg_lines = vec![];
        for f in 1..=frames {
            match step(&mut s, f) {
                Ok((v, a, pcm)) => {
                    r1.video.push(v);
                    r1.audio.push(a);
                    for x in &pcm {
                        let x = i32::from(*x);
                        sq += f64::from(x * x);
                        peak = peak.max(x.abs());
                        nz += u64::from(x != 0);
                        clip += u64::from(x >= 32767 || x <= -32768);
                    }
                    n += pcm.len() as u64;
                }
                Err(e) => {
                    r1.err = Some(e);
                    break;
                }
            }
            if f % 300 == 0 {
                let rms = if n == 0 { 0.0 } else { (sq / n as f64).sqrt() };
                seg_lines.push(format!(
                    "{}-{}:rms{:.0}/pk{}/clip{}/nz{:.0}%",
                    f - 299,
                    f,
                    rms,
                    peak,
                    clip,
                    if n == 0 {
                        0.0
                    } else {
                        nz as f64 * 100.0 / n as f64
                    }
                ));
                sq = 0.0;
                n = 0;
                peak = 0;
                nz = 0;
                clip = 0;
            }
            let extra = std::env::var("CPS3_COV_SNAP_RANGE").ok().and_then(|r| {
                let v: Vec<u64> = r.split(':').filter_map(|x| x.parse().ok()).collect();
                (v.len() == 3).then(|| (v[0], v[1], v[2]))
            });
            if (SNAP_FRAMES.contains(&f)
                || extra.is_some_and(|(a, b, k)| f >= a && f <= b && (f - a) % k == 0))
                && let (Some(d), Some(rgba)) = (&dir, s.rgba_framebuffer())
            {
                ppm(d.join(format!("{layout}_f{f}.ppm")), rgba);
            }
        }
        let reached = r1.video.len();
        eprintln!(
            "COV {layout}: run1 reached {reached}/{frames} err={:?} instr={}",
            r1.err,
            s.total_instructions()
        );
        eprintln!("COV {layout}: audio {}", seg_lines.join(" "));
        let chain = |v: &[u64]| fnv(&v.iter().flat_map(|h| h.to_le_bytes()).collect::<Vec<u8>>());
        let (video_chain, audio_chain) = (chain(&r1.video), chain(&r1.audio));
        eprintln!(
            "COV {layout}: chains over {reached} frames video {video_chain:016x} audio {audio_chain:016x}"
        );
        if reached as u64 == 3000
            && let Some((_, gv, ga)) = GOLDEN_CHAINS_F3000.iter().find(|(l, _, _)| l == layout)
        {
            if *gv != 0 {
                assert_eq!(video_chain, *gv, "{layout} video chain");
            }
            if *ga != 0 {
                assert_eq!(audio_chain, *ga, "{layout} audio chain");
            }
        }
        let distinct_video = r1
            .video
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len();
        eprintln!(
            "COV {layout}: distinct video hashes {distinct_video}; f{SAVE_AT} v={:016x}",
            r1.video.get(SAVE_AT as usize - 1).copied().unwrap_or(0)
        );
        // Run 2: determinism to SAVE_AT+SAVE_CHECK, save-state round trip.
        let upto = (SAVE_AT + SAVE_CHECK).min(reached as u64);
        let mut s2 = open(layout, archive).unwrap();
        let mut first_div = None;
        let mut state = None;
        let mut after = vec![];
        for f in 1..=upto {
            let (v, a, _) = step(&mut s2, f).unwrap();
            if first_div.is_none()
                && (v != r1.video[f as usize - 1] || a != r1.audio[f as usize - 1])
            {
                first_div = Some(f);
            }
            if f == SAVE_AT {
                state = Some(s2.save_state().map_err(|e| format!("{e}")));
            }
            if f > SAVE_AT {
                after.push((v, a));
            }
        }
        eprintln!("COV {layout}: determinism 1..{upto} first_divergence={first_div:?}");
        match state {
            Some(Ok(bytes)) => {
                let len = bytes.len();
                let mut s3 = open(layout, archive).unwrap();
                let load = s3.load_state(&bytes);
                let mut mism = None;
                if load.is_ok() {
                    for (k, f) in (SAVE_AT + 1..=upto).enumerate() {
                        let (v, a, _) = step(&mut s3, f).unwrap();
                        if mism.is_none() && (v, a) != after[k] {
                            mism = Some((f, v == after[k].0, a == after[k].1));
                        }
                    }
                }
                // Same-session reload too.
                let reload = s2
                    .load_state(&bytes)
                    .map(|_| ())
                    .map_err(|e| format!("{e}"));
                let mut mism2 = None;
                if reload.is_ok() {
                    for (k, f) in (SAVE_AT + 1..=upto).enumerate() {
                        let (v, a, _) = step(&mut s2, f).unwrap();
                        if mism2.is_none() && (v, a) != after[k] {
                            mism2 = Some((f, v == after[k].0, a == after[k].1));
                        }
                    }
                }
                eprintln!(
                    "COV {layout}: savestate {len} bytes; fresh-load {:?} first_mismatch(f,video_ok,audio_ok)={mism:?}; same-session reload {reload:?} first_mismatch={mism2:?}",
                    load.map_err(|e| e.to_string())
                );
            }
            Some(Err(e)) => eprintln!("COV {layout}: savestate SAVE-FAIL {e}"),
            None => eprintln!("COV {layout}: savestate not reached"),
        }
    }
}
