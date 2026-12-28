use std::path::PathBuf;
use std::process::{Command, Stdio};

use lgemu_cps::research::cps1_qsound::{CPS1_QSOUND_KABUKI_KEY_BYTES, Cps1QSoundKabukiKey};
use lgemu_cps::research::cps1_qsound_runtime::Cps1QSoundResearchRuntime;
use lgemu_cps::{CpsCartridge, CpsFrameInput};
use zeroize::Zeroizing;

const DEFAULT_BOOT_FRAMES: u64 = 120;
const MAX_BOOT_FRAMES: u64 = 3_600;
const LOCAL_KEY_PROVIDER_ENV: &str = "LANGAMEOS_CPS_QSOUND_KEY_PROVIDER";

fn qsound_rom_path(environment_variable: &str, set_id: &str) -> PathBuf {
    let path = PathBuf::from(std::env::var_os(environment_variable).unwrap_or_else(|| {
        panic!("{environment_variable} must name a legally supplied {set_id} ZIP")
    }));
    assert!(
        path.is_file(),
        "{environment_variable} must name an existing archive: {}",
        path.display()
    );
    assert_eq!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("zip"),
        "{environment_variable} must name a ZIP archive"
    );
    assert_eq!(
        path.file_stem().and_then(|stem| stem.to_str()),
        Some(set_id),
        "the local research diagnostic is bound to the canonical {set_id} archive identity"
    );
    path
}

fn boot_frames() -> u64 {
    let Some(value) = std::env::var_os("LANGAMEOS_CPS_QSOUND_BOOT_FRAMES") else {
        return DEFAULT_BOOT_FRAMES;
    };
    let value = value.to_string_lossy();
    let frames = value.parse::<u64>().unwrap_or_else(|error| {
        panic!(
            "LANGAMEOS_CPS_QSOUND_BOOT_FRAMES must be an integer between 1 and {MAX_BOOT_FRAMES}: {error}"
        )
    });
    assert!(
        (1..=MAX_BOOT_FRAMES).contains(&frames),
        "LANGAMEOS_CPS_QSOUND_BOOT_FRAMES must be between 1 and {MAX_BOOT_FRAMES}, got {frames}"
    );
    frames
}

/// Retrieves one exact-set key from an externally controlled local provider.
///
/// The environment carries only an absolute executable path, never key
/// material. The provider receives the public set identifier as its sole
/// argument and must emit exactly the opaque key record to stdout. Neither
/// stdout nor stderr is logged; both buffers are zeroized before return.
fn qsound_key_from_local_provider(set_id: &str) -> Cps1QSoundKabukiKey {
    let provider_path = PathBuf::from(std::env::var_os(LOCAL_KEY_PROVIDER_ENV).unwrap_or_else(|| {
        panic!(
            "{LOCAL_KEY_PROVIDER_ENV} must name an approved local key provider before the QSound board diagnostic can run"
        )
    }));
    assert!(
        provider_path.is_absolute() && provider_path.is_file(),
        "{LOCAL_KEY_PROVIDER_ENV} must name an existing absolute local provider path"
    );

    let output = Command::new(&provider_path)
        .arg(set_id)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap_or_else(|_| panic!("local QSound key provider could not be started"));
    let status = output.status;
    let stdout = Zeroizing::new(output.stdout);
    let _stderr = Zeroizing::new(output.stderr);
    assert!(
        status.success(),
        "local QSound key provider rejected the controlled {set_id} request"
    );
    assert_eq!(
        stdout.len(),
        CPS1_QSOUND_KABUKI_KEY_BYTES,
        "local QSound key provider returned an invalid opaque key record"
    );
    Cps1QSoundKabukiKey::from_slice(stdout.as_slice()).unwrap_or_else(|_| {
        panic!("local QSound key provider returned an invalid opaque key record")
    })
}

fn execute_full_qsound_board(set_id: &str, environment_variable: &str, board: &str) {
    let path = qsound_rom_path(environment_variable, set_id);
    let cartridge =
        CpsCartridge::from_zip_with_layout(path.as_path(), set_id).unwrap_or_else(|error| {
            panic!("{set_id} archive must pass its exact media contract: {error}")
        });
    assert_eq!(cartridge.layout_id.as_deref(), Some(set_id));
    assert_eq!(cartridge.board.as_deref(), Some(board));
    assert_eq!(cartridge.z80_rom.len(), 0x28_000);
    assert_eq!(cartridge.qsound_samples.len(), 0x20_0000);
    assert!(cartridge.oki_rom.is_empty());

    let key = qsound_key_from_local_provider(set_id);
    let mut runtime = Cps1QSoundResearchRuntime::from_verified_cartridge(cartridge, key)
        .unwrap_or_else(|error| {
            panic!(
                "{set_id} exact media must construct the closed QSound research runtime: {error}"
            )
        });
    let initial_main_pc = runtime.main_cpu_pc();
    let initial_audio_pc = runtime.audio_cpu_pc();
    let frames = boot_frames();
    let mut summary = None;
    for _ in 0..frames {
        summary = Some(
            runtime
                .run_frame(CpsFrameInput::default())
                .unwrap_or_else(|error| panic!("{set_id} QSound research frame failed: {error}")),
        );
    }
    let summary = summary.expect("the QSound research runtime must execute at least one frame");
    eprintln!("{set_id} QSound full-board research summary: {summary:?}");

    assert_eq!(summary.frame, frames);
    assert_eq!(summary.total_main_cpu_cycles, frames * 201_216);
    assert_ne!(
        summary.main_cpu_pc, initial_main_pc,
        "{set_id} 68000 did not advance"
    );
    assert_ne!(
        summary.audio_steps, 0,
        "{set_id} Kabuki Z80 made no progress"
    );
    assert_ne!(
        summary.audio_instructions, 0,
        "{set_id} Kabuki Z80 executed no instructions"
    );
    assert_ne!(
        summary.audio_cpu_pc, initial_audio_pc,
        "{set_id} Kabuki Z80 PC did not advance"
    );
    assert!(
        summary.qram.main_writes > 0,
        "{set_id} 68000 never wrote the real Q-RAM low-byte lanes"
    );
    assert!(
        summary.qram.audio_reads + summary.qram.audio_writes > 0,
        "{set_id} Kabuki Z80 never accessed shared Q-RAM after the 68000 boot"
    );
}

#[test]
#[ignore = "requires a legally supplied local dino ZIP and approved process-local QSound key provider"]
fn local_dino_full_qsound_board_assembles_and_executes_headlessly() {
    execute_full_qsound_board(
        "dino",
        "LANGAMEOS_CPS_DINO_ROM",
        "CPS-B-21 QS2/CD63B/QSound",
    );
}

#[test]
#[ignore = "requires a legally supplied local wof ZIP and approved process-local QSound key provider"]
fn local_wof_full_qsound_board_assembles_and_executes_headlessly() {
    execute_full_qsound_board("wof", "LANGAMEOS_CPS_WOF_ROM", "CPS-B-21 QS1/TK263B/QSound");
}
