//! Frame-time probe for the MVS execution path on a user-supplied mslug set.
//! Runs only with `LANGAME_NEOGEO_TIMING_ROMS` pointing at a directory holding
//! `mslug.zip` and `aes.zip`. Boots attract mode with no input, discards the
//! first `WARMUP` frames, then prints per-frame p50/p95 (microseconds) for a
//! presented run and for an unpresented run of the same frames; their gap is
//! the scanline composer's cost. `frames_sha256` covers every measured frame
//! so a renderer change can be checked for identical output.

use lgemu_neogeo::{
    NeoGeoAesConsoleBios, NeoGeoMvsBoardWiring, NeoGeoMvsExecutableMedia, NeoGeoMvsExecutionProbe,
    apply_cartridge_decryption, mslug_research_cartridge_manifest,
    neo_geo_mvs_system_firmware_manifest_in_archive,
};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

const WARMUP: usize = 300;
const MEASURED: usize = 900;

fn boot(root: &Path) -> NeoGeoMvsExecutionProbe {
    let manifest = mslug_research_cartridge_manifest();
    let cartridge = apply_cartridge_decryption(manifest.resolve_from_media_root(root).unwrap());
    let firmware = neo_geo_mvs_system_firmware_manifest_in_archive("mslug.zip")
        .resolve_from_media_root(root)
        .unwrap();
    let bios = NeoGeoAesConsoleBios::resolve_from_media_root(root).unwrap();
    let media = NeoGeoMvsExecutableMedia::new(cartridge, firmware).unwrap();
    let wiring = NeoGeoMvsBoardWiring::new(media);
    wiring.apply_power_on_latch_reset();
    let mut probe = NeoGeoMvsExecutionProbe::new(wiring).unwrap();
    probe.bind_zoom_y_rom(bios.zoom_rom()).unwrap();
    probe.apply_main_cpu_reset().unwrap();
    probe
}

fn percentile(sorted: &[u128], p: usize) -> u128 {
    sorted[(sorted.len() * p).div_ceil(100).saturating_sub(1)]
}

enum Presentation {
    Composed,
    Skipped,
}

fn timed_run(root: &Path, presentation: Presentation) -> (u128, u128, String) {
    let mut probe = boot(root);
    let mut times = Vec::with_capacity(MEASURED);
    let mut frames = Sha256::new();
    for frame in 0..WARMUP + MEASURED {
        let started = Instant::now();
        match presentation {
            Presentation::Composed => probe.run_frame().unwrap(),
            Presentation::Skipped => probe.run_frame_without_presentation().unwrap(),
        };
        let elapsed = started.elapsed().as_micros();
        probe.drain_audio_samples();
        if frame >= WARMUP {
            times.push(elapsed);
            frames.update(probe.framebuffer_rgba());
        }
    }
    times.sort_unstable();
    let digest = frames.finalize().iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    });
    (percentile(&times, 50), percentile(&times, 95), digest)
}

#[test]
fn mslug_frame_timing() {
    let Ok(root) = std::env::var("LANGAME_NEOGEO_TIMING_ROMS") else {
        return;
    };
    let root = Path::new(&root);
    let (present_p50, present_p95, digest) = timed_run(root, Presentation::Composed);
    let (bare_p50, bare_p95, _) = timed_run(root, Presentation::Skipped);
    println!(
        "NEOGEO_TIMING present_p50={present_p50} present_p95={present_p95} \
         bare_p50={bare_p50} bare_p95={bare_p95} frames_sha256={digest}"
    );
}
