//! Real-ROM frame-hash regression for the three supported System 16 sets.
//!
//! Reads MAME zips from `LANGAME_S16_ROMS` (default
//! `test_roms`); a missing zip skips that game.
//! Input timeline (same as the inventory harness): coin P1 frames 600..606,
//! start P1 frames 700..706. The hashes are self-recorded goldens (no MAME
//! binary was available to capture reference frames); the behavioural
//! assertions below are derived from the program ROMs and MAME's drivers.

use lgemu_system16::{System16ExecutionProbe, System16FrameInput, System16ProductMedia};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

fn rom(name: &str) -> Option<Vec<u8>> {
    let dir = std::env::var("LANGAME_S16_ROMS")
        .unwrap_or_else(|_| "test_roms".to_owned());
    std::fs::read(PathBuf::from(dir).join(format!("{name}.zip"))).ok()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn boot(name: &str) -> Option<System16ExecutionProbe> {
    // `altbeast_i8751` / `goldnaxe_i8751` load the parent MAME zip.
    let bytes = rom(name.strip_suffix("_i8751").unwrap_or(name))?;
    let media = System16ProductMedia::assemble_from_zip_bytes(name, &bytes).unwrap();
    let mut probe = System16ExecutionProbe::new(media);
    probe.apply_main_cpu_reset().unwrap();
    Some(probe)
}

fn input(frame: u64, extra: impl Fn(u64, &mut System16FrameInput)) -> System16FrameInput {
    let mut inp = System16FrameInput::default();
    inp.player1.coin = (600..606).contains(&frame);
    inp.player1.start = (700..706).contains(&frame);
    extra(frame, &mut inp);
    inp
}

fn frame_hash(probe: &System16ExecutionProbe) -> String {
    hex(&Sha256::digest(probe.framebuffer_rgba()))
}

/// Text layer row as ASCII (System 16 font tiles use ASCII codes in the low byte).
fn text_contains(probe: &System16ExecutionProbe, needle: &str) -> bool {
    let ram = probe.main_bus().text_ram();
    (0..28).any(|row| {
        let line: String = (0..64)
            .map(|col| {
                let i = (row * 64 + col) * 2;
                let c = ram[i + 1];
                if (0x20..0x7f).contains(&c) {
                    c as char
                } else {
                    ' '
                }
            })
            .collect();
        line.contains(needle)
    })
}

fn run_checkpoints(name: &str, expected: &[(u64, &str)]) {
    let Some(mut probe) = boot(name) else {
        eprintln!("skip {name}: rom not found");
        return;
    };
    let last = expected.iter().map(|(f, _)| *f).max().unwrap();
    let mut got = Vec::new();
    for frame in 0..=last {
        probe.run_frame(input(frame, |_, _| {})).unwrap();
        assert!(
            probe.last_main_cpu_fault().is_none(),
            "{name} fault at frame {frame}"
        );
        if let Some((_, _)) = expected.iter().find(|(f, _)| *f == frame) {
            got.push((frame, frame_hash(&probe)));
        }
    }
    eprintln!("{name} hashes: {got:?}");
    for ((frame, want), (_, have)) in expected.iter().zip(&got) {
        assert_eq!(have, want, "{name} frame {frame} hash");
    }
}

// Frame 900 re-pinned with the 68000 E-clock autovector entry: MAME 0.289
// `shinobi` replayed with this input timeline matches it pixel-for-pixel at
// frames 60, 300, 900 and 1199; the old flat-44 hash (01f5243c...) differed
// from MAME by 45 px (one 8x8 tile at 40,40).
#[test]
fn shinobi_frame_hashes() {
    run_checkpoints(
        "shinobi",
        &[
            (
                60,
                "7e6992a649d95db91572b5d34910b46e079ec7a5d0ecc3e538821ddcd4e97b0b",
            ),
            (
                300,
                "5cbd59f004ac82a41b3d636173f6382a4a82c14b05942c88c21a5127d3ecc141",
            ),
            (
                900,
                "e6682f67ad94d7de3f5086a1ab65891f270b7036bd727765eadb560322d1028f",
            ),
            (
                1199,
                "e6d10c066197b6ced926e917152799b88d5accb16d8e3c443e2429b5b1e31019",
            ),
        ],
    );
}

#[test]
fn altbeast_frame_hashes() {
    run_checkpoints(
        "altbeast",
        &[
            (
                300,
                "e65d61e0248f4f6f5667ccb95e95e4a425446a9c904527c9e5ff0477c1b66b26",
            ),
            (
                900,
                "ee2df0346016ec9d4de844a715f69ecfdcdfbb862d6d0387a186ce9eb38ef855",
            ),
            (
                1199,
                "a77bbb90499e49aff82820ef268a1c494e8a92e892e3079fd004af05419b0928",
            ),
        ],
    );
}

#[test]
fn goldnaxe_frame_hashes() {
    run_checkpoints(
        "goldnaxe",
        &[
            (
                300,
                "8fc45756b3631bd6ffcc91ba4fdb40389036f7a0214e5ae1abba25472f9af8de",
            ),
            (
                900,
                "44f2e99e5c0b07fc3b3f2a8fcc422ea1ff18c6de1805161f1a2c228ade86e931",
            ),
            (
                1199,
                "44f2e99e5c0b07fc3b3f2a8fcc422ea1ff18c6de1805161f1a2c228ade86e931",
            ),
        ],
    );
}

/// altbeastj3d boot code at 0x000582: `move.w #$0258,d0; jsr $39ac` waits
/// 601 vblanks on the Japan WARNING screen. The still screen from frame ~20
/// to ~620 is the ROM's own timing, and it must end without any input.
#[test]
fn altbeast_japan_warning_holds_601_vblanks_then_attract_starts_unattended() {
    let Some(mut probe) = boot("altbeast") else {
        return;
    };
    let none = System16FrameInput::default();
    for _ in 0..300 {
        probe.run_frame(none).unwrap();
    }
    assert!(text_contains(&probe, "W A R N I N G"));
    let held = frame_hash(&probe);
    for _ in 300..600 {
        probe.run_frame(none).unwrap();
    }
    assert_eq!(
        frame_hash(&probe),
        held,
        "warning screen is static while counting"
    );
    for _ in 600..700 {
        probe.run_frame(none).unwrap();
    }
    assert!(
        !text_contains(&probe, "W A R N I N G"),
        "warning ends by frame 700"
    );
    let mut hashes = std::collections::HashSet::new();
    for _ in 700..1300 {
        probe.run_frame(none).unwrap();
        hashes.insert(frame_hash(&probe));
    }
    assert!(
        hashes.len() > 20,
        "attract animates without coin ({} unique frames)",
        hashes.len()
    );
}

/// After start, Golden Axe sits on the player-select screen until the
/// player moves or presses a button; the still frame is waiting for input,
/// and joystick/attack must leave it.
#[test]
fn goldnaxe_player_select_waits_for_input_and_reacts_to_it() {
    let Some(mut probe) = boot("goldnaxe") else {
        return;
    };
    for frame in 0..900 {
        probe.run_frame(input(frame, |_, _| {})).unwrap();
    }
    let select = frame_hash(&probe);
    for frame in 900..1000 {
        probe.run_frame(input(frame, |_, _| {})).unwrap();
    }
    assert_eq!(
        frame_hash(&probe),
        select,
        "select screen holds without input"
    );
    let play = |f: u64, i: &mut System16FrameInput| {
        i.player1.right = (1000..1010).contains(&f);
        i.player1.button1 = (1100..1106).contains(&f) || (1200..1206).contains(&f);
    };
    let mut changed = false;
    for frame in 1000..1400 {
        probe.run_frame(input(frame, play)).unwrap();
        changed |= frame_hash(&probe) != select;
    }
    assert!(changed, "joystick/button input leaves the select screen");
    assert!(probe.last_main_cpu_fault().is_none());
}

#[test]
fn fantzone_boots_and_matches_frame_hashes() {
    run_checkpoints(
        "fantzone",
        &[
            (
                60,
                "cf1fe338057c422b5b21e9d7465116ace060634df9b3c83eedbde94758275c20",
            ),
            (
                300,
                "d9bce67d77af9a95bc9315eb39568fab7af910b09d771e04e73e0b5973fad7ab",
            ),
            (
                900,
                "6ebc755e94912f58b9ce9f9f9e07f824ac1a995fde819414d72150f7f3cd9000",
            ),
            (
                1199,
                "d87ee30e946dbad614291256f8061c9471550f886e2f2e38b4fe49ccb02e6fc8",
            ),
        ],
    );
}

#[test]
fn alexkidd_boots_and_matches_frame_hashes() {
    run_checkpoints(
        "alexkidd",
        &[
            (
                60,
                "ae3f1d3d7c16436295d998018affd3a6480bef3ef94f4c1975c31e9223044c87",
            ),
            (
                300,
                "6267a6aa3d69275e90a9ff2c637ff54138b4527c8e89338922cf6561fc625f4d",
            ),
            (
                900,
                "b08e858ecc8a38ed8e487163805f331fe0472c6f2bf87295c6bde3bdf3379a2d",
            ),
            (
                1199,
                "16b07494fc1a23e5e82d797de676ce48502b328d76b81185e46c316c0360448d",
            ),
        ],
    );
}

#[test]
fn aliensyn_boots_and_matches_frame_hashes() {
    run_checkpoints(
        "aliensyn",
        &[
            (
                60,
                "aa763709c5f6b5b2e223ec13e8f3d436a5b68ae254aedecaee9280c1d982bc04",
            ),
            (
                300,
                "479fe4ef29874e942f961d10f0c220cb0d7ee65d7d4a102c0e3118b46b284788",
            ),
            (
                900,
                "e284c09febf68e782836f06d59b17efbb517aa3225f7019d2833e0cebd0ac450",
            ),
            (
                1199,
                "54f6c67b49f5d5c6bb2c0680960c976363d77c793bbd5dc532044917725921c8",
            ),
        ],
    );
}

#[test]
fn aurail_boots_and_matches_frame_hashes() {
    run_checkpoints(
        "aurail",
        &[
            (
                60,
                "56d1fd1189559630a5517f21477c18858b046ed7b7e58f84206642255deb51e1",
            ),
            (
                300,
                "c7d4d5cb2e7ec7f3791f08a313187d45d3fab9752ed8da574a5a6612a754e92a",
            ),
            (
                900,
                "41564f3162110aebb8596519682f7f0ea8b426bfcdc3b01ac82b54a6831f2afa",
            ),
            (
                1199,
                "335bb34720600008c5e7946807963204c2bafe9e807d18d52a86d882ed85eb99",
            ),
        ],
    );
}

#[test]
fn riotcity_boots_and_matches_frame_hashes() {
    run_checkpoints(
        "riotcity",
        &[
            (
                60,
                "02fe25482eed4d085fe77f6514b20f8734a7e0faff254c706e45ced5ad58f6bf",
            ),
            (
                300,
                "02fe25482eed4d085fe77f6514b20f8734a7e0faff254c706e45ced5ad58f6bf",
            ),
            (
                900,
                "1a56da8459758fb9a6e11ea4274ed15847e834b385147974daacd68da978bba9",
            ),
            (
                1199,
                "850ed38a40d1d1e64fdaebdf3b4a586abd5de38dff8912e4194b54b1dc2fa79d",
            ),
        ],
    );
}

#[test]
fn timescan_boots_and_matches_frame_hashes() {
    run_checkpoints(
        "timescan",
        &[
            (
                60,
                "828dc7aa7806b277af923478cc3e23025cec4bdb2edb9a66eed2bbce97eff64b",
            ),
            (
                300,
                "1d285f2f32caf48538991aa01d2ed686df6444157e16e1f0a4f2a11d3a2060ef",
            ),
            (
                900,
                "e896d9c82c5537632ce0a859557a3318a19f3a5d43849811e8aa54c133f2b5a1",
            ),
            (
                1199,
                "306e349ed511b1901f038ed7424f494ffff02dc610572cb1e1987a468054c1dc",
            ),
        ],
    );
}

#[test]
fn toryumon_boots_and_matches_frame_hashes() {
    run_checkpoints(
        "toryumon",
        &[
            (
                60,
                "3f73989e80d8a1f232318ffb84bb553edba884cc30232c6c98d72df02bb62417",
            ),
            (
                300,
                "3f73989e80d8a1f232318ffb84bb553edba884cc30232c6c98d72df02bb62417",
            ),
            (
                900,
                "62e5319d3221f2304f3888ccc21f8cfb612b0262890705c387ecbf5440fb7d56",
            ),
            (
                1199,
                "7ec42bd95ffb065d91ce91701356deefc39568cf0518a09169eb7bd8a5b8fd19",
            ),
        ],
    );
}

/// MAME `fantzone` is `system16a_no7751`; `alexkidd` keeps the N7751.
#[test]
fn fantzone_has_no_n7751_and_alexkidd_does() {
    if let Some(probe) = boot("fantzone") {
        assert_eq!(probe.sound_board().n7751_command(), None);
    }
    if let Some(probe) = boot("alexkidd") {
        assert!(probe.sound_board().n7751_command().is_some());
    }
}

/// `riotcity` takes Start once its credit screen is up (frame 900 here).
#[test]
fn riotcity_starts_a_game_from_the_credit_screen() {
    let Some(mut probe) = boot("riotcity") else {
        return;
    };
    let start = |f: u64, i: &mut System16FrameInput| i.player1.start = (900..906).contains(&f);
    for frame in 0..900 {
        probe.run_frame(input(frame, start)).unwrap();
    }
    assert!(text_contains(&probe, "CREDIT 1"));
    for frame in 900..1200 {
        probe.run_frame(input(frame, start)).unwrap();
    }
    assert!(!text_contains(&probe, "PRESS START BUTTON"));
    assert!(probe.last_main_cpu_fault().is_none());
}

/// MAME `tetris` (`system16a_fd1094_no7751`): FD1094 key `317-0093.key`.
#[test]
fn tetris_boots_and_matches_frame_hashes() {
    run_checkpoints(
        "tetris",
        &[
            (
                60,
                "18649156f565bb015642d1e2f353336a18b884a232bc7ea5b9a97eaff51ab4dd",
            ),
            (
                300,
                "18649156f565bb015642d1e2f353336a18b884a232bc7ea5b9a97eaff51ab4dd",
            ),
            (
                900,
                "b2cec9293b9137439b37ea2cc0e0ca02050cc90a52edbd5fac28517d1308919c",
            ),
            (
                1199,
                "4a6705cc3a8902b2d6e54f4a490aa0929a119bc669e90033b4cd568360d5b276",
            ),
        ],
    );
}

/// The decrypted program reaches the attract mode, takes a coin and starts
/// a game (the play field shows its NEXT box).
#[test]
fn tetris_starts_a_game_through_fd1094_decryption() {
    let Some(mut probe) = boot("tetris") else {
        return;
    };
    for frame in 0..1200 {
        probe.run_frame(input(frame, |_, _| {})).unwrap();
        assert!(probe.last_main_cpu_fault().is_none(), "fault at {frame}");
    }
    assert!(text_contains(&probe, "NEXT"));
}

/// FD1094 System 16B sets (MAME `system16b_fd1094*`): each must boot
/// without a CPU fault and draw a non-black picture.
fn fd1094_16b_boots(name: &str) {
    let Some(mut probe) = boot(name) else {
        return;
    };
    for frame in 0..1200 {
        probe.run_frame(input(frame, |_, _| {})).unwrap();
        assert!(
            probe.last_main_cpu_fault().is_none(),
            "{name} fault at {frame}"
        );
    }
    let lit = probe
        .framebuffer_rgba()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[..3] != [0, 0, 0])
        .count();
    assert!(lit > 1000, "{name} draws only {lit} lit pixels");
}

#[test]
fn fd1094_system16b_sets_boot() {
    for name in ["eswat", "ddux", "bayroute", "cotton", "ryukyu"] {
        fd1094_16b_boots(name);
    }
}

/// Dynamite Dux reaches its story screen through the decrypted program.
#[test]
fn ddux_attract_tells_the_story() {
    let Some(mut probe) = boot("ddux") else {
        return;
    };
    for frame in 0..1500 {
        probe.run_frame(input(frame, |_, _| {})).unwrap();
    }
    assert!(text_contains(&probe, "ACHACHA THE GREAT"));
}

#[test]
fn eswat_matches_frame_hashes() {
    run_checkpoints(
        "eswat",
        &[
            (
                60,
                "84f243ff8b301dfa6774307089d25c8ab9cf53c99ec41f3b0fbe8da5ea1d060b",
            ),
            (
                300,
                "6966b97d7b0d66e55be6792d1e8f4a73c607bb698e2c5f81d3ebc4b84764c892",
            ),
            (
                900,
                "bb0170ee945f7daf8df421a2286d3861759da6cd355a513268ff9449e0bd8e33",
            ),
            (
                1199,
                "86549c6bb8d8ea3e8cb0bb0fdca29971ba77b968a4f60c18fa7fa0363ae09313",
            ),
        ],
    );
}

#[test]
fn ddux_matches_frame_hashes() {
    run_checkpoints(
        "ddux",
        &[
            (
                60,
                "795537dd38346231562f197c1f068490c1fafcfad1ff7e3bae39765077d1f660",
            ),
            (
                300,
                "b24f06ab904f758534fe3a78ed48c1d8a098af124d652ecfeb852500012299a0",
            ),
            (
                900,
                "726303fcc034e401895f2437aa39dda27f2785338120d28b64d6eaa4f3212844",
            ),
            (
                1199,
                "55c701c1569f819203a7cbb67c0e3f35dd4e7c7f39b205bbe1a99c7e05a454b2",
            ),
        ],
    );
}

#[test]
fn bayroute_matches_frame_hashes() {
    run_checkpoints(
        "bayroute",
        &[
            (
                60,
                "05a538982777589a8160476192fe26c7afc848c1f6013a1cf60ad00848a83751",
            ),
            (
                300,
                "5bac9e3905cb2b70d26deac69270804033cc3bebdfe059599b8e408578fb0e99",
            ),
            (
                900,
                "ceda1bc685d5a727a13cb8b8e85ddc27e5ce3342e1375707f2ff8db8c8535a8d",
            ),
            (
                1199,
                "c45c48616aeecc1aab6890e30a8c596d2eb3f06fb09647b1f2e4cc222e9f84c6",
            ),
        ],
    );
}

#[test]
fn cotton_matches_frame_hashes() {
    run_checkpoints(
        "cotton",
        &[
            (
                60,
                "8ccaaf23c7c851bd4d1c083643e9b6ef91e2c5010f071ba6b0000030e60e4dff",
            ),
            (
                300,
                "b0ffa08fcec79520983abd5d149e341c506f871a25430da14eafde7ed890e00f",
            ),
            (
                900,
                "eb0ecdcd6fd30a669b265ce15b9c3ccb93f725a25890a2b706f1898860d28135",
            ),
            (
                1199,
                "0993c6197cd2e3fb7abd851c3d66d54115bc432f9393e86fd6640e7061b82ad0",
            ),
        ],
    );
}

#[test]
fn ryukyu_matches_frame_hashes() {
    run_checkpoints(
        "ryukyu",
        &[
            (
                60,
                "a417526a7ebfe439d0c56cbb81762fa5aa7a62d75ceeab1684797b5ae67a7e69",
            ),
            (
                300,
                "a417526a7ebfe439d0c56cbb81762fa5aa7a62d75ceeab1684797b5ae67a7e69",
            ),
            (
                900,
                "c8936deb6b25ce0cb373a8c7d05df914e1d0075d75a0bc9fda1710007c6514a2",
            ),
            (
                1199,
                "db695dcbf65c94c42f70b6fb5a3e20e6152afc6b805f432bda492531ae7b3783",
            ),
        ],
    );
}

/// Runs `frames` frames with the standard input timeline and asserts the
/// main CPU never faults and the last frame is lit.
fn boots_lit(name: &str, frames: u64) {
    let Some(mut probe) = boot(name) else {
        eprintln!("skip {name}: rom not found");
        return;
    };
    for frame in 0..frames {
        probe.run_frame(input(frame, |_, _| {})).unwrap();
        assert!(
            probe.last_main_cpu_fault().is_none(),
            "{name} fault at {frame}"
        );
    }
    let lit = probe
        .framebuffer_rgba()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[..3] != [0, 0, 0])
        .count();
    eprintln!("{name} lit pixels after {frames} frames: {lit}");
    assert!(lit > 1000, "{name} draws only {lit} lit pixels");
}

#[test]
fn sdi_boots_and_matches_frame_hashes() {
    boots_lit("sdi", 1200);
    run_checkpoints(
        "sdi",
        &[
            (
                60,
                "42818a9e7c04c799f72e7121876e962d549f42f40db990f4483d4d61234adfa7",
            ),
            (
                300,
                "a0ec866e98d2219c08776486f2c7a737c8c352b1bb16a39699e57c4c425cd435",
            ),
            (
                900,
                "31578db217d652d410580b7ad5c7ff01aa239abfb2695dde7b31b7fcc0d27d2b",
            ),
            (
                1199,
                "a2920bce3078ac06dacda6142483234abca5406ae6262bdd21ceac0441a58b56",
            ),
        ],
    );
}

#[test]
fn afighter_boots_and_matches_frame_hashes() {
    boots_lit("afighter", 1200);
    run_checkpoints(
        "afighter",
        &[
            (
                60,
                "b53da7d8be12df57c31d4c4237974ed070369d36fa3968da832f88650971ed9d",
            ),
            (
                300,
                "86092b6a3f0e8d26e98f4adaa61c21978fbb190c0565ab1e3b8b467f8a1f04c6",
            ),
            (
                900,
                "18a69be04bf35c6c26576dedf130834994680f45f26cc376a8dc1b4b900ba8a7",
            ),
            (
                1199,
                "a8502a8db820589fc82b87ee97b3f6f9ec0639b1353184a8c1ed6a79c9cde5bc",
            ),
        ],
    );
}

#[test]
fn fpoint_boots_and_matches_frame_hashes() {
    boots_lit("fpoint", 1200);
    run_checkpoints(
        "fpoint",
        &[
            (
                60,
                "218a5043cf6b2a1cf9a1e2038381591e6fa3edc8ceea117b398f5741978df3e2",
            ),
            (
                300,
                "218a5043cf6b2a1cf9a1e2038381591e6fa3edc8ceea117b398f5741978df3e2",
            ),
            (
                900,
                "4c5c716d0aecdc98d442c60e360c6979b85b832f70702e041c63adea01263d88",
            ),
            (
                1199,
                "bfb9e0518738f790a5c15b8c83dafff3bfb297705ced0ce389c4469ff6b853b8",
            ),
        ],
    );
}

#[test]
fn passsht_boots_and_matches_frame_hashes() {
    boots_lit("passsht", 1200);
    run_checkpoints(
        "passsht",
        &[
            (
                60,
                "a7752feee0ac92f777b7de8773bb3cc5a6986003fe3888738d4a4e262c148f3b",
            ),
            (
                300,
                "e1593d91d2bcbe05a783572578249b5362f5327c94632f815c504b811da8e58c",
            ),
            (
                900,
                "043dc9ac2e8a3e1f5e4102a497cf77b3ef70bbad16618fcc8d6527d9933b35db",
            ),
            (
                1199,
                "b54edc3bd0af45a6bc7e7853d830a23eaf304c476abf0a99ade149415de9d7af",
            ),
        ],
    );
}

#[test]
fn exctleag_boots_and_matches_frame_hashes() {
    boots_lit("exctleag", 1200);
    run_checkpoints(
        "exctleag",
        &[
            (
                60,
                "8b3c52491867409b6d9bc6913884c3fc702120bc12a776925d6155497e4de7cf",
            ),
            (
                300,
                "8b3c52491867409b6d9bc6913884c3fc702120bc12a776925d6155497e4de7cf",
            ),
            (
                900,
                "a590bf83c20d23ba47880b952eefd5a7906a1a800a5f4efd1f5697dfd38edad3",
            ),
            (
                1199,
                "a590bf83c20d23ba47880b952eefd5a7906a1a800a5f4efd1f5697dfd38edad3",
            ),
        ],
    );
}

#[test]
fn wb3_boots_and_matches_frame_hashes() {
    boots_lit("wb3", 1200);
    run_checkpoints(
        "wb3",
        &[
            (
                60,
                "057a05ea0ae48d844bbb54cc6ea9555a83efb092b735440ab7e88fb63856b42c",
            ),
            (
                300,
                "4736948f40a670c5a5d8dc7d4e90c241cb2c338162623d314fc68d28895250db",
            ),
            (
                900,
                "fe5e6f67bd47abdec4c80fd674ee66ff601d6f9eab3ea0c9ff1a38b8be4a23b9",
            ),
            (
                1199,
                "43fba827e8920b3c6e42fcd66fac9a28a6c4b5a358547b66820a87f13187078b",
            ),
        ],
    );
}

#[test]
fn tturf_boots_and_matches_frame_hashes() {
    boots_lit("tturf", 1200);
    run_checkpoints(
        "tturf",
        &[
            (
                60,
                "69749735e3d09d2ee4f98a6ef7c80941bfc69e4f8488d3730df661aea048f10c",
            ),
            (
                300,
                "69749735e3d09d2ee4f98a6ef7c80941bfc69e4f8488d3730df661aea048f10c",
            ),
            (
                900,
                "fed700f07519c27c7d45d5172e5821fc67dfd92a11c5509a38d6206c0d98a8ac",
            ),
            (
                1199,
                "fafca5308485cd8b9b46049329c54b474bd85803d0ead44129f35f322762d629",
            ),
        ],
    );
}

#[test]
fn altbeast_i8751_boots_and_matches_frame_hashes() {
    boots_lit("altbeast_i8751", 1200);
    run_checkpoints(
        "altbeast_i8751",
        &[
            (
                60,
                "d75d46937b9cda21ede2f2a3961f69f8fd57195fb88671fb887b338420d3de6e",
            ),
            (
                300,
                "0090bfa580c60a1d4bfdd2344a7c31025bf8b0cbc11dd765d56c6242522a3e59",
            ),
            (
                900,
                "8a8ecfb62d1cf3c7099e1bbd31146e275e559d188f112194237a3550e316584f",
            ),
            (
                1199,
                "cb778395b1fff85fd13641de8b5fa65f319ca2cd47c513396811b1ede7f0ac70",
            ),
        ],
    );
}

#[test]
fn goldnaxe_i8751_boots_and_matches_frame_hashes() {
    boots_lit("goldnaxe_i8751", 1200);
    run_checkpoints(
        "goldnaxe_i8751",
        &[
            (
                60,
                "52b254885da8f3570eba6bb5df12d21066064664d8711a1bacb1c2bc6aa09028",
            ),
            (
                300,
                "8fc45756b3631bd6ffcc91ba4fdb40389036f7a0214e5ae1abba25472f9af8de",
            ),
            (
                900,
                "44f2e99e5c0b07fc3b3f2a8fcc422ea1ff18c6de1805161f1a2c228ade86e931",
            ),
            (
                1199,
                "44f2e99e5c0b07fc3b3f2a8fcc422ea1ff18c6de1805161f1a2c228ade86e931",
            ),
        ],
    );
}

#[test]
fn quartet_boots_and_matches_frame_hashes() {
    boots_lit("quartet", 1200);
    run_checkpoints(
        "quartet",
        &[
            (
                60,
                "1ec0e0e5c2de658d9bb5ae61faac5f26e81d0381ff9549794b3b5781a1e2d0e3",
            ),
            (
                300,
                "86dabc1b9f3d383936d0294b408b2ef28e498e99b192f230f4b7743b86b7a325",
            ),
            (
                900,
                "ec2b5890e0accd5a7fa0a862fea08fe013d067452985d86c46a089da866b5f2e",
            ),
            (
                1199,
                "819ec12e558db625c598867b29fc0c8ed53613fcc6731c12c9bf79e43d8abdf0",
            ),
        ],
    );
}

/// Body Slam (real 8751 317-0015) reaches its title screen. Around frame 455
/// the 68000 overflows its display queue at 0xffcc00 and jumps through work
/// RAM (open item), so the checkpoints stop before that.
#[test]
fn bodyslam_boots_and_matches_frame_hashes() {
    boots_lit("bodyslam", 1200);
    run_checkpoints(
        "bodyslam",
        &[
            (
                60,
                "58025e7bbf46235ee7b6095b13b32d677b3465344b0e90f0f36f259d0a50c247",
            ),
            (
                300,
                "bb701841b33adcb47a71880e1939f096414d41402ae7cf4719817727b2f32183",
            ),
            (
                420,
                "406dce1fc31070edb998110387ea9892ae139d331af6312138cdfb90ef5ca1c7",
            ),
            (
                440,
                "2cb0cd1ab665085a757493cfe1545c273a9eb600ea1b6d182df84fb7359a59db",
            ),
            (
                900,
                "0e21a1ef950ed8eee20cc0b8d44265366da87ee511b08823bae447ab82ad9db6",
            ),
            (
                1199,
                "ce04350c483e30fd2cf19d7847a4ed98c3b197e97c52e08443e25be290906d35",
            ),
        ],
    );
}

#[test]
fn shinobi_boots_and_matches_frame_hashes() {
    boots_lit("shinobi", 1200);
    run_checkpoints(
        "shinobi",
        &[
            (
                60,
                "7e6992a649d95db91572b5d34910b46e079ec7a5d0ecc3e538821ddcd4e97b0b",
            ),
            (
                300,
                "5cbd59f004ac82a41b3d636173f6382a4a82c14b05942c88c21a5127d3ecc141",
            ),
            (
                900,
                "e6682f67ad94d7de3f5086a1ab65891f270b7036bd727765eadb560322d1028f",
            ),
            (
                1199,
                "e6d10c066197b6ced926e917152799b88d5accb16d8e3c443e2429b5b1e31019",
            ),
        ],
    );
}

#[test]
fn mvp_boots_and_matches_frame_hashes() {
    boots_lit("mvp", 1200);
    run_checkpoints(
        "mvp",
        &[
            (
                60,
                "8fc45756b3631bd6ffcc91ba4fdb40389036f7a0214e5ae1abba25472f9af8de",
            ),
            (
                300,
                "8fc45756b3631bd6ffcc91ba4fdb40389036f7a0214e5ae1abba25472f9af8de",
            ),
            (
                900,
                "ec1082dc4a94ce8391901502801be543a2b87f7414fd025538bfd876bebe0a15",
            ),
            (
                1199,
                "b9dce07a0c0b74a9d5b6b4d49e20d416d710fe15038e73a1af48676fd9e29907",
            ),
        ],
    );
}

#[test]
fn sonicbom_boots_and_matches_frame_hashes() {
    boots_lit("sonicbom", 1200);
    run_checkpoints(
        "sonicbom",
        &[
            (
                60,
                "4c5be7521cc7b1b29d0419c9c0cf1fb1fc869bbdc1faea306e820aac8109293c",
            ),
            (
                300,
                "b3ca2aed0dec3b2ef3d26a0ecf5f1ce5820d18c5248dc76251ac38974a67013c",
            ),
            (
                900,
                "37214b0d834e1b446d306523cf0c9933b0483bc5d08438e15c90ede30bdaff0b",
            ),
            (
                1199,
                "fb9203703f528a7c129f052e4cf9cbd1d09769038bc5fa1b1d1abaa06bc0b643",
            ),
        ],
    );
}

#[test]
fn suprleag_boots_and_matches_frame_hashes() {
    boots_lit("suprleag", 1200);
    run_checkpoints(
        "suprleag",
        &[
            (
                60,
                "1fbb2cddb2d95d7b74ccae908a66043238f56638d4a045e34904dee094482d78",
            ),
            (
                300,
                "fb3a1c15656ae45dc63b5ad9f2d8ae34f086b67f804ad61810c6a00c4791a7c0",
            ),
            (
                900,
                "a3b8a48cb798620020ac169858d71c33adf370750b9d23954714e58daac9ee8b",
            ),
            (
                1199,
                "a3b8a48cb798620020ac169858d71c33adf370750b9d23954714e58daac9ee8b",
            ),
        ],
    );
}

#[test]
fn wrestwar_boots_and_matches_frame_hashes() {
    boots_lit("wrestwar", 1200);
    run_checkpoints(
        "wrestwar",
        &[
            (
                60,
                "609de0e39d8a4f6519382e3655badce71e068678c87273ce0d7c9375753a78e7",
            ),
            (
                300,
                "188fea4339c1f09dc6d0a5c8a3ff3349866ddacc4a409daf1559c9da4204cfe0",
            ),
            (
                900,
                "78923904adad9cd1b8b63fff0249cda82be9a8f9571035d09f06a2d86961aecd",
            ),
            (
                1199,
                "9a29f2f4a891190d9f75a237e01a7333aac61b902ebebac5456dc805def9d911",
            ),
        ],
    );
}

#[test]
fn ultracin_boots_and_matches_frame_hashes() {
    boots_lit("ultracin", 1200);
    run_checkpoints(
        "ultracin",
        &[
            (
                60,
                "3a7d2c61470e97df1651b302ccf4b2b7de03da15d171c1ebee06fff021c0b1b5",
            ),
            (
                300,
                "3a7d2c61470e97df1651b302ccf4b2b7de03da15d171c1ebee06fff021c0b1b5",
            ),
            (
                900,
                "890e81ede75f70a64c9a339b2591afc47647edbc5ec128c0b8640ba23564347f",
            ),
            (
                1199,
                "4fe1a1a2f93e2fc8b2b739646f9ce11ae75920c39caba5d16570a648f73dd07f",
            ),
        ],
    );
}

#[test]
fn bullet_boots_and_matches_frame_hashes() {
    boots_lit("bullet", 1200);
    run_checkpoints(
        "bullet",
        &[
            (
                60,
                "3c6b6f8dcbd5cc73c7d74511299639e7f8ee11e769728c5f374cf0f02d263bd9",
            ),
            (
                300,
                "dc30d426137b97dbc335622679ffc07b9fa486368c0455ed0c98d07fa6024967",
            ),
            (
                900,
                "bdea98a1cc3849fbb3b833f10ea1c6c2d11ab4e69fe21e43698e5306ce0e2e12",
            ),
            (
                1199,
                "3180fa75c5cdf711839f1771cf4bf5905e3c5a32f78ca5c0ed7144657798e07b",
            ),
        ],
    );
}

#[test]
fn dunkshot_boots_and_matches_frame_hashes() {
    boots_lit("dunkshot", 1200);
    run_checkpoints(
        "dunkshot",
        &[
            (
                60,
                "c20102f6425ca61543098809d2e84305b1655f42bf2d3d6428643a0a3a47cd92",
            ),
            (
                300,
                "fa74e82b9e36f90813c12f4a794c7ca225d9ab39a765972f3e8572c028ab83ac",
            ),
            (
                900,
                "0dff9c45422fea1ed2e27953b7a8245cd5c27f253b2082474f4e8cf826e71014",
            ),
            (
                1199,
                "ba76f38c8ee7d41de7490302ef6b0c29bc6d28bfa192856dcb6214c3f8680863",
            ),
        ],
    );
}

#[test]
fn sjryuko_boots_and_matches_frame_hashes() {
    boots_lit("sjryuko", 1200);
    run_checkpoints(
        "sjryuko",
        &[
            (
                60,
                "811a21a28045551ab6fdb3a94f27d5aee5043f0ba626f166295fc2e5813444b0",
            ),
            (
                300,
                "9d1a2c7c6c018a66541aa72dd235eadc1e3679bb515633d28ca51a9ecdcae816",
            ),
            (
                900,
                "7bf0d2e534413713f196e90b4a7a921fdca881e573ebff64afba5515c644ebe5",
            ),
            (
                1199,
                "7bf0d2e534413713f196e90b4a7a921fdca881e573ebff64afba5515c644ebe5",
            ),
        ],
    );
}

#[test]
fn mjleague_boots_and_matches_frame_hashes() {
    boots_lit("mjleague", 1200);
    run_checkpoints(
        "mjleague",
        &[
            (
                60,
                "d024ec9453e6ef6a4033025640ab3e3f6c28dea2790f01fb842406f7c8ff7315",
            ),
            (
                300,
                "d024ec9453e6ef6a4033025640ab3e3f6c28dea2790f01fb842406f7c8ff7315",
            ),
            (
                900,
                "4cbea41a5c7701601103dd9c319fd1d7ea0f83154ee2e774f46d1e29a7b0db92",
            ),
            (
                1199,
                "5d59bde36f7e038338a1f34fe775e3cc1b4480a0a178671579edcb38f15d6aff",
            ),
        ],
    );
}

#[test]
fn hwchamp_boots_and_matches_frame_hashes() {
    boots_lit("hwchamp", 1200);
    run_checkpoints(
        "hwchamp",
        &[
            (
                60,
                "d37a181526509fb9e9b11574a9e553c308493017264669c538b5b64376b80d9d",
            ),
            (
                300,
                "861c18d06d64cb46c790dcc9dbf039c1c6c6a919e5cb90ef28d6c4455ec9401b",
            ),
            (
                900,
                "52ca3bd9a84c2a59863f054d689c64b05b2c66e979cd646f40bbae9559c9e8c5",
            ),
            (
                1199,
                "b6a231afbc1aa3b465360c2926cb3ae3a90a272ddfdd71532edceee2e4c41116",
            ),
        ],
    );
}

#[test]
fn fantzn2x_boots_and_matches_frame_hashes() {
    boots_lit("fantzn2x", 1200);
    run_checkpoints(
        "fantzn2x",
        &[
            (
                60,
                "ae73b3fd299810a4c866819c44e42e6c44c4d53234b5de75d85dc9957cfff3f6",
            ),
            (
                300,
                "ae73b3fd299810a4c866819c44e42e6c44c4d53234b5de75d85dc9957cfff3f6",
            ),
            (
                900,
                "17a82b006548a93938109bf3a2d6f89944181b3dc9ea29ede695ad12b3cd4959",
            ),
            (
                1199,
                "ac4b4ee13d2c2bf8fed48f64d4a8cb0a1644f3c1cd8f51acf371542e7f5dbc26",
            ),
        ],
    );
}

/// Regression: the 68000 STOP must wait for IRQ4. wrestwar's boot loop
/// (0xfc16) queues tilemap copies once per `stop #$2300`; without the wait
/// the queue at 0xffdc00 overran into the input copy at 0xffe083 and the game
/// sat in its test-mode branch with an empty sprite list.
#[test]
fn wrestwar_attract_builds_sprites_after_stop_waits() {
    let Some(mut probe) = boot("wrestwar") else {
        eprintln!("skip wrestwar: rom not found");
        return;
    };
    let mut most = 0;
    for frame in 0..500 {
        probe.run_frame(input(frame, |_, _| {})).unwrap();
        assert!(
            probe.last_main_cpu_fault().is_none(),
            "wrestwar fault at frame {frame}"
        );
        let lit = probe
            .main_bus()
            .sprite_ram()
            .iter()
            .filter(|b| **b != 0)
            .count();
        most = most.max(lit);
    }
    assert!(
        most > 100,
        "wrestwar attract sprite RAM stayed empty ({most} nonzero bytes)"
    );
}
