//! Development-only per-frame timing and deterministic frame-hash evidence for local CPS-2 sets.
//!
//! Ignored tests require `LANGAME_CPS2_ROM_ROOT`; artifacts go to `LANGAME_CPS2_EVIDENCE_DIR`
//! (defaults to the system temp directory). Video-only: no QSound firmware is read.

use lgemu_cps2::*;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

type ManifestFn = fn() -> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError>;

const TIMING_FRAMES: u64 = 1800;
const HASH_FRAMES: &[u64] = &[300, 600, 900, 1200, 1500, 1800];
const HASH_SETS: &[&str] = &["sfa", "ssf2t", "xmcota", "vsav", "1944"];

/// (selected set, archive stem, manifest)
const SETS: &[(&str, &str, ManifestFn)] = &[
    ("1944", "1944", nineteen_forty_four_research_board_manifest),
    ("19xx", "19xx", nineteen_xx_research_board_manifest),
    ("armwar", "armwar", armwar_research_board_manifest),
    ("avsp", "avsp", avsp_research_board_manifest),
    ("batcir", "batcir", batcir_research_board_manifest),
    ("choko", "choko", choko_research_board_manifest),
    ("csclub", "csclub", csclub_research_board_manifest),
    ("cybots", "cybots", cybots_research_board_manifest),
    ("ddsom", "ddsom", ddsom_research_board_manifest),
    ("ddtod", "ddtod", ddtod_research_board_manifest),
    ("dimahoo", "dimahoo", dimahoo_research_board_manifest),
    ("dstlk", "dstlk", dstlk_research_board_manifest),
    ("ecofghtr", "ecofghtr", ecofghtr_research_board_manifest),
    ("gigawing", "gigawing", gigawing_research_board_manifest),
    ("hsf2", "hsf2", hsf2_research_board_manifest),
    ("jyangoku", "jyangoku", jyangoku_research_board_manifest),
    ("megaman2", "megaman2", megaman2_research_board_manifest),
    ("mmatrix", "mmatrix", mmatrix_research_board_manifest),
    ("mpang", "mpang", mpang_research_board_manifest),
    ("msh", "msh", msh_research_board_manifest),
    ("mshvsf", "mshvsf", mshvsf_research_board_manifest),
    ("mvsc", "mvsc", mvsc_research_board_manifest),
    ("nwarr", "nwarr", nwarr_research_board_manifest),
    ("progeara", "progear", progeara_research_board_manifest),
    ("pzloop2", "pzloop2", pzloop2_research_board_manifest),
    ("qndream", "qndream", qndream_research_board_manifest),
    ("ringdest", "ringdest", ringdest_research_board_manifest),
    ("sfa", "sfa", sfa_research_board_manifest),
    ("sfa2", "sfa2", sfa2_research_board_manifest),
    ("sfa3", "sfa3", sfa3_research_board_manifest),
    ("sfz2al", "sfz2al", sfz2al_research_board_manifest),
    ("sgemf", "sgemf", sgemf_research_board_manifest),
    ("pfghtj", "sgemf", pfghtj_research_board_manifest),
    ("vsava", "vsav", vsava_research_board_manifest),
    ("gigawingh", "gigawing", gigawingh_research_board_manifest),
    (
        "1944u",
        "1944",
        nineteen_forty_four_u_research_board_manifest,
    ),
    ("xmcotau", "xmcota", xmcotau_research_board_manifest),
    ("dstlka", "dstlk", dstlka_research_board_manifest),
    ("ssf2ta", "ssf2t", ssf2ta_research_board_manifest),
    ("ringdesth", "ringdest", ringdesth_research_board_manifest),
    ("mshvsfa", "mshvsf", mshvsfa_research_board_manifest),
    ("batcirj", "batcir", batcirj_research_board_manifest),
    ("ecofghtru", "ecofghtr", ecofghtru_research_board_manifest),
    ("ddtodu", "ddtod", ddtodu_research_board_manifest),
    ("ssf2tu", "ssf2t", ssf2tu_research_board_manifest),
    ("avspj", "avsp", avspj_research_board_manifest),
    ("dstlku", "dstlk", dstlku_research_board_manifest),
    ("ringdesta", "ringdest", ringdesta_research_board_manifest),
    ("armwaru", "armwar", armwaru_research_board_manifest),
    ("xmvsfa", "xmvsf", xmvsfa_research_board_manifest),
    ("batcira", "batcir", batcira_research_board_manifest),
    ("vsavu", "vsav", vsavu_research_board_manifest),
    ("sgemfa", "sgemf", sgemfa_research_board_manifest),
    ("avspu", "avsp", avspu_research_board_manifest),
    ("ddtodj", "ddtod", ddtodj_research_board_manifest),
    ("mvscu", "mvsc", mvscu_research_board_manifest),
    ("sfa3u", "sfa3", sfa3u_research_board_manifest),
    ("hsf2a", "hsf2", hsf2a_research_board_manifest),
    ("mmatrixj", "mmatrix", mmatrixj_research_board_manifest),
    (
        "1944j",
        "1944",
        nineteen_forty_four_j_research_board_manifest,
    ),
    ("dimahoou", "dimahoo", dimahoou_research_board_manifest),
    ("mshvsfu", "mshvsf", mshvsfu_research_board_manifest),
    ("spf2t", "spf2t", spf2t_research_board_manifest),
    ("ssf2", "ssf2", ssf2_research_board_manifest),
    ("ssf2t", "ssf2t", ssf2t_research_board_manifest),
    ("vhunt2", "vhunt2", vhunt2_research_board_manifest),
    ("vsav", "vsav", vsav_research_board_manifest),
    ("vsav2", "vsav2", vsav2_research_board_manifest),
    ("xmcota", "xmcota", xmcota_research_board_manifest),
    ("xmvsf", "xmvsf", xmvsf_research_board_manifest),
    ("mmancp2u", "megaman", mmancp2u_research_board_manifest),
];

/// Nearest-rank percentile over nanosecond samples; `p` in 0..=100.
fn percentile(sorted: &[u128], p: u32) -> u128 {
    assert!(!sorted.is_empty() && p <= 100);
    let rank = ((u128::from(p) * sorted.len() as u128).div_ceil(100)).max(1) as usize;
    sorted[rank - 1]
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Earliest frame at which coins are inserted. CPS-2 programs run their boot self-test
/// (RAM/ROM/EEPROM checks, QSound logo) first and do not poll coin/start until the attract
/// loop; a coin at frame 60 is dropped while one at frame 300 is credited (see milestone 3).
const COIN_FRAME: u64 = 600;

/// Scripted input: coin held 8 frames from `COIN_FRAME`, then start pulses (8 frames each)
/// every 60 frames for 5 s, then periodic direction/button activity for gameplay.
fn scripted_input(frame: u64) -> Cps2ExecutionProbeInput {
    let mut p1 = Cps2ExecutionProbePlayerInput::default();
    let start_window = COIN_FRAME + 60..COIN_FRAME + 360;
    if (COIN_FRAME..COIN_FRAME + 8).contains(&frame) {
        p1.coin = true;
    } else if start_window.contains(&frame) {
        p1.start = (frame - COIN_FRAME) % 60 < 8;
    } else if frame >= start_window.end {
        p1.right = (frame / 30).is_multiple_of(2);
        p1.left = (frame / 30) % 2 == 1;
        p1.up = (frame / 45).is_multiple_of(3);
        p1.button_1 = frame % 16 < 4;
        p1.button_4 = frame % 24 < 4;
    }
    let mut input = Cps2ExecutionProbeInput {
        player1: p1,
        ..Cps2ExecutionProbeInput::default()
    };
    input.player1_paddle = (frame as u8).wrapping_mul(3);
    input
}

fn evidence_dir() -> PathBuf {
    let dir = std::env::var_os("LANGAME_CPS2_EVIDENCE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("lgemu-cps2-evidence"));
    fs::create_dir_all(&dir).expect("create evidence dir");
    dir
}

fn open_media(root: &Path, archive: &str, selected: &str) -> Option<Cps2Media> {
    let path = root.join(format!("{archive}.zip"));
    let file = File::open(&path).ok()?;
    let mut reader = BufReader::new(file);
    let mut digest = Sha256::new();
    let mut len = 0_u64;
    let mut buf = [0_u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf).expect("read archive");
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
        len += n as u64;
    }
    let manifest = Cps2ContentManifest::new(selected, len, digest.finalize().into())
        .expect("canonical manifest");
    Some(
        Cps2Media::parse_candidate_from_path(&path, &manifest)
            .unwrap_or_else(|e| panic!("{selected} media contract: {e}")),
    )
}

struct RunResult {
    frame_ns: Vec<u128>,
    hashes: Vec<(u64, String)>,
}

fn run_set(
    media: &Cps2Media,
    manifest: ManifestFn,
    selected: &str,
    frames: u64,
    png_dir: Option<&Path>,
) -> RunResult {
    let execution = manifest()
        .unwrap_or_else(|e| panic!("{selected} manifest: {e}"))
        .bind_media(media)
        .unwrap_or_else(|e| panic!("{selected} bind: {e}"))
        .prepare()
        .unwrap_or_else(|e| panic!("{selected} prepare: {e}"));
    let mut probe = execution
        .open_main_audio_probe()
        .unwrap_or_else(|e| panic!("{selected} probe: {e}"));
    let mut frame_ns = Vec::with_capacity(frames as usize);
    let mut hashes = Vec::new();
    for frame in 1..=frames {
        let input = scripted_input(frame);
        let start = Instant::now();
        probe
            .run_frame(input)
            .unwrap_or_else(|e| panic!("{selected} frame {frame}: {e}"));
        frame_ns.push(start.elapsed().as_nanos());
        if HASH_FRAMES.contains(&frame) {
            let out = probe.main_cpu().output();
            hashes.push((frame, sha256_hex(out.rgba)));
            if let Some(dir) = png_dir {
                let path = dir.join(format!("{selected}_f{frame:04}.png"));
                write_png(&path, out.width, out.height, out.rgba);
            }
        }
    }
    assert!(probe.fault_reason().is_none(), "{selected} faulted");
    RunResult { frame_ns, hashes }
}

fn write_png(path: &Path, width: usize, height: usize, rgba: &[u8]) {
    let file = BufWriter::new(File::create(path).expect("create png"));
    let mut encoder = png::Encoder::new(file, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    writer.write_image_data(rgba).expect("png data");
}

fn rom_root() -> PathBuf {
    PathBuf::from(std::env::var_os("LANGAME_CPS2_ROM_ROOT").expect("set LANGAME_CPS2_ROM_ROOT"))
}

#[test]
#[ignore = "requires LANGAME_CPS2_ROM_ROOT; development timing evidence"]
fn local_sets_per_frame_timing_report() {
    let root = rom_root();
    let filter = std::env::var("LANGAME_CPS2_TIMING_SET").ok();
    let dir = evidence_dir();
    let mut out = File::create(dir.join("frame_timing.tsv")).expect("timing tsv");
    writeln!(out, "set\tframes\tp50_ms\tp99_ms\tmax_ms\tmean_ms\tstatus").unwrap();
    for &(selected, archive, manifest) in SETS {
        if filter.as_deref().is_some_and(|f| f != selected) {
            continue;
        }
        let Some(media) = open_media(&root, archive, selected) else {
            writeln!(out, "{selected}\t0\t-\t-\t-\t-\tmissing {archive}.zip").unwrap();
            continue;
        };
        let result = run_set(&media, manifest, selected, TIMING_FRAMES, None);
        let mut sorted = result.frame_ns.clone();
        sorted.sort_unstable();
        let ms = |ns: u128| ns as f64 / 1e6;
        let mean = sorted.iter().sum::<u128>() / sorted.len() as u128;
        let line = format!(
            "{selected}\t{}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\tok",
            sorted.len(),
            ms(percentile(&sorted, 50)),
            ms(percentile(&sorted, 99)),
            ms(*sorted.last().unwrap()),
            ms(mean)
        );
        println!("{line}");
        writeln!(out, "{line}").unwrap();
    }
}

#[test]
#[ignore = "requires LANGAME_CPS2_ROM_ROOT; deterministic frame-hash evidence"]
fn local_sets_frame_hashes_are_deterministic() {
    let root = rom_root();
    let dir = evidence_dir();
    let png_dir = dir.join("frames");
    fs::create_dir_all(&png_dir).unwrap();
    let mut out = File::create(dir.join("frame_hashes.tsv")).expect("hash tsv");
    writeln!(out, "set\tframe\tsha256_rgba").unwrap();
    let last = *HASH_FRAMES.last().unwrap();
    for &name in HASH_SETS {
        let &(selected, archive, manifest) = SETS.iter().find(|s| s.0 == name).unwrap();
        let media =
            open_media(&root, archive, selected).unwrap_or_else(|| panic!("{archive}.zip missing"));
        let first = run_set(&media, manifest, selected, last, Some(&png_dir));
        let second = run_set(&media, manifest, selected, last, None);
        assert_eq!(
            first.hashes, second.hashes,
            "{selected} frame hashes are not deterministic"
        );
        for (frame, hash) in &first.hashes {
            writeln!(out, "{selected}\t{frame}\t{hash}").unwrap();
        }
    }
}

/// Evidence that coin + start change guest state: for each set, the scripted run must
/// diverge from an input-free run after the coin frame, and both runs agree before it.
#[test]
#[ignore = "requires LANGAME_CPS2_ROM_ROOT; credit/start evidence"]
fn local_coin_and_start_reach_gameplay() {
    let root = rom_root();
    let png_dir = evidence_dir().join("credit");
    fs::create_dir_all(&png_dir).unwrap();
    for name in ["1944", "sfa", "xmcota"] {
        let &(selected, archive, manifest) = SETS.iter().find(|s| s.0 == name).unwrap();
        let media = open_media(&root, archive, selected).unwrap();
        let open = || {
            manifest()
                .unwrap()
                .bind_media(&media)
                .unwrap()
                .prepare()
                .unwrap()
                .open_main_audio_probe()
                .unwrap()
        };
        let (mut scripted, mut idle) = (open(), open());
        let mut diverged_at = None;
        for frame in 1..=1800 {
            scripted.run_frame(scripted_input(frame)).unwrap();
            idle.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
            let a = scripted.main_cpu().output();
            if frame < COIN_FRAME {
                assert_eq!(
                    a.rgba,
                    idle.main_cpu().output().rgba,
                    "{selected} diverged before coin at {frame}"
                );
            } else if diverged_at.is_none() && a.rgba != idle.main_cpu().output().rgba {
                diverged_at = Some(frame);
            }
            if [COIN_FRAME + 30, COIN_FRAME + 120, 1200, 1500, 1800].contains(&frame) {
                write_png(
                    &png_dir.join(format!("{selected}_coin_f{frame:04}.png")),
                    a.width,
                    a.height,
                    a.rgba,
                );
                let b = idle.main_cpu().output();
                write_png(
                    &png_dir.join(format!("{selected}_idle_f{frame:04}.png")),
                    b.width,
                    b.height,
                    b.rgba,
                );
            }
        }
        let at =
            diverged_at.unwrap_or_else(|| panic!("{selected}: coin/start had no visible effect"));
        println!("{selected}: scripted run diverged from idle at frame {at}");
        assert!(
            at < COIN_FRAME + 120,
            "{selected}: credit not reflected within 2 s (frame {at})"
        );
    }
}

/// Diagnostic: coin/start pulse experiment driven by env vars
/// `LANGAME_CPS2_PROBE_SET`, `LANGAME_CPS2_COIN_AT`, `LANGAME_CPS2_HOLD`, `LANGAME_CPS2_FRAMES`.
#[test]
#[ignore = "requires LANGAME_CPS2_ROM_ROOT; coin pulse diagnostic"]
fn local_coin_pulse_probe() {
    let env = |k: &str, d: u64| {
        std::env::var(k)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(d)
    };
    let name = std::env::var("LANGAME_CPS2_PROBE_SET").unwrap_or_else(|_| "1944".into());
    let coin_at = env("LANGAME_CPS2_COIN_AT", 600);
    let hold = env("LANGAME_CPS2_HOLD", 8);
    let frames = env("LANGAME_CPS2_FRAMES", 1200);
    let &(selected, archive, manifest) = SETS.iter().find(|s| s.0 == name).unwrap();
    let media = open_media(&rom_root(), archive, selected).unwrap();
    let dir = evidence_dir().join("probe");
    fs::create_dir_all(&dir).unwrap();
    let mut probe = manifest()
        .unwrap()
        .bind_media(&media)
        .unwrap()
        .prepare()
        .unwrap()
        .open_main_audio_probe()
        .unwrap();
    for frame in 1..=frames {
        let mut input = Cps2ExecutionProbeInput::default();
        input.player1.coin = (coin_at..coin_at + hold).contains(&frame);
        input.player1.start = (coin_at + 60..coin_at + 60 + hold).contains(&frame);
        probe.run_frame(input).unwrap();
        if frame % 60 == 0 {
            let out = probe.main_cpu().output();
            write_png(
                &dir.join(format!("{selected}_c{coin_at}_h{hold}_f{frame:04}.png")),
                out.width,
                out.height,
                out.rgba,
            );
        }
    }
    println!("{:?}", probe.main_cpu().access_diagnostics());
}

fn open_probe(selected: &str) -> Cps2MainAudioExecutionProbe {
    let &(selected, archive, manifest) = SETS.iter().find(|s| s.0 == selected).unwrap();
    let media = open_media(&rom_root(), archive, selected).unwrap();
    manifest()
        .unwrap()
        .bind_media(&media)
        .unwrap()
        .prepare()
        .unwrap()
        .open_main_audio_probe()
        .unwrap()
}

/// Boots `name` once to let the game initialise its EEPROM, patches one config byte
/// (and its mirror copy at +0x30) and saves the image as `<dir>/<name>_cfg.nv`.
fn configured_eeprom(name: &str, byte: usize, value: u8, dir: &Path) -> Vec<u8> {
    let mut probe = open_probe(name);
    for _ in 0..1200 {
        probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
    }
    let mut image = probe.export_eeprom_nvram();
    assert_ne!(
        image[byte], value,
        "{name}: default already has the requested setting"
    );
    image[byte] = value;
    image[byte + 0x30] = value;
    fs::write(
        dir.join(format!("{name}_cfg_b{byte:02x}_v{value}.nv")),
        &image,
    )
    .unwrap();
    image
}

fn frame_hash(probe: &Cps2MainAudioExecutionProbe) -> String {
    sha256_hex(probe.main_cpu().output().rgba)
}

fn save_png(probe: &Cps2MainAudioExecutionProbe, dir: &Path, name: &str) {
    let out = probe.main_cpu().output();
    write_png(
        &dir.join(format!("{name}.png")),
        out.width,
        out.height,
        out.rgba,
    );
}

/// EEPROM image written by the game survives a power cycle: run, export, cold-boot a new
/// machine with the image, and the game neither re-initialises it nor loses any cell.
#[test]
#[ignore = "requires LANGAME_CPS2_ROM_ROOT; EEPROM persistence evidence"]
fn local_eeprom_nvram_survives_restart() {
    let dir = evidence_dir().join("m5");
    fs::create_dir_all(&dir).unwrap();
    let mut report = File::create(dir.join("eeprom_nvram.txt")).unwrap();
    for name in ["sfa", "1944", "xmcota"] {
        let mut first = open_probe(name);
        assert_eq!(
            first.export_eeprom_nvram(),
            vec![0xff; CPS2_EEPROM_NVRAM_BYTES]
        );
        for frame in 1..=900 {
            first.run_frame(scripted_input(frame)).unwrap();
        }
        let image = first.export_eeprom_nvram();
        assert_eq!(image.len(), CPS2_EEPROM_NVRAM_BYTES);
        assert!(
            image.iter().any(|&b| b != 0xff),
            "{name} never initialised its EEPROM"
        );
        fs::write(dir.join(format!("{name}.nv")), &image).unwrap();

        let mut rebooted = open_probe(name);
        rebooted
            .import_eeprom_nvram(&fs::read(dir.join(format!("{name}.nv"))).unwrap())
            .unwrap();
        assert_eq!(rebooted.export_eeprom_nvram(), image);
        let mut blank = open_probe(name);
        let mut first_divergence = None;
        for frame in 1..=900 {
            rebooted.run_frame(scripted_input(frame)).unwrap();
            blank.run_frame(scripted_input(frame)).unwrap();
            if first_divergence.is_none() && frame_hash(&rebooted) != frame_hash(&blank) {
                first_divergence = Some(frame);
            }
        }
        // The game may legitimately update bookkeeping words (e.g. play counters) on boot;
        // everything else must be the restored image, proving the cells were read back.
        let after = rebooted.export_eeprom_nvram();
        let changed: Vec<usize> = (0..64)
            .filter(|w| after[w * 2..w * 2 + 2] != image[w * 2..w * 2 + 2])
            .collect();
        assert!(
            changed.len() <= 4,
            "{name} re-initialised its EEPROM: words {changed:?}"
        );
        assert!(
            rebooted.import_eeprom_nvram(&image).is_err(),
            "import after boot must be rejected"
        );
        let used = image.chunks(2).filter(|w| w != &[0xff, 0xff]).count();
        let deltas: Vec<String> = changed
            .iter()
            .map(|w| {
                format!(
                    "w{w:02x}:{:04x}->{:04x}",
                    u16::from_be_bytes([image[w * 2], image[w * 2 + 1]]),
                    u16::from_be_bytes([after[w * 2], after[w * 2 + 1]])
                )
            })
            .collect();
        writeln!(report, "{name}\tnon_blank_words={used}/64\tboot_divergence_vs_blank_frame={first_divergence:?}\tupdated_after_reboot={deltas:?}").unwrap();
    }
}

/// Save state mid-game, then (a) restore into a brand-new machine and (b) restore into the
/// original after it ran ahead; every subsequent frame hash must equal the continuous run.
#[test]
#[ignore = "requires LANGAME_CPS2_ROM_ROOT; save-state determinism evidence"]
fn local_save_state_resume_matches_continuous() {
    const SAVE_AT: u64 = 1200;
    const END: u64 = 1800;
    let dir = evidence_dir().join("m5");
    fs::create_dir_all(&dir).unwrap();
    let mut report = File::create(dir.join("save_state_determinism.tsv")).unwrap();
    writeln!(
        report,
        "set\tstate_bytes\tcompared_frames\tfresh_restore\tsame_probe_restore\tfinal_hash"
    )
    .unwrap();
    for name in ["sfa", "1944"] {
        let mut continuous = open_probe(name);
        for frame in 1..=SAVE_AT {
            continuous.run_frame(scripted_input(frame)).unwrap();
        }
        let state = continuous.save_state().unwrap();
        let mut reference = Vec::new();
        for frame in SAVE_AT + 1..=END {
            continuous.run_frame(scripted_input(frame)).unwrap();
            reference.push(frame_hash(&continuous));
        }
        save_png(&continuous, &dir, &format!("{name}_continuous_f{END}"));

        let mut fresh = open_probe(name);
        fresh.load_state(&state).unwrap();
        assert_eq!(fresh.main_cpu().frame(), SAVE_AT);
        let mut fresh_hashes = Vec::new();
        for frame in SAVE_AT + 1..=END {
            fresh.run_frame(scripted_input(frame)).unwrap();
            fresh_hashes.push(frame_hash(&fresh));
        }
        save_png(&fresh, &dir, &format!("{name}_restored_f{END}"));
        let fresh_mismatch = reference
            .iter()
            .zip(&fresh_hashes)
            .position(|(a, b)| a != b);

        continuous.load_state(&state).unwrap();
        let mut again = Vec::new();
        for frame in SAVE_AT + 1..=END {
            continuous.run_frame(scripted_input(frame)).unwrap();
            again.push(frame_hash(&continuous));
        }
        let same_mismatch = reference.iter().zip(&again).position(|(a, b)| a != b);
        writeln!(
            report,
            "{name}\t{}\t{}\t{}\t{}\t{}",
            state.len(),
            reference.len(),
            fresh_mismatch.map_or("identical".into(), |i| format!(
                "diverged@{}",
                SAVE_AT + 1 + i as u64
            )),
            same_mismatch.map_or("identical".into(), |i| format!(
                "diverged@{}",
                SAVE_AT + 1 + i as u64
            )),
            &reference.last().unwrap()[..16]
        )
        .unwrap();
        assert_eq!(fresh_mismatch, None, "{name}: fresh restore diverged");
        assert_eq!(same_mismatch, None, "{name}: same-probe restore diverged");
    }
}

/// Special cabinet inputs. Each case runs the same scripted credit/start, then compares a
/// run that drives the special input against one that does not; the guest must react.
#[test]
#[ignore = "requires LANGAME_CPS2_ROM_ROOT; special input evidence"]
fn local_special_inputs_reach_the_guest() {
    let dir = evidence_dir().join("m6");
    fs::create_dir_all(&dir).unwrap();
    let mut report = File::create(dir.join("special_inputs.tsv")).unwrap();
    writeln!(report, "case\tdiverged_at\tnote").unwrap();

    // pzloop2: absolute paddle positions through the IN0 mux (MAME joy_or_paddle_r).
    {
        let (mut a, mut b) = (open_probe("pzloop2"), open_probe("pzloop2"));
        let mut diverged = None;
        for frame in 1..=2400u64 {
            let mut still = Cps2ExecutionProbeInput::default();
            // Puzz Loop 2 needs a longer coin pulse (30 frames) to register a credit.
            still.player1.coin = (1500..1530).contains(&frame);
            still.player1.start = (1560..1590).contains(&frame);
            still.player1_paddle = 0x80;
            still.player2_paddle = 0x80;
            let mut moved = still;
            if frame > 1620 {
                moved.player1_paddle = (frame * 3) as u8;
            }
            if frame > 1620 {
                moved.player2_paddle = (frame * 5) as u8;
            }
            a.run_frame(moved).unwrap();
            b.run_frame(still).unwrap();
            if diverged.is_none() && frame_hash(&a) != frame_hash(&b) {
                diverged = Some(frame);
            }
        }
        save_png(&a, &dir, "pzloop2_paddle_moved_f2400");
        save_png(&b, &dir, "pzloop2_paddle_still_f2400");
        writeln!(report, "pzloop2_paddle\t{diverged:?}\tP1/P2 paddle sweep vs fixed 0x80 on mode select (from f1621), 2400 frames").unwrap();
        // With a blank EEPROM the game keeps the IN0 mux on the joystick word (0x804041 bit1=1),
        // so the paddle staying silent is the expected MAME behaviour; prove the mux path instead
        // through the joystick on the same mode-select screen.
        let (mut c, mut d) = (open_probe("pzloop2"), open_probe("pzloop2"));
        let mut joy_diverged = None;
        for frame in 1..=2400u64 {
            let mut still = Cps2ExecutionProbeInput::default();
            still.player1.coin = (1500..1530).contains(&frame);
            still.player1.start = (1560..1590).contains(&frame);
            let mut moved = still;
            moved.player1.right = frame > 1620 && frame % 30 < 6;
            c.run_frame(moved).unwrap();
            d.run_frame(still).unwrap();
            if joy_diverged.is_none() && frame_hash(&c) != frame_hash(&d) {
                joy_diverged = Some(frame);
            }
        }
        save_png(&c, &dir, "pzloop2_joystick_right_f2400");
        writeln!(report, "pzloop2_joystick\t{joy_diverged:?}\tP1 right taps on mode select vs idle; paddle silent because blank-EEPROM game selects joystick word").unwrap();
        assert!(
            joy_diverged.is_some(),
            "pzloop2 ignored the joystick on the IN0 mux"
        );
    }

    // ddsom (cps2_4p4b): EEPROM config byte 0x01 = 0x0a selects the 4-player cabinet
    // (found by local_eeprom_input_search: default 0x02 = 2 players, 0x04 enables P3 only,
    // 0x0a/0x0b accept COIN4). Blank-EEPROM default is the 2-player cabinet.
    for (slot, label) in [(3usize, "ddsom_player3"), (4, "ddsom_player4")] {
        let image = configured_eeprom("ddsom", 0x01, 0x0a, &dir);
        let (mut a, mut b) = (open_probe("ddsom"), open_probe("ddsom"));
        a.import_eeprom_nvram(&image).unwrap();
        b.import_eeprom_nvram(&image).unwrap();
        let mut diverged = None;
        for frame in 1..=1500u64 {
            let mut p = Cps2ExecutionProbePlayerInput {
                coin: (COIN_FRAME..COIN_FRAME + 30).contains(&frame),
                start: (COIN_FRAME + 60..COIN_FRAME + 90).contains(&frame),
                ..Default::default()
            };
            if frame > COIN_FRAME + 150 {
                p.right = (frame / 30) % 2 == 0;
                p.button_1 = frame % 16 < 4;
            }
            let extra = if slot == 3 {
                Cps2ExtraPlayersInput {
                    player3: p,
                    ..Default::default()
                }
            } else {
                Cps2ExtraPlayersInput {
                    player4: p,
                    ..Default::default()
                }
            };
            a.set_extra_player_input(extra);
            let shared = Cps2ExecutionProbeInput::default();
            a.run_frame(shared).unwrap();
            b.run_frame(shared).unwrap();
            if diverged.is_none() && frame_hash(&a) != frame_hash(&b) {
                diverged = Some(frame);
            }
            if frame == COIN_FRAME + 45 || frame == COIN_FRAME + 120 || frame == 1500 {
                save_png(&a, &dir, &format!("{label}_f{frame:04}"));
            }
        }
        writeln!(report, "{label}\t{diverged:?}\t4-player EEPROM (byte 0x01=0x0a); P{slot} coin@600 start@660 then moves").unwrap();
        assert!(
            diverged.is_some_and(|f| (COIN_FRAME..COIN_FRAME + 180).contains(&f)),
            "ddsom ignored P{slot}"
        );
    }

    // avsp (cps2_3p3b): EEPROM config byte 0x05 = 0 selects the 3-player cabinet.
    {
        let image = configured_eeprom("avsp", 0x05, 0, &dir);
        let (mut a, mut b) = (open_probe("avsp"), open_probe("avsp"));
        a.import_eeprom_nvram(&image).unwrap();
        b.import_eeprom_nvram(&image).unwrap();
        let mut diverged = None;
        for frame in 1..=1500u64 {
            let mut p3 = Cps2ExecutionProbePlayerInput {
                coin: (COIN_FRAME..COIN_FRAME + 30).contains(&frame),
                start: (COIN_FRAME + 60..COIN_FRAME + 90).contains(&frame),
                ..Default::default()
            };
            if frame > COIN_FRAME + 150 {
                p3.right = (frame / 30) % 2 == 0;
                p3.button_1 = frame % 16 < 4;
            }
            a.set_extra_player_input(Cps2ExtraPlayersInput {
                player3: p3,
                ..Default::default()
            });
            a.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
            b.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
            if diverged.is_none() && frame_hash(&a) != frame_hash(&b) {
                diverged = Some(frame);
            }
            if frame == COIN_FRAME + 45 || frame == 1500 {
                save_png(&a, &dir, &format!("avsp_player3_f{frame:04}"));
            }
        }
        writeln!(report, "avsp_player3\t{diverged:?}\t3-player EEPROM (byte 0x05=0); P3 coin@600 start@660 then moves").unwrap();
        assert!(
            diverged.is_some_and(|f| (COIN_FRAME..COIN_FRAME + 120).contains(&f)),
            "avsp ignored P3"
        );
    }

    // pzloop2 paddle mode: EEPROM config byte 0x0c = 2 makes the game clear the coin
    // counter 2 line (0x804041 bit 1), so IN0 carries the paddles (MAME joy_or_paddle_r).
    {
        let image = configured_eeprom("pzloop2", 0x0c, 2, &dir);
        let (mut a, mut b) = (open_probe("pzloop2"), open_probe("pzloop2"));
        a.import_eeprom_nvram(&image).unwrap();
        b.import_eeprom_nvram(&image).unwrap();
        let mut diverged = None;
        for frame in 1..=3000u64 {
            let mut still = Cps2ExecutionProbeInput::default();
            still.player1.coin = (1500..1530).contains(&frame);
            still.player1.start = (1560..1590).contains(&frame);
            still.player1.button_1 = (2000..2006).contains(&frame) || (2300..2306).contains(&frame);
            still.player1_paddle = 0x80;
            still.player2_paddle = 0x80;
            let mut moved = still;
            if frame > 1620 {
                moved.player1_paddle = 0x80u8.wrapping_add((frame * 8) as u8);
                moved.player2_paddle = 0x80u8.wrapping_add((frame * 8) as u8);
            }
            a.run_frame(moved).unwrap();
            b.run_frame(still).unwrap();
            if diverged.is_none() && frame_hash(&a) != frame_hash(&b) {
                diverged = Some(frame);
            }
            if frame == 1800 || frame == 2400 || frame == 3000 {
                save_png(&a, &dir, &format!("pzloop2_paddlemode_moved_f{frame:04}"));
                save_png(&b, &dir, &format!("pzloop2_paddlemode_still_f{frame:04}"));
            }
        }
        let reads = a.main_cpu().access_diagnostics().analog_input0_read_count;
        writeln!(report, "pzloop2_paddle_mode\t{diverged:?}\tpaddle EEPROM (byte 0x0c=2); P1+P2 paddles +8/frame from f1621 vs fixed 0x80; paddle-word reads={reads}").unwrap();
        assert!(reads > 0, "pzloop2 never selected the paddle word");
        assert!(
            diverged.is_some_and(|f| f > 1620),
            "pzloop2 ignored the paddle"
        );
    }

    // ecofghtr spinner (MAME default "Use Spinners: Yes"): P1 dial turns during play.
    {
        let (mut a, mut b) = (open_probe("ecofghtr"), open_probe("ecofghtr"));
        let mut diverged = None;
        for frame in 1..=1800u64 {
            let still = scripted_input(frame);
            let mut moved = still;
            if frame > 1100 {
                // Clockwise for 2 s, then counter-clockwise, 4 counts per frame.
                let t = frame - 1100;
                let phase = if (t / 120) % 2 == 0 {
                    t % 120
                } else {
                    120 - t % 120
                };
                moved.player1_paddle = (phase * 4) as u8;
            }
            a.run_frame(moved).unwrap();
            b.run_frame(still).unwrap();
            if diverged.is_none() && frame_hash(&a) != frame_hash(&b) {
                diverged = Some(frame);
            }
            if frame == 1160 || frame == 1800 {
                save_png(&a, &dir, &format!("ecofghtr_spinner_moved_f{frame:04}"));
                save_png(&b, &dir, &format!("ecofghtr_spinner_still_f{frame:04}"));
            }
        }
        let reads = a.main_cpu().access_diagnostics().analog_input0_read_count;
        writeln!(report, "ecofghtr_spinner\t{diverged:?}\tP1 dial back-and-forth from f1101 vs still; dial-word reads={reads}").unwrap();
        assert!(reads > 0, "ecofghtr never selected the dial word");
        assert!(
            diverged.is_some_and(|f| f > 1100),
            "ecofghtr ignored the spinner"
        );
    }

    // ecofghtr buttons still drive the game with the spinner layout selected.
    {
        let (mut a, mut b) = (open_probe("ecofghtr"), open_probe("ecofghtr"));
        let mut diverged = None;
        for frame in 1..=1800u64 {
            let mut idle_after_start = scripted_input(frame);
            if frame >= COIN_FRAME + 360 {
                idle_after_start.player1 = Cps2ExecutionProbePlayerInput::default();
            }
            a.run_frame(scripted_input(frame)).unwrap();
            b.run_frame(idle_after_start).unwrap();
            if diverged.is_none() && frame_hash(&a) != frame_hash(&b) {
                diverged = Some(frame);
            }
        }
        save_png(&a, &dir, "ecofghtr_buttons_f1800");
        writeln!(
            report,
            "ecofghtr_buttons\t{diverged:?}\tbuttons with spinner layout (Use Spinners: Yes)"
        )
        .unwrap();
        assert!(diverged.is_some());
    }
}

#[test]
fn nearest_rank_percentile_matches_reference_values() {
    let samples: Vec<u128> = (1..=100).collect();
    assert_eq!(percentile(&samples, 50), 50);
    assert_eq!(percentile(&samples, 99), 99);
    assert_eq!(percentile(&samples, 100), 100);
    assert_eq!(percentile(&samples, 0), 1);
    assert_eq!(percentile(&[7], 99), 7);
}

#[test]
fn scripted_input_is_a_pure_function_of_frame() {
    for frame in [1, 60, 90, 201, 777] {
        assert_eq!(scripted_input(frame), scripted_input(frame));
    }
    assert!(
        !scripted_input(60).player1.coin,
        "no coin during boot self-test"
    );
    assert!(scripted_input(COIN_FRAME).player1.coin);
    assert!(scripted_input(COIN_FRAME + 7).player1.coin);
    assert!(!scripted_input(COIN_FRAME + 8).player1.coin);
    assert!(scripted_input(COIN_FRAME + 60).player1.start);
    assert!(!scripted_input(COIN_FRAME + 68).player1.start);
}

#[test]
fn sha256_hex_matches_empty_input_digest() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
}

/// Development helper: boots `LANGAME_CPS2_SEARCH_SET` for 1200 frames and writes its
/// self-initialised EEPROM image to `m6/<set>_default.nv` (hex dump in `.txt`).
#[test]
#[ignore = "requires LANGAME_CPS2_ROM_ROOT; EEPROM default dump"]
fn local_dump_default_eeprom() {
    let dir = evidence_dir().join("m6");
    fs::create_dir_all(&dir).unwrap();
    let sets =
        std::env::var("LANGAME_CPS2_SEARCH_SET").unwrap_or_else(|_| "ddsom,avsp,pzloop2".into());
    for name in sets.split(',') {
        let mut probe = open_probe(name);
        for _ in 0..1200 {
            probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
        }
        let image = probe.export_eeprom_nvram();
        fs::write(dir.join(format!("{name}_default.nv")), &image).unwrap();
        let words: Vec<String> = image
            .chunks(2)
            .map(|w| format!("{:02x}{:02x}", w[0], w[1]))
            .collect();
        let text: Vec<String> = words
            .chunks(8)
            .enumerate()
            .map(|(i, c)| format!("{:02x}: {}", i * 8, c.join(" ")))
            .collect();
        fs::write(dir.join(format!("{name}_default.txt")), text.join("\n")).unwrap();
        println!("{name}\n{}", text.join("\n"));
    }
}

/// Development helper: patches one config byte (and its mirror at +0x30) of the
/// self-initialised EEPROM with small values, boots to `LANGAME_CPS2_SEARCH_FRAME`
/// and records which patches change the picture (PNG per divergent patch).
#[test]
#[ignore = "requires LANGAME_CPS2_ROM_ROOT; EEPROM config search"]
fn local_eeprom_config_search() {
    let name = std::env::var("LANGAME_CPS2_SEARCH_SET").unwrap_or_else(|_| "ddsom".into());
    let frame: u64 = std::env::var("LANGAME_CPS2_SEARCH_FRAME")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(700);
    let dir = evidence_dir().join("m6").join(format!("search_{name}"));
    fs::create_dir_all(&dir).unwrap();
    let default = fs::read(evidence_dir().join("m6").join(format!("{name}_default.nv"))).unwrap();
    let boot = |image: &[u8]| -> (String, Vec<u8>, usize, usize) {
        let mut probe = open_probe(&name);
        probe.import_eeprom_nvram(image).unwrap();
        for _ in 0..frame {
            probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
        }
        let out = probe.main_cpu().output();
        (
            frame_hash(&probe),
            out.rgba.to_vec(),
            out.width as usize,
            out.height as usize,
        )
    };
    let (base, rgba, w, h) = boot(&default);
    write_png(&dir.join("base.png"), w as _, h as _, &rgba);
    let mut jobs = Vec::new();
    for (byte, &current) in default[..0x30].iter().enumerate() {
        for value in 0..=4u8 {
            if current != value {
                jobs.push((byte, value));
            }
        }
    }
    let jobs = std::sync::Mutex::new(jobs.into_iter());
    let results = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(|| {
                loop {
                    let Some((byte, value)) = jobs.lock().unwrap().next() else {
                        break;
                    };
                    let mut image = default.clone();
                    image[byte] = value;
                    if byte < 0x30 && byte + 0x30 < image.len() {
                        image[byte + 0x30] = value;
                    }
                    let (hash, rgba, w, h) = boot(&image);
                    if hash != base {
                        write_png(
                            &dir.join(format!("b{byte:02x}_v{value}.png")),
                            w as _,
                            h as _,
                            &rgba,
                        );
                    }
                    results.lock().unwrap().push((byte, value, hash != base));
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort();
    let mut report = File::create(dir.join("search.tsv")).unwrap();
    for (byte, value, diverged) in &results {
        writeln!(report, "{byte:02x}\t{value}\t{diverged}").unwrap();
    }
    let hits: Vec<_> = results
        .iter()
        .filter(|r| r.2)
        .map(|r| format!("b{:02x}=v{}", r.0, r.1))
        .collect();
    println!("{name} divergent patches: {}", hits.join(" "));
}

/// Development helper: for each config-byte patch, boots two probes that differ only in
/// one input (`LANGAME_CPS2_SEARCH_MODE` = `p3` coin, or `paddle` sweep) and reports the
/// patches under which that input changes the picture.
#[test]
#[ignore = "requires LANGAME_CPS2_ROM_ROOT; EEPROM functional config search"]
fn local_eeprom_input_search() {
    let name = std::env::var("LANGAME_CPS2_SEARCH_SET").unwrap_or_else(|_| "ddsom".into());
    let mode = std::env::var("LANGAME_CPS2_SEARCH_MODE").unwrap_or_else(|_| "p3".into());
    let mut default =
        fs::read(evidence_dir().join("m6").join(format!("{name}_default.nv"))).unwrap();
    if let Ok(base) = std::env::var("LANGAME_CPS2_SEARCH_BASE") {
        for patch in base.split(',') {
            let (b, v) = patch.split_once('=').unwrap();
            let b = usize::from_str_radix(b, 16).unwrap();
            default[b] = v.parse().unwrap();
            default[b + 0x30] = default[b];
        }
    }
    let run = |image: &[u8]| -> Option<u64> {
        let (mut a, mut b) = (open_probe(&name), open_probe(&name));
        a.import_eeprom_nvram(image).unwrap();
        b.import_eeprom_nvram(image).unwrap();
        let end = if mode == "paddle" { 2000 } else { 800 };
        for frame in 1..=end {
            let mut base = Cps2ExecutionProbeInput::default();
            let mut moved = base;
            if mode == "paddle" {
                base.player1.coin = (1500..1530).contains(&frame);
                base.player1.start = (1560..1590).contains(&frame);
                moved = base;
                if frame > 1620 {
                    moved.player1_paddle = (frame * 3) as u8;
                }
            } else {
                let p = Cps2ExecutionProbePlayerInput {
                    coin: (600..630).contains(&frame),
                    ..Default::default()
                };
                let extra = if mode == "p4" {
                    Cps2ExtraPlayersInput {
                        player4: p,
                        ..Default::default()
                    }
                } else {
                    Cps2ExtraPlayersInput {
                        player3: p,
                        ..Default::default()
                    }
                };
                a.set_extra_player_input(extra);
            }
            a.run_frame(moved).unwrap();
            b.run_frame(base).unwrap();
            if frame_hash(&a) != frame_hash(&b) {
                return Some(frame);
            }
        }
        None
    };
    let mut jobs = vec![(usize::MAX, 0u8)];
    let max_value: u8 = std::env::var("LANGAME_CPS2_SEARCH_MAX")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(4);
    let last_byte: usize = std::env::var("LANGAME_CPS2_SEARCH_BYTES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0x20);
    for (byte, &current) in default[..last_byte].iter().enumerate() {
        for value in 0..=max_value {
            if current != value {
                jobs.push((byte, value));
            }
        }
    }
    let jobs = std::sync::Mutex::new(jobs.into_iter());
    let results = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(|| {
                loop {
                    let Some((byte, value)) = jobs.lock().unwrap().next() else {
                        break;
                    };
                    let mut image = default.clone();
                    if byte != usize::MAX {
                        image[byte] = value;
                        image[byte + 0x30] = value;
                    }
                    let hit = run(&image);
                    results.lock().unwrap().push((byte, value, hit));
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort();
    let hits: Vec<_> = results
        .iter()
        .filter(|r| r.2.is_some())
        .map(|r| format!("b{:02x}=v{}@{:?}", r.0, r.1, r.2))
        .collect();
    println!("{name} {mode} hits: {}", hits.join(" "));
}

/// Development helper: reports config-byte patches under which the guest reads the
/// paddle word on IN0 (`analog_input0_read_count`) during a credited 2000-frame run.
#[test]
#[ignore = "requires LANGAME_CPS2_ROM_ROOT; EEPROM analog-mode search"]
fn local_eeprom_analog_search() {
    let name = std::env::var("LANGAME_CPS2_SEARCH_SET").unwrap_or_else(|_| "pzloop2".into());
    let max_value: u8 = std::env::var("LANGAME_CPS2_SEARCH_MAX")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(15);
    let default = fs::read(evidence_dir().join("m6").join(format!("{name}_default.nv"))).unwrap();
    let mut jobs = vec![(usize::MAX, 0u8)];
    for (byte, &current) in default[..0x14].iter().enumerate() {
        for value in 0..=max_value {
            if current != value {
                jobs.push((byte, value));
            }
        }
    }
    let jobs = std::sync::Mutex::new(jobs.into_iter());
    let results = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(|| {
                loop {
                    let Some((byte, value)) = jobs.lock().unwrap().next() else {
                        break;
                    };
                    let mut image = default.clone();
                    if byte != usize::MAX {
                        image[byte] = value;
                        image[byte + 0x30] = value;
                    }
                    let mut probe = open_probe(&name);
                    probe.import_eeprom_nvram(&image).unwrap();
                    for frame in 1..=2000u64 {
                        let mut input = Cps2ExecutionProbeInput::default();
                        input.player1.coin = (1500..1530).contains(&frame);
                        input.player1.start = (1560..1590).contains(&frame);
                        probe.run_frame(input).unwrap();
                    }
                    let reads = probe
                        .main_cpu()
                        .access_diagnostics()
                        .analog_input0_read_count;
                    results.lock().unwrap().push((byte, value, reads));
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort();
    let hits: Vec<_> = results
        .iter()
        .filter(|r| r.2 > 0)
        .map(|r| format!("b{:02x}=v{}:{}", r.0, r.1, r.2))
        .collect();
    println!("{name} analog hits: {}", hits.join(" "));
}
