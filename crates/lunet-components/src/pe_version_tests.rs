//! Minimal PE images built in memory (no game directory is read): version strings, title rule,
//! damaged and truncated files.

use super::*;

fn utf16z(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

fn pad4(buf: &mut Vec<u8>) {
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }
}

/// A `VS_VERSIONINFO`-style node; `value_len` is `wValueLength` as written.
fn node(key: &str, text: bool, value: &[u8], value_len: u16, children: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0, 0];
    out.extend(value_len.to_le_bytes());
    out.extend(u16::from(text).to_le_bytes());
    out.extend(utf16z(key));
    pad4(&mut out);
    out.extend(value);
    for child in children {
        pad4(&mut out);
        out.extend(child);
    }
    let len = u16::try_from(out.len()).unwrap();
    out[..2].copy_from_slice(&len.to_le_bytes());
    out
}

fn string(key: &str, value: &str) -> Vec<u8> {
    let units = u16::try_from(value.encode_utf16().count() + 1).unwrap();
    node(key, true, &utf16z(value), units, &[])
}

/// `VS_VERSIONINFO` with one `StringTable` holding `strings`.
pub(crate) fn version_info(strings: &[(&str, &str)]) -> Vec<u8> {
    let mut fixed = vec![0u8; 52];
    fixed[..4].copy_from_slice(&0xfeef_04bdu32.to_le_bytes());
    let table: Vec<Vec<u8>> = strings.iter().map(|(k, v)| string(k, v)).collect();
    let table = node("080404b0", true, &[], 0, &table);
    let info = node("StringFileInfo", true, &[], 0, &[table]);
    let translation = node("Translation", false, &[0x04, 0x08, 0xb0, 0x04], 4, &[]);
    let var = node("VarFileInfo", true, &[], 0, &[translation]);
    node("VS_VERSION_INFO", false, &fixed, 52, &[info, var])
}

const RSRC_RVA: u32 = 0x1000;
const RSRC_RAW: usize = 0x200;

/// PE32+ (`plus`) or PE32 image whose only section is `.rsrc` holding one resource of `kind`
/// (16 = `RT_VERSION`) with `data`. `rsrc_rva` 0 drops the resource directory.
pub(crate) fn image(plus: bool, kind: u32, data: &[u8], rsrc_rva: u32) -> Vec<u8> {
    let mut rsrc = vec![0u8; 88];
    let dir = |rsrc: &mut Vec<u8>, at: usize, id: u32, target: u32| {
        rsrc[at + 14..at + 16].copy_from_slice(&1u16.to_le_bytes());
        rsrc[at + 16..at + 20].copy_from_slice(&id.to_le_bytes());
        rsrc[at + 20..at + 24].copy_from_slice(&target.to_le_bytes());
    };
    dir(&mut rsrc, 0, kind, 0x8000_0000 | 24);
    dir(&mut rsrc, 24, 1, 0x8000_0000 | 48);
    dir(&mut rsrc, 48, 0x804, 72);
    rsrc[72..76].copy_from_slice(&(RSRC_RVA + 88).to_le_bytes());
    rsrc[76..80].copy_from_slice(&u32::try_from(data.len()).unwrap().to_le_bytes());
    rsrc.extend(data);
    let raw_size = rsrc.len().div_ceil(0x200) * 0x200;
    rsrc.resize(raw_size, 0);

    let (opt_size, count_at, dirs_at, magic) = if plus { (240u16, 108, 112, 0x20bu16) } else { (224, 92, 96, 0x10b) };
    let mut out = vec![0u8; RSRC_RAW];
    out[..2].copy_from_slice(b"MZ");
    out[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    out[0x40..0x44].copy_from_slice(b"PE\0\0");
    out[0x44..0x46].copy_from_slice(&(if plus { 0x8664u16 } else { 0x014c }).to_le_bytes());
    out[0x46..0x48].copy_from_slice(&1u16.to_le_bytes());
    out[0x54..0x56].copy_from_slice(&opt_size.to_le_bytes());
    let opt = 0x58;
    out[opt..opt + 2].copy_from_slice(&magic.to_le_bytes());
    out[opt + count_at..opt + count_at + 4].copy_from_slice(&16u32.to_le_bytes());
    let res = opt + dirs_at + 16;
    out[res..res + 4].copy_from_slice(&rsrc_rva.to_le_bytes());
    out[res + 4..res + 8].copy_from_slice(&u32::try_from(raw_size).unwrap().to_le_bytes());
    let sec = opt + usize::from(opt_size);
    out[sec..sec + 5].copy_from_slice(b".rsrc");
    out[sec + 8..sec + 12].copy_from_slice(&u32::try_from(raw_size).unwrap().to_le_bytes());
    out[sec + 12..sec + 16].copy_from_slice(&RSRC_RVA.to_le_bytes());
    out[sec + 16..sec + 20].copy_from_slice(&u32::try_from(raw_size).unwrap().to_le_bytes());
    out[sec + 20..sec + 24].copy_from_slice(&u32::try_from(RSRC_RAW).unwrap().to_le_bytes());
    out.extend(rsrc);
    out
}

/// A PE32+ game executable with these version strings.
pub(crate) fn game_exe(strings: &[(&str, &str)]) -> Vec<u8> {
    image(true, RT_VERSION, &version_info(strings), RSRC_RVA)
}

fn strings_of(bytes: &[u8]) -> Option<VersionStrings> {
    parse_version_block(&version_block(&mut &bytes[..])?)
}

#[test]
fn product_name_and_file_description_are_read_from_pe32_plus_and_pe32() {
    let strings = [("CompanyName", "Team Cherry"), ("FileDescription", "Hollow Knight"), ("ProductName", "空洞骑士 Hollow Knight")];
    for plus in [true, false] {
        let bytes = image(plus, RT_VERSION, &version_info(&strings), RSRC_RVA);
        let read = strings_of(&bytes).unwrap();
        assert_eq!(read.product_name.as_deref(), Some("空洞骑士 Hollow Knight"), "plus={plus}");
        assert_eq!(read.file_description.as_deref(), Some("Hollow Knight"));
        assert_eq!(title_of(&read).as_deref(), Some("空洞骑士 Hollow Knight"));
    }
}

#[test]
fn title_falls_back_from_product_name_to_file_description_then_none() {
    let title = |s: &[(&str, &str)]| title_of(&strings_of(&game_exe(s)).unwrap());
    assert_eq!(title(&[("FileDescription", "A Short Hike")]).as_deref(), Some("A Short Hike"));
    assert_eq!(title(&[("ProductName", "Unity"), ("FileDescription", "Celeste")]).as_deref(), Some("Celeste"));
    assert_eq!(title(&[("ProductName", "  \t "), ("FileDescription", "Celeste")]).as_deref(), Some("Celeste"));
    assert_eq!(title(&[("ProductName", "UnityPlayer"), ("FileDescription", "Game")]), None);
    assert_eq!(title(&[("CompanyName", "Nobody")]), None);
    // No resource directory, or resources without RT_VERSION: no strings at all.
    assert_eq!(strings_of(&image(true, RT_VERSION, &version_info(&[("ProductName", "X")]), 0)), None);
    assert_eq!(strings_of(&image(true, 3, &version_info(&[("ProductName", "X")]), RSRC_RVA)), None);
}

#[test]
fn display_name_cleans_and_refuses_generic_names() {
    assert_eq!(display_name("  Hades™  II\u{0}\r\n").as_deref(), Some("Hades II"));
    assert_eq!(display_name("Portal 2").as_deref(), Some("Portal 2"));
    assert_eq!(display_name("Hollow Knight Game").as_deref(), Some("Hollow Knight Game"));
    assert_eq!(display_name("原神").as_deref(), Some("原神"));
    for generic in [
        "Unity", "unity player", "UnityPlayer", "Unity 2021.3.5f1", "Game", "GAME 2", "Launcher", "UE4Game",
        "Unreal Engine", "Microsoft® Windows® Operating System", "Win64", "---", "", "   ",
    ] {
        assert_eq!(display_name(generic), None, "{generic:?}");
    }
    assert_eq!(display_name(&"x".repeat(129)), None);
    assert_eq!(display_name(&"x".repeat(128)).map(|s| s.len()), Some(128));
}

#[test]
fn truncated_images_never_panic_and_yield_nothing_before_the_version_block_ends() {
    let bytes = game_exe(&[("ProductName", "Celeste")]);
    let block_end = RSRC_RAW + 88 + version_info(&[("ProductName", "Celeste")]).len();
    for cut in 0..bytes.len() {
        let read = strings_of(&bytes[..cut]);
        if cut < block_end {
            assert_eq!(read, None, "cut={cut}");
        }
    }
    assert!(strings_of(&bytes[..block_end]).is_some());
}

#[test]
fn damaged_headers_and_resource_trees_yield_nothing() {
    let good = game_exe(&[("ProductName", "Celeste")]);
    let patched = |at: usize, bytes: &[u8]| {
        let mut b = good.clone();
        b[at..at + bytes.len()].copy_from_slice(bytes);
        strings_of(&b)
    };
    assert_eq!(patched(0, b"ZM"), None);
    assert_eq!(patched(0x3c, &0xffff_fff0u32.to_le_bytes()), None, "e_lfanew past the end");
    assert_eq!(patched(0x40, b"PX"), None);
    assert_eq!(patched(0x46, &0xffffu16.to_le_bytes()), None, "too many sections");
    assert_eq!(patched(0x46, &0u16.to_le_bytes()), None, "no sections");
    assert_eq!(patched(0x58, &0x999u16.to_le_bytes()), None, "unknown optional header");
    // Directory entry pointing outside the resource section, a leaf where a directory belongs,
    // a directory loop back to the root, and a data entry far past the section.
    assert_eq!(patched(RSRC_RAW + 20, &0x8fff_0000u32.to_le_bytes()), None);
    assert_eq!(patched(RSRC_RAW + 20, &72u32.to_le_bytes()), None);
    assert_eq!(patched(RSRC_RAW + 44, &0x8000_0000u32.to_le_bytes()), None);
    assert_eq!(patched(RSRC_RAW + 72, &0x7fff_0000u32.to_le_bytes()), None);
    assert_eq!(patched(RSRC_RAW + 76, &0x00ff_ffffu32.to_le_bytes()), None, "block over the cap");
    // A zero-length child inside the version block stops the walk instead of looping.
    let mut block = version_info(&[("ProductName", "Celeste")]);
    let child = block.windows(4).position(|w| w == [b'S', 0, b't', 0]).unwrap() - 6;
    block[child..child + 2].copy_from_slice(&0u16.to_le_bytes());
    assert_eq!(parse_version_block(&block).map(|s| s.product_name), Some(None));
    assert_eq!(parse_version_block(&[]), None);
    assert_eq!(parse_version_block(&string("VS_VERSION_INFO", "x")[..5]), None);
}

#[test]
fn version_strings_are_read_from_a_file_with_small_reads() {
    let dir = std::env::temp_dir().join(format!("lunet-pe-version-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("Celeste.exe");
    fs::write(&exe, game_exe(&[("ProductName", "Celeste")])).unwrap();
    assert_eq!(exe_title(&exe).as_deref(), Some("Celeste"));
    fs::write(&exe, b"MZ").unwrap();
    assert_eq!(exe_title(&exe), None);
    assert_eq!(exe_title(&dir.join("missing.exe")), None);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn product_version_is_preferred_over_file_version_and_names_are_not_versions() {
    let both = strings_of(&game_exe(&[
        ("ProductName", "Celeste"),
        ("FileDescription", "Celeste"),
        ("ProductVersion", "1.4.0.0"),
        ("FileVersion", "1.3.3.26"),
    ]))
    .unwrap();
    assert_eq!(both.product_version.as_deref(), Some("1.4.0.0"));
    assert_eq!(both.file_version.as_deref(), Some("1.3.3.26"));
    assert_eq!(both.product_or_file_version(), Some("1.4.0.0"));
    assert_eq!(title_of(&both).as_deref(), Some("Celeste"));

    let file_only = strings_of(&game_exe(&[
        ("ProductName", "Celeste"),
        ("FileVersion", "1.3.3.26"),
    ]))
    .unwrap();
    assert_eq!(file_only.product_version, None);
    assert_eq!(file_only.product_or_file_version(), Some("1.3.3.26"));

    let blank_product = strings_of(&game_exe(&[
        ("ProductName", "Celeste"),
        ("ProductVersion", "  \t "),
        ("FileVersion", "1.3.3.26"),
    ]))
    .unwrap();
    assert_eq!(blank_product.product_or_file_version(), Some("1.3.3.26"));

    let names_only = strings_of(&game_exe(&[
        ("ProductName", "1.4.0.0"),
        ("FileDescription", "1.3.3.26"),
    ]))
    .unwrap();
    assert_eq!(names_only.product_or_file_version(), None);
    assert_eq!(names_only.product_version, None);
    assert_eq!(names_only.file_version, None);

    let dir = crate::tests::scratch();
    let exe = dir.join("game.exe");
    fs::write(
        &exe,
        game_exe(&[("ProductName", "Celeste"), ("ProductVersion", "1.4.0.0")]),
    )
    .unwrap();
    assert_eq!(exe_version(&exe).as_deref(), Some("1.4.0.0"));
    assert_eq!(exe_title(&exe).as_deref(), Some("Celeste"));
    fs::write(&exe, b"not a pe").unwrap();
    assert_eq!(exe_version(&exe), None);
}
