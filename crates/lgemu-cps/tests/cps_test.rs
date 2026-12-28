use lgemu_cps::{CpsCartridge, CpsConsole, CpsFrameInput};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

struct TempFile {
    path: PathBuf,
}

impl TempFile {
    fn program(prefix: &str) -> Self {
        let path = unique_temp_path(prefix, "bin");
        std::fs::write(&path, [0u8; 8]).expect("write temporary CPS developer image");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn unique_temp_path(prefix: &str, extension: &str) -> PathBuf {
    let sequence = TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "{prefix}_{}_{}.{extension}",
        std::process::id(),
        sequence
    ))
}

#[test]
fn explicit_program_image_supports_console_lifecycle() {
    let rom = TempFile::program("cps_lifecycle");
    let cartridge = CpsCartridge::from_rom_path(rom.path()).unwrap();
    assert_eq!(cartridge.layout_id, None);
    assert!(cartridge.rom_files.is_empty());
    assert!(cartridge.uses_synth_fallback());
    assert_eq!(cartridge.reset_pc(), 0x200);

    let mut console = CpsConsole::from_rom_path(rom.path()).unwrap();
    assert_eq!(console.frame(), 0);
    assert_eq!(console.cpu().pc(), 0x200);

    let mut input = CpsFrameInput::default();
    input.player1.coin = true;
    input.player1.lp = true;
    let summary = console.run_frame(input).unwrap();

    assert_eq!(summary.frame, 1);
    assert_eq!(summary.sound_sample_count, 739);
    assert_eq!(summary.ym_nonzero_samples, 0);
    assert_eq!(summary.oki_nonzero_samples, 0);
    assert_eq!(summary.oki_active_voice_peak, 0);
    assert_eq!(summary.oki_active_voice_now, 0);
    assert_eq!(console.framebuffer().len(), 384 * 224 * 4);
    assert_eq!(console.drain_audio_samples().len(), 739);
}

#[test]
fn explicit_program_console_survives_short_soak() {
    let rom = TempFile::program("cps_soak");
    let mut console = CpsConsole::from_rom_path(rom.path()).unwrap();
    let mut audio_samples = 0usize;

    for frame in 0..30u64 {
        let mut input = CpsFrameInput::default();
        input.player1.start = frame % 120 < 4;
        console.run_soak_frame(input).unwrap();
        audio_samples += console.drain_audio_samples().len();
    }

    assert_eq!(console.frame(), 30);
    assert_eq!(
        console.cpu_cycles(),
        30 * u64::from(lgemu_cps::CPU_CYCLES_PER_FRAME)
    );
    assert_eq!(
        audio_samples as u64,
        30 * 44_100 * u64::from(lgemu_cps::FRAME_RATE_DENOMINATOR)
            / u64::from(lgemu_cps::FRAME_RATE_NUMERATOR)
    );
}

#[test]
fn soak_frame_does_not_render_framebuffer() {
    let rom = TempFile::program("cps_soak_render");
    let mut console = CpsConsole::from_rom_path(rom.path()).unwrap();

    console.run_soak_frame(CpsFrameInput::default()).unwrap();
    assert!(console.framebuffer().iter().all(|&byte| byte == 0));

    console.run_frame(CpsFrameInput::default()).unwrap();
    assert!(console.framebuffer().iter().any(|&byte| byte != 0));
}

#[test]
fn arbitrary_multichip_zip_is_rejected_instead_of_heuristically_classified() {
    use std::fs::File;
    use std::io::Write;
    use zip::write::SimpleFileOptions as FileOptions;

    let path = unique_temp_path("cps_unsupported_layout", "zip");
    let rom = TempFile { path };
    let file = File::create(rom.path()).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let options = FileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, data) in [("program.bin", &[1u8, 2, 3][..]), ("pld.bin", &[4u8][..])] {
        zip.start_file(name, options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();

    let error = CpsCartridge::from_zip(rom.path()).unwrap_err();
    assert!(error.contains("Unsupported CPS ROM inventory"));
}
