//! Diagnostic + golden frame-hash harness over real inbox archives (ignored; needs ROMs).
//! `cargo test --release --offline -p lgemu-cps3 --test golden_frames -- --ignored --nocapture`
use lgemu_cps3::{Cps3CabinetInput, Cps3NoCdResearchSession};
use std::collections::HashSet;
use std::path::PathBuf;

const SETS: &[(&str, &str)] = &[
    ("sfiii3n", "sfiii3"),
    ("jojon", "jojo"),
    ("sfiiin", "sfiii"),
    ("sfiii2n", "sfiii2"),
    ("jojobanr1", "jojoba"),
];

fn open(layout: &str, archive: &str) -> Cps3NoCdResearchSession {
    let inbox = std::env::var_os("LANGAME_ARCADE_INBOX").map_or_else(
        || PathBuf::from("test_roms"),
        PathBuf::from,
    );
    let path = inbox.join(format!("{archive}.zip"));
    let mut file = std::fs::File::open(&path).expect("archive");
    let bytes = file.metadata().unwrap().len();
    let manifest = match layout {
        "sfiiin" => lgemu_cps3::sfiiin_research_board_manifest(),
        "sfiii2n" => lgemu_cps3::sfiii2n_research_board_manifest(),
        "sfiii3n" => lgemu_cps3::sfiii3n_research_board_manifest(),
        "jojon" => lgemu_cps3::jojon_research_board_manifest(),
        "jojobanr1" => lgemu_cps3::jojobanr1_research_board_manifest(),
        _ => unreachable!(),
    }
    .unwrap();
    let mut session =
        Cps3NoCdResearchSession::new(manifest.resolve_from_zip_reader(&mut file, bytes).unwrap())
            .unwrap();
    // A/B: goldens must hold with the SH-2 block cache on (default) and off.
    if std::env::var("LANGAMEOS_SH2_BLOCK_CACHE").is_ok_and(|v| v == "0") {
        session.set_sh2_block_cache_enabled(false);
    }
    session
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}
fn colours(rgba: &[u8]) -> usize {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .map(|p| (p[0], p[1], p[2]))
        .collect::<HashSet<_>>()
        .len()
}
fn ppm(path: PathBuf, rgba: &[u8]) {
    let mut o = b"P6\n384 224\n255\n".to_vec();
    for p in rgba.as_chunks::<4>().0 {
        o.extend_from_slice(&p[..3]);
    }
    std::fs::write(path, o).unwrap();
}

#[test]
#[ignore = "needs real inbox archives"]
fn cps3_frame_diagnostics() {
    let frames: u64 = std::env::var("CPS3_DIAG_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1500);
    let dir = std::env::var_os("CPS3_DIAG_DIR").map(PathBuf::from);
    for (layout, archive) in SETS {
        let mut s = open(layout, archive);
        for f in 1..=frames {
            let mut input = Cps3CabinetInput::default();
            input.player1.coin = (600..606).contains(&f);
            input.player1.start = (660..666).contains(&f);
            s.run_frame(input).unwrap();
        }
        let composite = s.rgba_framebuffer().unwrap().to_vec();
        let report = s.render_sprite_preview().unwrap();
        let sprite = s.sprite_preview_rgba().unwrap().to_vec();
        let view = s.ppu_render_view().unwrap();
        let cram = view.colour_ram();
        let words: Vec<u16> = cram
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        let distinct: HashSet<u16> = words.iter().map(|w| w & 0x7fff).collect();
        let nonzero = words.iter().filter(|w| **w != 0).count();
        let char_nonzero = view.character_ram().iter().filter(|b| **b != 0).count();
        eprintln!(
            "{layout}: frame {frames} composite colours {} hash {:016x} | sprite-only colours {} | colourRAM nonzero {} distinct {} | charRAM nonzero bytes {}\n  report {:?}",
            colours(&composite),
            fnv(&composite),
            colours(&sprite),
            nonzero,
            distinct.len(),
            char_nonzero,
            report
        );
        if let Some(d) = &dir {
            ppm(
                d.join(format!("{layout}_f{frames}_composite.ppm")),
                &composite,
            );
            ppm(d.join(format!("{layout}_f{frames}_sprite.ppm")), &sprite);
        }
    }
}

/// Golden FNV-1a hashes of the published research composite at frame 1500 with the
/// diagnostics input script (coin @600, start @660). Locks the char-RAM logical pixel order
/// and SS/FG low-nibble-left fixes (2026-10-14). Update only with a visual review.
const GOLDEN_F1500: &[(&str, u64)] = &[
    ("sfiii3n", 0xe4319d68612480bd),
    ("jojon", 0x74815b242cfb2715),
    ("sfiiin", 0x3157a8936e1a1725),
    ("sfiii2n", 0x97ba9b1729662065), // was 0aa5d22f9fb57e55 before MAME flip-Y (tiles-1) offset
    ("jojobanr1", 0xc769da11ee8396b5), // was a6d468412d15e89d before flip-Y fix; 5a077cff02d27c25 before zoom rounding
];

#[test]
#[ignore = "needs real inbox archives"]
fn cps3_golden_frame_hashes() {
    let mut failures = Vec::new();
    for ((layout, archive), (golden_layout, expected)) in SETS.iter().zip(GOLDEN_F1500) {
        assert_eq!(layout, golden_layout);
        let mut s = open(layout, archive);
        for f in 1..=1500 {
            let mut input = Cps3CabinetInput::default();
            input.player1.coin = (600..606).contains(&f);
            input.player1.start = (660..666).contains(&f);
            s.run_frame(input).unwrap();
        }
        let actual = fnv(s.rgba_framebuffer().unwrap());
        if actual != *expected {
            failures.push(format!(
                "{layout}: expected {expected:016x} got {actual:016x}"
            ));
        }
    }
    assert!(failures.is_empty(), "golden mismatches: {failures:?}");
}

/// Scripted fight input for the alpha/zoom scene: coin, start, confirm character and
/// super art with LP taps, then loop a QCF,QCF+LP super-art motion with walk-ins.
fn fight_input(f: u64) -> Cps3CabinetInput {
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

const FIGHT_SETS: &[(&str, &str)] = &[("sfiii3n", "sfiii3"), ("jojobanr1", "jojoba")];

#[test]
#[ignore = "needs real inbox archives"]
fn cps3_fight_scene_diagnostics() {
    let last: u64 = std::env::var("CPS3_FIGHT_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2400);
    let dir = std::env::var_os("CPS3_DIAG_DIR").map(PathBuf::from);
    for (layout, archive) in FIGHT_SETS {
        let mut s = open(layout, archive);
        for f in 1..=last {
            let summary = s.run_frame(fight_input(f)).unwrap();
            if f >= 1400 && f % 100 == 0 {
                let r = summary.sprite_preview;
                let rgba = s.rgba_framebuffer().unwrap();
                eprintln!(
                    "{layout} f{f}: hash {:016x} colours {} alpha_px {} alpha_entries {} zoom_tiles {} tilemap_alpha {}",
                    fnv(rgba),
                    colours(rgba),
                    r.alpha_pixels_blended,
                    r.alpha_entries_blended,
                    r.non_unity_sprite_zoom_tiles_drawn,
                    r.tilemap_alpha_tiles_blended
                );
                if let Some(d) = &dir {
                    ppm(d.join(format!("{layout}_fight_f{f}.ppm")), rgba);
                }
            }
        }
    }
}

/// Golden fight-scene frames (fight_input script). sfiii3n f2000 carries 15 alpha
/// (shadow) entries / 3028 OR-blended pixels; jojobanr1 f2000 carries 67 zoomed tiles and
/// locks MAME drawgfxzoom rounding/stepping (2026-10-14).
const GOLDEN_FIGHT: &[(&str, u64, u64)] = &[
    ("sfiii3n", 2000, 0xaa9f47d703ede1c5),
    (
        "jojobanr1",
        2000,
        0x5e501092e3d6be7d, /* was 63a2cd7455c60195 before flip-Y fix */
    ),
];

#[test]
#[ignore = "needs real inbox archives"]
fn cps3_golden_fight_frame_hashes() {
    let mut failures = Vec::new();
    for ((layout, archive), (golden_layout, frame, expected)) in FIGHT_SETS.iter().zip(GOLDEN_FIGHT)
    {
        assert_eq!(layout, golden_layout);
        let mut s = open(layout, archive);
        for f in 1..=*frame {
            s.run_frame(fight_input(f)).unwrap();
        }
        let actual = fnv(s.rgba_framebuffer().unwrap());
        if actual != *expected {
            failures.push(format!(
                "{layout} f{frame}: expected {expected:016x} got {actual:016x}"
            ));
        }
    }
    assert!(failures.is_empty(), "golden mismatches: {failures:?}");
}

#[test]
#[ignore = "needs real inbox archives"]
fn cps3_crtc_visible_area_matches_384x224() {
    for (layout, archive) in SETS {
        let mut s = open(layout, archive);
        for f in 1..=2000 {
            s.run_frame(fight_input(f)).unwrap();
            if f == 1500 || f == 2000 {
                let regs = s.ppu_render_view().unwrap().registers();
                let words: Vec<String> = regs[0x60..0x80]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| format!("{:08x}", u32::from_be_bytes([c[0], c[1], c[2], c[3]])))
                    .collect();
                eprintln!("{layout} f{f} crtc {}", words.join(" "));
                let w = |i: usize| {
                    u32::from_be_bytes([
                        regs[0x60 + i * 4],
                        regs[0x61 + i * 4],
                        regs[0x62 + i * 4],
                        regs[0x63 + i * 4],
                    ])
                }; /* MAME screen_update: width = (zoom[1]>>16) - (zoom[0]&0xffff), height = (zoom[5]>>16) - (zoom[4]&0xffff) */
                assert_eq!(
                    (
                        (w(1) >> 16) - (w(0) & 0xffff),
                        (w(5) >> 16) - (w(4) & 0xffff)
                    ),
                    (384, 224),
                    "{layout} CRTC visible area"
                );
                assert_eq!(
                    (w(3) & 0xff, w(7) & 0xff),
                    (0x40, 0x40),
                    "{layout} fullscreen zoom unity"
                );
            }
        }
    }
}

fn bench_input(frame: u64, coin_frame: u64) -> Cps3CabinetInput {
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

#[test]
#[ignore = "release profiling over real inbox archives"]
fn cps3_spike_profile() {
    use std::collections::HashMap;
    use std::time::Instant;
    let mut s = open("sfiii3n", "sfiii3");
    let coin = 600;
    for f in 1..=950 {
        s.run_frame(bench_input(f, coin)).unwrap();
    }
    let mut hot: HashMap<u32, (f64, u64)> = HashMap::new();
    for f in 951..=1060 {
        let input = bench_input(f, coin);
        let t0 = Instant::now();
        let mut cpu_ms = 0.0;
        let mut max_chunk = (0.0, 0u32);
        loop {
            let pc = s.cpu_checkpoint().pc;
            let d0 = s
                .ppu_state()
                .map(|p| {
                    (
                        p.character_dma_trigger_count(),
                        p.palette_dma_trigger_count(),
                    )
                })
                .unwrap_or_default();
            let c0 = Instant::now();
            let st = s.step(input, 1000).unwrap();
            let ms = c0.elapsed().as_secs_f64() * 1e3;
            if ms > 1.0 {
                let d1 = s
                    .ppu_state()
                    .map(|p| {
                        (
                            p.character_dma_trigger_count(),
                            p.palette_dma_trigger_count(),
                        )
                    })
                    .unwrap_or_default();
                eprintln!(
                    "  slow chunk f{f} {ms:.2}ms pc {pc:08x} -> {:08x} chardma +{} paldma +{}",
                    s.cpu_checkpoint().pc,
                    d1.0 - d0.0,
                    d1.1 - d0.1
                );
            }
            cpu_ms += ms;
            let e = hot.entry(pc & !0xff).or_default();
            e.0 += ms;
            e.1 += 1;
            if ms > max_chunk.0 {
                max_chunk = (ms, pc);
            }
            if st.vblank_risen {
                break;
            }
        }
        let r0 = Instant::now();
        let rep = s.render_sprite_preview().unwrap();
        let render_ms = r0.elapsed().as_secs_f64() * 1e3;
        let total = t0.elapsed().as_secs_f64() * 1e3;
        if total > 12.0 {
            eprintln!(
                "f{f} total {total:.2} cpu {cpu_ms:.2} render {render_ms:.2} maxchunk {:.2}@{:08x} tiles {} px {} tm {}",
                max_chunk.0,
                max_chunk.1,
                rep.tile_instances_drawn,
                rep.pixel_samples_examined,
                rep.tilemap_tiles_drawn
            );
        }
    }
    let mut v: Vec<_> = hot.into_iter().collect();
    v.sort_by(|a, b| b.1.0.total_cmp(&a.1.0));
    for (pc, (ms, n)) in v.iter().take(12) {
        eprintln!(
            "hot {pc:08x} {ms:.1} ms over {n} chunks ({:.3} ms/chunk)",
            ms / *n as f64
        );
    }
}

/// SOFA enhancement contract (super-resolution / interpolation / render-scale run on the
/// host after `lgemu-arcade` `ArcadeMachine::present_frame` uploads the CPU framebuffer;
/// arcade cores report no internal render scale). The CPS-3 side must publish one opaque
/// 384x224 RGBA frame per `run_frame`, with a monotonic frame index and deterministic bytes.
#[test]
#[ignore = "needs real inbox archives"]
fn cps3_frames_satisfy_sofa_cpu_upload_contract() {
    use lgemu_cps3::{
        CPS3_SPRITE_PREVIEW_FRAME_HEIGHT, CPS3_SPRITE_PREVIEW_FRAME_RGBA_BYTES,
        CPS3_SPRITE_PREVIEW_FRAME_WIDTH,
    };
    assert_eq!(
        (
            CPS3_SPRITE_PREVIEW_FRAME_WIDTH,
            CPS3_SPRITE_PREVIEW_FRAME_HEIGHT
        ),
        (384, 224)
    );
    assert_eq!(CPS3_SPRITE_PREVIEW_FRAME_RGBA_BYTES, 384 * 224 * 4);
    let mut a = open("sfiii3n", "sfiii3");
    let mut b = open("sfiii3n", "sfiii3");
    let mut last = None;
    for f in 1..=900 {
        let sa = a.run_frame(fight_input(f)).unwrap();
        b.run_frame(fight_input(f)).unwrap();
        if let Some(prev) = last {
            assert_eq!(sa.frame, prev + 1, "frame index must be monotonic");
        }
        last = Some(sa.frame);
        if f % 150 == 0 {
            let fa = a.rgba_framebuffer().unwrap();
            assert_eq!(fa.len(), CPS3_SPRITE_PREVIEW_FRAME_RGBA_BYTES);
            assert!(
                fa.as_chunks::<4>().0.iter().all(|p| p[3] == 0xff),
                "frame {f} must be opaque"
            );
            assert_eq!(
                fa,
                b.rgba_framebuffer().unwrap(),
                "frame {f} must be deterministic"
            );
        }
    }
}
