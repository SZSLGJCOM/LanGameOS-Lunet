//! Evidence dump for MAME comparison (no assertions beyond running). With
//! `LANGAME_NEOGEO_DUMP_DIR` set, boots mslug on the MVS BIOS carried by the
//! merged MAME set (no input, attract mode) and writes frames around the
//! checkpoints as raw RGB (`f%04d.rgb`, 320x224), `frames.txt` (per frame:
//! SHA-256 of the room state and of the RGBA framebuffer) and `summary.txt`
//! (SHA-256 of all PCM samples). `LANGAME_NEOGEO_ROMS` overrides the ROM root.

use lgemu_neogeo::{
    MVS_PRODUCT_FRAME_HEIGHT, MVS_PRODUCT_FRAME_WIDTH, NeoGeoAesConsoleBios, NeoGeoMvsBoardWiring,
    NeoGeoMvsExecutableMedia, NeoGeoMvsExecutionProbe, apply_cartridge_decryption,
    mslug_research_cartridge_manifest, neo_geo_mvs_system_firmware_manifest_in_archive,
};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::path::PathBuf;

const CHECKPOINTS: [u64; 5] = [60, 300, 600, 900, 1199];
const WINDOW: u64 = 6;

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

#[test]
fn mslug_dump_frames_for_mame_compare() {
    let Ok(dir) = std::env::var("LANGAME_NEOGEO_DUMP_DIR") else {
        return;
    };
    let root = PathBuf::from(
        std::env::var("LANGAME_NEOGEO_ROMS")
            .unwrap_or_else(|_| "test_roms".to_owned()),
    );
    if !root.join("mslug.zip").is_file() || !root.join("aes.zip").is_file() {
        eprintln!("skip mslug: mslug.zip or aes.zip not found");
        return;
    }
    let dir = PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = mslug_research_cartridge_manifest();
    let cartridge = apply_cartridge_decryption(manifest.resolve_from_media_root(&root).unwrap());
    let firmware = neo_geo_mvs_system_firmware_manifest_in_archive("mslug.zip")
        .resolve_from_media_root(&root)
        .unwrap();
    let bios = NeoGeoAesConsoleBios::resolve_from_media_root(&root).unwrap();
    let media = NeoGeoMvsExecutableMedia::new(cartridge, firmware).unwrap();
    let wiring = NeoGeoMvsBoardWiring::new(media);
    wiring.apply_power_on_latch_reset();
    let mut probe = NeoGeoMvsExecutionProbe::new(wiring).unwrap();
    probe.bind_zoom_y_rom(bios.zoom_rom()).unwrap();
    probe.apply_main_cpu_reset().unwrap();
    let mut frames = String::new();
    let mut pcm = Sha256::new();
    let last = CHECKPOINTS[4] + WINDOW;
    let pixels = MVS_PRODUCT_FRAME_WIDTH * MVS_PRODUCT_FRAME_HEIGHT;
    for frame in 0..=last {
        probe.run_frame().unwrap();
        for sample in probe.drain_audio_samples() {
            pcm.update(sample.to_le_bytes());
        }
        let rgba = probe.framebuffer_rgba();
        let state = probe.save_room_state().unwrap();
        writeln!(frames, "{frame} state={} fb={}", hex(&state), hex(rgba)).unwrap();
        if CHECKPOINTS
            .iter()
            .any(|c| frame + WINDOW >= *c && frame <= c + WINDOW)
        {
            let rgb: Vec<u8> = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .take(pixels)
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect();
            std::fs::write(dir.join(format!("f{frame:04}.rgb")), rgb).unwrap();
        }
    }
    let pcm: String = pcm.finalize().iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(dir.join("frames.txt"), &frames).unwrap();
    std::fs::write(dir.join("summary.txt"), format!("pcm={pcm}\n")).unwrap();
    println!(
        "NEOGEO_DUMP pcm={pcm} last={}",
        frames.lines().last().unwrap_or("")
    );
}
