//! Opt-in boot run of a real cartridge on the console (AES) BIOS.
//!
//! Requires `LANGAMEOS_NEOGEO_MEDIA_ROOT` holding legally supplied
//! `mslug.zip` and `aes.zip` (MAME console BIOS set).

use crate::{
    NeoGeoAesConsoleBios, NeoGeoMvsBoardWiring, NeoGeoMvsCartridgeRegion, NeoGeoMvsExecutableMedia,
    NeoGeoMvsExecutionProbe, kof97_research_cartridge_manifest, mslug_research_cartridge_manifest,
    neo_geo_mvs_system_firmware_manifest_in_archive,
};
use std::path::PathBuf;

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var(name).unwrap_or_else(|_| panic!("{name} is required")))
}

#[test]
#[ignore = "requires legally supplied mslug.zip and aes.zip"]
fn mslug_boots_on_the_aes_bios_without_faulting() {
    let root = env_path("LANGAMEOS_NEOGEO_MEDIA_ROOT");
    // LANGAMEOS_NEOGEO_AES_GAME selects the research layout (default mslug).
    let manifest = match std::env::var("LANGAMEOS_NEOGEO_AES_GAME").as_deref() {
        Ok("kof97") => kof97_research_cartridge_manifest(),
        Ok(other) if crate::neogeo_generated_set(other).is_some() => {
            crate::generated_cartridge_manifest(other).unwrap()
        }
        _ => mslug_research_cartridge_manifest(),
    };
    let cartridge = crate::apply_cartridge_decryption(
        manifest
            .resolve_from_media_root(&root)
            .expect("cartridge assembles"),
    );
    let bios = NeoGeoAesConsoleBios::resolve_from_media_root(&root).expect("aes.zip resolves");
    // LANGAMEOS_NEOGEO_BOARD=mvs boots the MVS BIOS carried by a merged
    // cartridge set (sp-s2/sm1/sfix inside the game ZIP) instead of AES.
    let firmware = if std::env::var("LANGAMEOS_NEOGEO_BOARD").as_deref() == Ok("mvs") {
        let archive = format!("{}.zip", manifest.selected_set_id());
        neo_geo_mvs_system_firmware_manifest_in_archive(&archive)
            .resolve_from_media_root(&root)
            .expect("merged MVS firmware resolves")
    } else {
        bios.firmware_for_cartridge(&cartridge).unwrap()
    };
    let media = NeoGeoMvsExecutableMedia::new(cartridge, firmware).unwrap();
    let wiring = NeoGeoMvsBoardWiring::new(media);
    wiring.apply_power_on_latch_reset();
    let mut probe = NeoGeoMvsExecutionProbe::new(wiring).unwrap();
    probe.bind_zoom_y_rom(bios.zoom_rom()).unwrap();
    probe.apply_main_cpu_reset().unwrap();

    let frames: u64 = std::env::var("LANGAMEOS_NEOGEO_AES_FRAMES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(600);
    let (mut audio_samples, mut audio_peak) = (0_usize, 0_f32);
    let wav_path = std::env::var("LANGAMEOS_NEOGEO_AES_WAV").ok();
    let mut pcm = Vec::new();
    // LANGAMEOS_NEOGEO_AES_PLAY=<frame>: coin at that frame, start one second
    // later, then hold right and tap A so gameplay can be observed.
    let play_at: Option<u64> = std::env::var("LANGAMEOS_NEOGEO_AES_PLAY")
        .ok()
        .and_then(|value| value.parse().ok());
    let event_trace = std::env::var("LANGAMEOS_NEOGEO_EVENTS").is_ok();
    if event_trace {
        crate::board::debug_events_enable();
    }
    for frame in 0..frames {
        if event_trace {
            let events = crate::board::debug_events_take();
            if !events.is_empty() {
                eprintln!(
                    "ev f{frame} z80pc={:#06x} src={:?}: {}",
                    probe.audio_cpu().state().pc,
                    probe
                        .wiring()
                        .system_control_snapshot()
                        .audio_program_source,
                    events.join(", ")
                );
            }
        }
        if let Some(at) = play_at {
            drive_play_inputs(&probe, frame, at);
        }
        if let Err(error) = probe.run_frame() {
            panic!(
                "frame {frame} faulted at PC {:#08x}: {error}",
                probe.main_cpu().pc
            );
        }
        let samples = probe.drain_audio_samples();
        audio_samples += samples.len();
        if wav_path.is_some() {
            pcm.extend(samples.iter().map(|s| (s * 32767.0) as i16));
        }
        audio_peak = samples.iter().fold(audio_peak, |peak, s| peak.max(s.abs()));
        if std::env::var("LANGAMEOS_NEOGEO_AES_TRACE").is_ok() {
            let ym = probe.ym2610_port_snapshot();
            let cmd = probe.wiring().sound_command_snapshot();
            if frame % 30 == 0 {
                eprintln!("f{frame} ym={ym:?} cmd={cmd:?}");
            }
            if frame % 300 == 299 {
                let regs = probe.debug_ym2610_registers();
                for row in (0..512).step_by(32) {
                    eprintln!("ym {row:03x}: {:02x?}", &regs[row..row + 32]);
                }
            }
        }
        if frame % 60 == 59 {
            let rgba = probe.framebuffer_rgba();
            let first = &rgba[..4];
            let distinct = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|pixel| pixel[..] != *first)
                .count();
            eprintln!(
                "frame {} pc={:#08x} z80pc={:#06x} non-backdrop-pixels={distinct}",
                frame + 1,
                probe.main_cpu().pc,
                probe.audio_cpu().state().pc,
            );
        }
    }
    eprintln!("audio samples={audio_samples} peak={audio_peak:.3}");
    assert!(audio_samples > 0, "the YM2610 must publish samples");
    if std::env::var("LANGAMEOS_NEOGEO_AES_TRACE").is_ok() {
        let cpu = probe.main_cpu();
        eprintln!("d={:08x?} a={:08x?} sr={:04x}", cpu.d, cpu.a, cpu.sr);
        let program = probe
            .wiring()
            .media()
            .cartridge()
            .region_bytes(NeoGeoMvsCartridgeRegion::MainProgram)
            .unwrap();
        let pc = (cpu.pc as usize & 0xf_fff0).saturating_sub(0x40);
        for row in (pc..pc + 0xa0).step_by(16) {
            eprintln!("{row:06x}: {:02x?}", &program[row..row + 16]);
        }
        eprintln!("cart vectors 0x60: {:02x?}", &program[0x60..0x80]);
        eprintln!("control={:?}", probe.wiring().system_control_snapshot());
        eprintln!("lspc={:?}", probe.video_registers().lspc());
    }
    if let Some(path) = wav_path {
        write_wav(&path, &pcm);
    }
    if let Ok(path) = std::env::var("LANGAMEOS_NEOGEO_AES_PPM") {
        write_ppm(&path, probe.framebuffer_rgba());
    }
}

fn write_ppm(path: &str, rgba: &[u8]) {
    let width = 320;
    let height = rgba.len() / 4 / width;
    let mut out = format!("P6\n{width} {height}\n255\n").into_bytes();
    for pixel in rgba.as_chunks::<4>().0 {
        out.extend_from_slice(&pixel[..3]);
    }
    std::fs::write(path, out).expect("write ppm");
}

fn write_wav(path: &str, pcm: &[i16]) {
    let rate = crate::MVS_AUDIO_SAMPLE_RATE;
    let data_len = (pcm.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + pcm.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 4).to_le_bytes());
    out.extend_from_slice(&4_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for sample in pcm {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    std::fs::write(path, out).expect("write wav");
}

fn drive_play_inputs(probe: &NeoGeoMvsExecutionProbe, frame: u64, at: u64) {
    use crate::NeoGeoMvsInputPort;
    let since = frame.wrapping_sub(at);
    let coin_held = frame >= at && since < 4;
    // Start is re-pressed every second for six seconds after the coin.
    let start_held = frame >= at + 60 && since < 420 && since % 60 < 6;
    let mut player = u16::MAX;
    if frame >= at + 480 {
        player &= !0x0800; // right
        if frame % 8 < 4 {
            player &= !0x1000; // A
        }
    }
    let low_if = |held: bool, bit: u16| if held { !bit } else { u16::MAX };
    let wiring = probe.wiring();
    // Coin 1 is Audio/Coin bit 0; start 1 is System bit 8 (both active low).
    wiring.set_input_word(NeoGeoMvsInputPort::AudioCoin, low_if(coin_held, 0x0001));
    wiring.set_input_word(NeoGeoMvsInputPort::System, low_if(start_held, 0x0100));
    wiring.set_input_word(NeoGeoMvsInputPort::PlayerOne, player);
}
