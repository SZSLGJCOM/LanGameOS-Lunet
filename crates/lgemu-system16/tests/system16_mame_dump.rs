//! Evidence dump for MAME comparison (no assertions beyond running). With
//! `LANGAME_S16_DUMP_DIR` set, replays shinobi with the `rom_frame_hashes`
//! input timeline (coin P1 frames 600..606, start P1 frames 700..706) and
//! writes frames around the pinned checkpoints as raw RGB (`f%04d.rgb`,
//! 320x224) plus `hashes.txt` (SHA-256 of the RGBA framebuffer).

use lgemu_system16::{
    SYSTEM16_PRODUCT_FRAME_HEIGHT, SYSTEM16_PRODUCT_FRAME_WIDTH, System16ExecutionProbe,
    System16FrameInput, System16ProductMedia,
};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::path::PathBuf;

const CHECKPOINTS: [u64; 4] = [60, 300, 900, 1199];
const WINDOW: u64 = 6;

#[test]
fn shinobi_dump_frames_for_mame_compare() {
    let Ok(dir) = std::env::var("LANGAME_S16_DUMP_DIR") else {
        return;
    };
    let roms = std::env::var("LANGAME_S16_ROMS")
        .unwrap_or_else(|_| "test_roms".to_owned());
    let Ok(bytes) = std::fs::read(PathBuf::from(roms).join("shinobi.zip")) else {
        eprintln!("skip shinobi: rom not found");
        return;
    };
    let dir = PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let media = System16ProductMedia::assemble_from_zip_bytes("shinobi", &bytes).unwrap();
    let mut probe = System16ExecutionProbe::new(media);
    probe.apply_main_cpu_reset().unwrap();
    let mut hashes = String::new();
    let last = CHECKPOINTS[3] + WINDOW;
    for frame in 0..=last {
        let mut input = System16FrameInput::default();
        input.player1.coin = (600..606).contains(&frame);
        input.player1.start = (700..706).contains(&frame);
        probe.run_frame(input).unwrap();
        if !CHECKPOINTS
            .iter()
            .any(|c| frame + WINDOW >= *c && frame <= c + WINDOW)
        {
            continue;
        }
        let rgba = probe.framebuffer_rgba();
        let pixels = SYSTEM16_PRODUCT_FRAME_WIDTH * SYSTEM16_PRODUCT_FRAME_HEIGHT;
        let rgb: Vec<u8> = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .take(pixels)
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        std::fs::write(dir.join(format!("f{frame:04}.rgb")), rgb).unwrap();
        let digest: String = Sha256::digest(rgba)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        writeln!(hashes, "{frame} {digest}").unwrap();
    }
    std::fs::write(dir.join("hashes.txt"), hashes).unwrap();
}
