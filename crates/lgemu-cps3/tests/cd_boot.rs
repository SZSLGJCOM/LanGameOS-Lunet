//! Ignored CD-boot research run: CD BIOS + erased SIMMs + WD33C93/CD-ROM over the local CHD.
//! Env: CPS3_CD_SETS (sfiiij,sfiii2j,sfiii3j), CPS3_CD_FRAMES, CPS3_CD_SNAP_EVERY, CPS3_CD_DIR.
use lgemu_cps3::scsi_cd::{Cps3ChdCdImage, cps3_cd_image_handle};
use lgemu_cps3::{Cps3CabinetInput, Cps3NoCdResearchSession};
use std::io::{Read, Write};
use std::path::PathBuf;

fn fnv(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}
fn ppm(path: PathBuf, rgba: &[u8]) {
    let mut o = b"P6\n384 224\n255\n".to_vec();
    for p in rgba.as_chunks::<4>().0 {
        o.extend_from_slice(&p[..3]);
    }
    std::fs::write(path, o).unwrap();
}

fn synthetic_archive(archive: &str, bios: &str, set: &str) -> Vec<u8> {
    let inbox = PathBuf::from(std::env::var_os("LANGAME_ARCADE_INBOX").expect("LANGAME_ARCADE_INBOX"));
    let mut real =
        zip::ZipArchive::new(std::fs::File::open(inbox.join(format!("{archive}.zip"))).unwrap())
            .unwrap();
    let mut bios_bytes = Vec::new();
    real.by_name(bios)
        .unwrap()
        .read_to_end(&mut bios_bytes)
        .unwrap();
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    out.start_file(bios, opts).unwrap();
    out.write_all(&bios_bytes).unwrap();
    let erased = vec![0xff_u8; lgemu_cps3::CPS3_SIMM_LANE_BYTES];
    for member in lgemu_cps3::cps3_cd_erased_simm_members(set) {
        out.start_file(member, opts).unwrap();
        out.write_all(&erased).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn set_files(set: &str) -> (&'static str, &'static str, &'static str) {
    match set {
        "sfiiij" => ("sfiii", "sfiii_japan.29f400.u2", "sfiii/cap-sf3-3.chd"),
        "sfiii2j" => ("sfiii2", "sfiii2_japan.29f400.u2", "sfiii2/cap-3ga000.chd"),
        "sfiii3j" => ("sfiii3", "sfiii3_japan.29f400.u2", "sfiii3/cap-33s-1.chd"),
        _ => panic!("unknown set {set}"),
    }
}

fn open_cd_session(set: &str, attach_cd: bool) -> Cps3NoCdResearchSession {
    let (archive, bios, chd) = set_files(set);
    let zip = synthetic_archive(archive, bios, set);
    let manifest = match set {
        "sfiiij" => lgemu_cps3::sfiiij_cd_research_board_manifest(),
        "sfiii2j" => lgemu_cps3::sfiii2j_cd_research_board_manifest(),
        _ => lgemu_cps3::sfiii3j_cd_research_board_manifest(),
    }
    .unwrap();
    let len = zip.len() as u64;
    let media = manifest
        .resolve_from_zip_reader(&mut std::io::Cursor::new(zip), len)
        .unwrap();
    let mut s = Cps3NoCdResearchSession::new(media).unwrap();
    if attach_cd {
        let image =
            Cps3ChdCdImage::open(&PathBuf::from(std::env::var_os("LANGAME_ARCADE_INBOX").expect("LANGAME_ARCADE_INBOX")).join(chd))
                .unwrap();
        assert!(s.attach_scsi_cd(cps3_cd_image_handle(image)));
    }
    s
}

fn install_input(f: u64, press: u64) -> Cps3CabinetInput {
    let mut input = Cps3CabinetInput::default();
    let down = press > 0 && (press..press + 6).contains(&f);
    input.player1.button1 = down;
    input.player1.start = down;
    input
}

/// Savestate round trip in the middle of the CD install: a fresh session loaded from the state
/// must track the original frame-for-frame (video hash + SCSI state).
#[test]
#[ignore = "needs local CD BIOS archives + CHDs"]
fn cps3_cd_install_savestate_round_trip() {
    let save_at: u64 = std::env::var("CPS3_CD_SAVE_AT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1200);
    let check: u64 = 300;
    let mut a = open_cd_session("sfiii3j", true);
    for f in 1..=save_at {
        a.run_frame(install_input(f, 560)).unwrap();
    }
    let sectors_at_save = a.scsi_cd().unwrap().target().sectors_read;
    assert!(
        sectors_at_save > 0,
        "install must be in progress at the save point"
    );
    let bytes = a.save_state().unwrap();
    let mut b = open_cd_session("sfiii3j", true);
    b.load_state(&bytes).unwrap();
    assert!(
        open_cd_session("sfiii3j", false)
            .load_state(&bytes)
            .is_err(),
        "state with SCSI must not load without CD"
    );
    for f in save_at + 1..=save_at + check {
        a.run_frame(install_input(f, 560)).unwrap();
        b.run_frame(install_input(f, 560)).unwrap();
        assert_eq!(
            a.rgba_framebuffer().map(fnv),
            b.rgba_framebuffer().map(fnv),
            "video diverged at f{f}"
        );
        assert_eq!(
            a.scsi_cd().unwrap().capture_state(),
            b.scsi_cd().unwrap().capture_state(),
            "SCSI diverged at f{f}"
        );
    }
    let sectors = a.scsi_cd().unwrap().target().sectors_read;
    assert!(sectors > sectors_at_save);
    assert_eq!(
        a.save_state().unwrap(),
        b.save_state().unwrap(),
        "states diverged"
    );
    eprintln!(
        "round trip ok: state {} bytes, sectors {sectors_at_save}->{sectors}",
        bytes.len()
    );
}

#[test]
#[ignore = "needs local CD BIOS archives + CHDs"]
fn cps3_cd_boot_research() {
    let frames: u64 = std::env::var("CPS3_CD_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(600);
    let every: u64 = std::env::var("CPS3_CD_SNAP_EVERY")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    let dir = std::env::var_os("CPS3_CD_DIR").map(PathBuf::from);
    let sets = std::env::var("CPS3_CD_SETS").unwrap_or_else(|_| "sfiii3j".into());
    for set in sets.split(',') {
        let mut s = open_cd_session(set, true);
        let started = std::time::Instant::now();
        let mut stop = None;
        for f in 1..=frames {
            let press: u64 = std::env::var("CPS3_CD_PRESS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            if let Err(e) = s.run_frame(install_input(f, press)) {
                stop = Some((f, format!("{e:?}")));
                break;
            }
            if f + 8 > frames {
                let c = s.cpu_checkpoint();
                eprintln!(
                    "  pc f{f}: pc={:08x} pr={:08x} sr={:08x} r={:08x?} sleep={}",
                    c.pc, c.pr, c.status_register, c.registers, c.sleeping
                );
            }
            let snap = f % every == 0 || f == frames;
            if snap {
                let c = s.scsi_cd().unwrap();
                let last = c
                    .command_log
                    .last()
                    .map(|(st, cdb)| format!("{cdb:02x?} st={st}"));
                let fb = s.rgba_framebuffer().map(fnv).unwrap_or(0);
                eprintln!(
                    "{set} f{f}: cmds={} sectors={} regR={} regW={} last={last:?} fb={fb:016x} t={:.1}s",
                    c.target().commands_executed,
                    c.target().sectors_read,
                    c.register_reads,
                    c.register_writes,
                    started.elapsed().as_secs_f64()
                );
                if let (Some(d), Some(b)) = (&dir, s.rgba_framebuffer()) {
                    ppm(d.join(format!("{set}_f{f:05}.ppm")), b);
                }
            }
        }
        if let Some(dump) = std::env::var_os("CPS3_CD_DUMP").map(PathBuf::from) {
            std::fs::create_dir_all(&dump).unwrap();
            for (slot, lane, bytes) in s.dump_simm_lanes() {
                let erased = bytes.iter().all(|b| *b == 0xff);
                std::fs::write(dump.join(format!("{set}-simm{slot}.{lane}")), &bytes).unwrap();
                eprintln!(
                    "{set}: dumped simm{slot}.{lane} {} bytes erased={erased}",
                    bytes.len()
                );
            }
        }
        let c = s.scsi_cd().unwrap();
        let mut ops: std::collections::BTreeMap<u8, (u32, u32)> = Default::default();
        for (st, cdb) in &c.command_log {
            let e = ops.entry(cdb[0]).or_default();
            e.0 += 1;
            if *st != 0 {
                e.1 += 1;
            }
        }
        let mut prev = (9, 0, 0);
        let mut rep = 0;
        for a in c.access_log.iter().skip(c.access_log.len().saturating_sub(
            if std::env::var("CPS3_CD_TAIL").is_ok() {
                70
            } else {
                0
            },
        )) {
            if *a == prev {
                rep += 1;
                continue;
            }
            if rep > 0 {
                eprintln!("   x{rep}");
                rep = 0;
            }
            prev = *a;
            eprintln!(
                "  acc {}",
                match a.0 {
                    0 => format!("ADDR<-{:02x}", a.2),
                    1 => format!("AUX ={:02x}", a.2),
                    2 => format!("R[{:02x}]={:02x}", a.1, a.2),
                    _ => format!("R[{:02x}]<-{:02x}", a.1, a.2),
                }
            );
        }
        eprintln!(
            "{set}: stop={stop:?} ops(op->(n,check))={ops:02x?} first10={:02x?}",
            c.command_log.iter().take(10).collect::<Vec<_>>()
        );
    }
}
/// Boots the CD BIOS from a persisted install (CPS3_CD_INSTALLED dir: `<set>-simmS.L` lanes plus
/// `manifest.txt` lines "slot lane sha1"), with or without the CD attached (CPS3_CD_ATTACH=1).
/// Inputs: coin at CPS3_CD_COIN (default 1500), start 100 frames later, then P1 button 1 pulses.
#[test]
#[ignore = "needs a persisted CD install"]
fn cps3_cd_installed_boot() {
    let set = std::env::var("CPS3_CD_SETS").unwrap_or_else(|_| "sfiii3j".into());
    let dir = PathBuf::from(std::env::var("CPS3_CD_INSTALLED").expect("CPS3_CD_INSTALLED"));
    let attach = std::env::var("CPS3_CD_ATTACH").is_ok_and(|v| v == "1");
    let frames: u64 = std::env::var("CPS3_CD_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3000);
    let every: u64 = std::env::var("CPS3_CD_SNAP_EVERY")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(250);
    let coin: u64 = std::env::var("CPS3_CD_COIN")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1500);
    let snaps = std::env::var_os("CPS3_CD_DIR").map(PathBuf::from);
    let (archive, bios, chd) = set_files(&set);
    let lanes: Vec<(u8, u8, String)> = std::fs::read_to_string(dir.join("manifest.txt"))
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let p: Vec<&str> = l.split_whitespace().collect();
            (
                p[0].parse().unwrap(),
                p[1].parse().unwrap(),
                p[2].to_lowercase(),
            )
        })
        .collect();
    let inbox = PathBuf::from(std::env::var_os("LANGAME_ARCADE_INBOX").expect("LANGAME_ARCADE_INBOX"));
    let mut real =
        zip::ZipArchive::new(std::fs::File::open(inbox.join(format!("{archive}.zip"))).unwrap())
            .unwrap();
    let mut bios_bytes = Vec::new();
    real.by_name(bios)
        .unwrap()
        .read_to_end(&mut bios_bytes)
        .unwrap();
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    out.start_file(bios, opts).unwrap();
    out.write_all(&bios_bytes).unwrap();
    for (slot, lane, _) in &lanes {
        out.start_file(format!("installed/{archive}-simm{slot}.{lane}"), opts)
            .unwrap();
        out.write_all(&std::fs::read(dir.join(format!("{set}-simm{slot}.{lane}"))).unwrap())
            .unwrap();
    }
    let zip = out.finish().unwrap().into_inner();
    let manifest = lgemu_cps3::cps3_cd_installed_research_board_manifest(&set, &lanes).unwrap();
    let len = zip.len() as u64;
    let media = manifest
        .resolve_from_zip_reader(&mut std::io::Cursor::new(zip), len)
        .unwrap();
    let mut s = Cps3NoCdResearchSession::new(media).unwrap();
    if attach {
        let image = Cps3ChdCdImage::open(&inbox.join(chd)).unwrap();
        assert!(s.attach_scsi_cd(cps3_cd_image_handle(image)));
    } else if std::env::var("CPS3_CD_EMPTY_BUS").is_ok_and(|v| v == "1") {
        assert!(s.attach_scsi_without_drive());
    }
    let tag = if attach {
        "withcd"
    } else if s.scsi_cd().is_some() {
        "nodrive"
    } else {
        "nocd"
    };
    for f in 1..=frames {
        let mut input = Cps3CabinetInput::default();
        input.player1.coin = (coin..coin + 6).contains(&f);
        input.player1.start = (coin + 100..coin + 106).contains(&f);
        input.player1.button1 = f > coin + 300 && (f - coin) % 90 < 5;
        if let Err(e) = s.run_frame(input) {
            let c = s.cpu_checkpoint();
            eprintln!("{set} {tag}: STOP f{f}: {e:?} pc={:08x}", c.pc);
            break;
        }
        if f % every == 0 {
            let fb = s.rgba_framebuffer().map(fnv).unwrap_or(0);
            let sc = s
                .scsi_cd()
                .map(|c| (c.target().commands_executed, c.target().sectors_read));
            eprintln!(
                "{set} {tag} f{f}: fb={fb:016x} scsi(cmds,sectors)={sc:?} pc={:08x}",
                s.cpu_checkpoint().pc
            );
            if let (Some(d), Some(b)) = (&snaps, s.rgba_framebuffer()) {
                ppm(d.join(format!("{set}_{tag}_f{f:05}.ppm")), b);
            }
        }
    }
}
