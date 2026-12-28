//! System 18 frame and audio evidence for `shdancer` (MAME segas18.cpp:3424):
//! the 16B tile/sprite path with System 18's 8 tile banks, sprite banks and
//! `segas18_v.cpp` mixing, rendered at VBLANK; mono 44.1 kHz audio from
//! YM3438 x2 (0.40 each) + RF5C68 (1.0). These hashes are new evidence and
//! are separate from the 47 System 16 hashes in `rom_frame_hashes.rs`.

use lgemu_system16::{SYSTEM16_AUDIO_SAMPLE_RATE, System16ProductMedia, System18Machine};
use std::path::PathBuf;

fn media() -> System16ProductMedia {
    let dir = std::env::var("LANGAME_S16_ROMS")
        .unwrap_or_else(|_| "test_roms".to_owned());
    let path = PathBuf::from(dir).join("shdancer.zip");
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    System16ProductMedia::assemble_from_zip_bytes("shdancer", &bytes).unwrap()
}

/// MAME number of the frame last rendered after `run_frame` calls: MAME renders
/// in `vblank_begin` (frame_done callbacks fire there) but increments
/// `m_frame_number` in `vblank_end`, so its first rendered frame is 0.
/// `None` before the first frame.
fn mame_frame_number(machine: &System18Machine) -> Option<u64> {
    machine.summary().frames.checked_sub(1)
}

/// 315 and 1148 cover mid-frame `update_partial` splits (text RAM scroll
/// registers written during the active display).
const CHECKPOINTS: [u64; 6] = [60, 240, 315, 600, 1148, 1200];
/// SHA-256 of the RGBA framebuffer at MAME screen frame number N (MAME 0.289
/// `screen:frame_number()` in `register_frame_done`): equal to MAME 0.289's
/// own snapshots (alpha 0xff), see s18-mame-compare 2026-10-26.
const EXPECTED: [&str; 6] = [
    "1e69c9c9e0c05fe947a640f2f8dfcf8ccc10495b4e3ea3ccef8b86d4577c06c0",
    "42bef8e41ed9efae68dbcad96d076f742b297cc6d9bdd12aa942abbfd2d12a1e",
    "c6ab052460e732dfe22fe9a275b2ad18c5f6ad71b96f6556c383981ad59c355a",
    "45b9e9b1a5a0b34426781f35694abad69c45e4cfae28bda4b16325c767fe43c4",
    "56e1351b5e52847a30cf9730ab7ddc84ee5353d4dfd9fc0b6f090b78c710cbbe",
    "fbc64c7d1dd36c6b4f01f9fb67a190044e4fa353ead5ea85ad632b15054bfad2",
];

fn run_hashes() -> (Vec<String>, System18Machine, u64, f32) {
    let mut machine = System18Machine::new(&media()).unwrap();
    let mut hashes = Vec::new();
    let (mut nonzero, mut peak) = (0_u64, 0.0_f32);
    while mame_frame_number(&machine).is_none_or(|n| n < *CHECKPOINTS.last().unwrap()) {
        machine.run_frame();
        let frame = mame_frame_number(&machine).unwrap();
        let audio = machine.audio();
        assert!(
            (770..=771).contains(&audio.len()),
            "frame {frame}: {} samples",
            audio.len()
        );
        for &s in audio {
            assert!(s.is_finite() && (-1.0..=1.0).contains(&s));
            nonzero += u64::from(s != 0.0);
            peak = peak.max(s.abs());
        }
        if CHECKPOINTS.contains(&frame) {
            hashes.push(machine.frame_hash());
            if let Ok(dir) = std::env::var("LANGAME_S18_PPM_DIR") {
                let mut ppm = b"P6\n320 224\n255\n".to_vec();
                for p in machine.framebuffer().as_chunks::<4>().0 {
                    ppm.extend_from_slice(&p[..3]);
                }
                std::fs::write(
                    PathBuf::from(dir).join(format!("shdancer-f{frame}.ppm")),
                    ppm,
                )
                .unwrap();
            }
        }
    }
    (hashes, machine, nonzero, peak)
}

#[test]
#[ignore = "requires caller-provided shdancer.zip in LANGAME_S16_ROMS"]
fn shdancer_frames_render_deterministically() {
    assert_eq!(SYSTEM16_AUDIO_SAMPLE_RATE, 44_100);
    let (hashes, machine, nonzero, peak) = run_hashes();
    let summary = machine.summary();
    for (frame, hash) in CHECKPOINTS.iter().zip(&hashes) {
        println!("shdancer frame {frame}: {hash}");
    }
    println!("audio nonzero samples {nonzero}, peak {peak}; {summary:?}");
    assert!(summary.main_fault.is_none() && summary.sound_fault.is_none());
    let pixels = machine.framebuffer();
    assert_eq!(pixels.len(), 320 * 224 * 4);
    let lit = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[..3] != [0, 0, 0])
        .count();
    println!("frame 1200 lit pixels {lit}");
    assert!(lit > 0, "frame 1200 shows something");
    let (again, _, _, _) = run_hashes();
    assert_eq!(hashes, again, "deterministic");
    assert_eq!(hashes, EXPECTED, "pinned shdancer frame hashes");
}

#[test]
#[ignore = "requires caller-provided shdancer.zip in LANGAME_S16_ROMS"]
fn shdancer_frames_survive_state_roundtrip() {
    let mut machine = System18Machine::new(&media()).unwrap();
    for _ in 0..300 {
        machine.run_frame();
    }
    let bytes = machine.save_state().unwrap();
    let mut restored = System18Machine::new(&media()).unwrap();
    restored.load_state(&bytes).unwrap();
    for _ in 0..30 {
        machine.run_frame();
        restored.run_frame();
        assert_eq!(machine.audio(), restored.audio());
    }
    assert_eq!(machine.frame_hash(), restored.frame_hash());
}
/// Evidence dump (no assertions beyond running): with `LANGAME_S18_DUMP_DIR`
/// set, writes every frame 1..=1260 as raw RGB (`f%04d.rgb`) and the mono
/// 44.1 kHz audio as 16-bit PCM WAV (`audio.wav`) for MAME comparison.
#[test]
#[ignore = "requires caller-provided shdancer.zip in LANGAME_S16_ROMS"]
fn shdancer_dump_frames_and_audio_for_mame_compare() {
    let Ok(dir) = std::env::var("LANGAME_S18_DUMP_DIR") else {
        return;
    };
    let dir = PathBuf::from(dir);
    let mut machine = System18Machine::new(&media()).unwrap();
    let mut pcm = Vec::new();
    let (mut ym_tap, mut pcm_tap) = (Vec::new(), Vec::new());
    machine.set_chip_tap(true);
    machine.set_write_log(true);
    machine.set_port_log(true);
    machine.set_cpu_trace(true);
    let (mut wlog, mut plog, mut ctrace) = (String::new(), String::new(), String::new());
    while mame_frame_number(&machine).is_none_or(|n| n < 1260) {
        machine.run_frame();
        let frame = mame_frame_number(&machine).unwrap();
        let rgb: Vec<u8> = machine
            .framebuffer()
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        std::fs::write(dir.join(format!("f{frame:04}.rgb")), rgb).unwrap();
        std::fs::write(
            dir.join(format!("t{frame:04}.bin")),
            machine.bus().text_ram(),
        )
        .unwrap();
        std::fs::write(
            dir.join(format!("s{frame:04}.bin")),
            machine.bus().sprite_ram(),
        )
        .unwrap();
        std::fs::write(
            dir.join(format!("p{frame:04}.bin")),
            machine.bus().palette_ram(),
        )
        .unwrap();
        for (line, cycle, address, data, mask) in machine.take_write_log().unwrap() {
            wlog.push_str(&format!(
                "f{frame} l{line} c{cycle} a{address:06x} d{data:04x} m{mask:04x}\n"
            ));
        }
        for (t_state, port, value) in machine.take_port_log().unwrap() {
            plog.push_str(&format!("f{frame} t{t_state} p{port:02x} v{value:02x}\n"));
        }
        for (cycle, pc, opcode) in machine.take_cpu_trace().unwrap() {
            if (313..=316).contains(&frame) {
                ctrace.push_str(&format!("f{frame} C{cycle} {pc:06x} {opcode:04x}\n"));
            }
        }
        let (ym, pcm_chip) = machine.take_chip_tap().unwrap();
        ym_tap.extend(ym);
        pcm_tap.extend(pcm_chip);
        for &s in machine.audio() {
            pcm.extend_from_slice(&((s * 32767.0).round() as i16).to_le_bytes());
        }
    }
    for (name, tap) in [("chip_ym.f32", &ym_tap), ("chip_pcm.f32", &pcm_tap)] {
        let bytes: Vec<u8> = tap.iter().flat_map(|s: &f32| s.to_le_bytes()).collect();
        std::fs::write(dir.join(name), bytes).unwrap();
    }
    std::fs::write(dir.join("wlog-ours.txt"), wlog).unwrap();
    std::fs::write(dir.join("plog-ours.txt"), plog).unwrap();
    std::fs::write(dir.join("ctrace-ours.txt"), ctrace).unwrap();
    let mut wav = Vec::new();
    for part in [
        &b"RIFF"[..],
        &(36 + pcm.len() as u32).to_le_bytes(),
        b"WAVEfmt ",
        &16_u32.to_le_bytes(),
        &1_u16.to_le_bytes(),
        &1_u16.to_le_bytes(),
        &SYSTEM16_AUDIO_SAMPLE_RATE.to_le_bytes(),
        &(SYSTEM16_AUDIO_SAMPLE_RATE * 2).to_le_bytes(),
        &2_u16.to_le_bytes(),
        &16_u16.to_le_bytes(),
        b"data",
        &(pcm.len() as u32).to_le_bytes(),
    ] {
        wav.extend_from_slice(part);
    }
    wav.extend_from_slice(&pcm);
    std::fs::write(dir.join("audio.wav"), wav).unwrap();
}

/// MAME carries each frame's last-instruction overshoot into the next frame;
/// dropping it ran shdancer ~0.11 line ahead of MAME after every frame start
/// (write log: e4001c at line 213.970 vs MAME 214.132 in frame 315).
#[test]
#[ignore = "requires caller-provided shdancer.zip in LANGAME_S16_ROMS"]
fn main_cpu_cycles_carry_across_frames() {
    let mut machine = System18Machine::new(&media()).unwrap();
    for _ in 0..120 {
        machine.run_frame();
    }
    let granted = mame_main_clocks(120);
    let spent = machine.summary().main_cycles;
    assert!(
        spent >= granted && spent - granted < 200,
        "spent {spent} granted {granted}"
    );
}

/// Main CPU clocks MAME grants by the end of our frame `frames`: its screen
/// starts at vpos 224 (`vblank_start_time` 0), so frame 0 also runs lines
/// 224..261 before line 0 and its first VBLANK lands at t = one frame.
fn mame_main_clocks(frames: u64) -> u64 {
    if frames == 0 {
        return 0;
    }
    (frames * 262 + 38) * 1_000_000_000 / (262 * 5723)
}

/// MAME powers on at vpos 224: the first frame is 300 lines long and its
/// VBLANK IRQ is the only one taken.
#[test]
#[ignore = "requires caller-provided shdancer.zip in LANGAME_S16_ROMS"]
fn power_on_runs_the_38_lines_before_line_0() {
    let mut machine = System18Machine::new(&media()).unwrap();
    machine.run_frame();
    let summary = machine.summary();
    let granted = mame_main_clocks(1);
    assert!(
        summary.main_cycles >= granted && summary.main_cycles - granted < 200,
        "spent {} granted {granted}",
        summary.main_cycles
    );
    assert_eq!(summary.vblank_irqs_taken, 1);
}
/// Evidence tap for the MAME `trace` comparison: every main CPU step logs its
/// cumulative cycle count; an accepted IRQ logs `u32::MAX` before the handler's
/// first instruction (shdancer's level 4 autovector is 0x269c).
#[test]
#[ignore = "requires caller-provided shdancer.zip in LANGAME_S16_ROMS"]
fn cpu_trace_records_irq_entry_and_instructions() {
    let mut machine = System18Machine::new(&media()).unwrap();
    machine.set_cpu_trace(true);
    machine.run_frame();
    let trace = machine.take_cpu_trace().unwrap();
    assert!(
        trace.windows(2).all(|w| w[0].0 <= w[1].0),
        "cycles never go back"
    );
    let irq = trace
        .iter()
        .position(|e| e.1 == u32::MAX)
        .expect("one vblank IRQ");
    assert_eq!(trace[irq + 1].1, 0x269c);
    assert!(
        trace[irq + 1].0 > trace[irq].0,
        "the IRQ entry costs cycles"
    );
}

/// MAME 0.289 (`trace` with `totalcycles`, shdancer frames 290-330): the
/// level 4 autovector acknowledge syncs to the 68000 E clock (CLK/10), so the
/// entry cost is [`lgemu_m68k::autovector_entry_cycles`] of the accept cycle
/// (seen: p 3 -> 52, 1 -> 54, 9 -> 56, 7 -> 58, 5 -> 50).
#[test]
#[ignore = "requires caller-provided shdancer.zip in LANGAME_S16_ROMS"]
fn vblank_irq_entry_waits_for_the_e_clock() {
    let mut machine = System18Machine::new(&media()).unwrap();
    machine.set_cpu_trace(true);
    let mut checked = 0;
    for _ in 0..30 {
        machine.run_frame();
        let trace = machine.take_cpu_trace().unwrap();
        for (i, entry) in trace.iter().enumerate().filter(|(_, e)| e.1 == u32::MAX) {
            let accept = entry.0;
            let expected = lgemu_m68k::autovector_entry_cycles(accept);
            assert_eq!(
                trace[i + 1].0 - accept,
                expected,
                "IRQ accepted at {accept}"
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 30);
}
