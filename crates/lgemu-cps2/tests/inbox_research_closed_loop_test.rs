use lgemu_cps2::{
    Cps2ContentManifest, Cps2ExecutionProbeInput, Cps2ExecutionProbeLifecycle, Cps2Media,
    local_archive_research_board_manifest,
};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

fn rom_root() -> PathBuf {
    PathBuf::from(std::env::var("LANGAME_CPS2_ROM_ROOT").expect("LANGAME_CPS2_ROM_ROOT"))
}

fn open_local_candidate(root: &Path, archive_set_id: &str) -> Cps2Media {
    let path = root.join(format!("{archive_set_id}.zip"));
    let file = File::open(&path).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let mut reader = BufReader::new(file);
    let mut digest = Sha256::new();
    let mut archive_bytes = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer).unwrap();
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
        archive_bytes += read as u64;
    }
    let manifest =
        Cps2ContentManifest::new(archive_set_id, archive_bytes, digest.finalize().into())
            .expect("content identity");
    Cps2Media::parse_candidate_from_path(&path, &manifest)
        .unwrap_or_else(|e| panic!("{archive_set_id} media contract failed: {e}"))
}

fn close_one(archive_set_id: &str) {
    let media = open_local_candidate(&rom_root(), archive_set_id);
    let board = local_archive_research_board_manifest(&media)
        .unwrap_or_else(|e| panic!("{archive_set_id} local archive profile: {e}"));
    let execution = board
        .bind_media(&media)
        .unwrap_or_else(|e| panic!("{archive_set_id} bind: {e}"))
        .prepare()
        .unwrap_or_else(|e| panic!("{archive_set_id} prepare: {e}"));
    let mut probe = execution
        .open_main_audio_probe()
        .unwrap_or_else(|e| panic!("{archive_set_id} probe: {e}"));
    for frame in 1..=120 {
        probe
            .run_frame(Cps2ExecutionProbeInput::default())
            .unwrap_or_else(|e| panic!("{archive_set_id} frame {frame}: {e}"));
    }
    assert_eq!(probe.frame(), 120);
    assert_eq!(
        probe.main_cpu().lifecycle(),
        Cps2ExecutionProbeLifecycle::FrameBoundary
    );
    eprintln!("ok cps2 {archive_set_id} 120 frames");
}

#[test]
#[ignore = "requires LANGAME_CPS2_ROM_ROOT with legally supplied CPS-2 ZIPs"]
fn inbox_ssf2_and_vsav_research_closed_loop() {
    close_one("ssf2");
    close_one("vsav");
}
