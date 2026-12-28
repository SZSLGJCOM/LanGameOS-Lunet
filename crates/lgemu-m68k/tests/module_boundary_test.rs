use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn rust_files(root: &Path) -> Vec<PathBuf> {
    let mut pending = vec![root.to_path_buf()];
    let mut files = Vec::new();
    while let Some(path) = pending.pop() {
        for entry in fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().and_then(|value| value.to_str()) == Some("rs") {
                files.push(path);
            }
        }
    }
    files
}

fn rust_identifiers(source: &str) -> Vec<String> {
    let bytes = source.as_bytes();
    let mut identifiers = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'/' && bytes.get(index + 1) == Some(&b'/') {
            index += 2;
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        if bytes[index] == b'/' && bytes.get(index + 1) == Some(&b'*') {
            index += 2;
            let mut depth = 1usize;
            while index < bytes.len() && depth > 0 {
                if bytes[index] == b'/' && bytes.get(index + 1) == Some(&b'*') {
                    depth += 1;
                    index += 2;
                } else if bytes[index] == b'*' && bytes.get(index + 1) == Some(&b'/') {
                    depth -= 1;
                    index += 2;
                } else {
                    index += 1;
                }
            }
            continue;
        }
        if bytes[index] == b'"' {
            index += 1;
            while index < bytes.len() {
                if bytes[index] == b'\\' {
                    index += 2;
                } else if bytes[index] == b'"' {
                    index += 1;
                    break;
                } else {
                    index += 1;
                }
            }
            continue;
        }
        if bytes[index].is_ascii_alphabetic() || bytes[index] == b'_' {
            let start = index;
            index += 1;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
            {
                index += 1;
            }
            identifiers.push(source[start..index].to_string());
            continue;
        }
        index += 1;
    }
    identifiers
}

fn contains_sequence(tokens: &[String], expected: &[&str]) -> bool {
    tokens.windows(expected.len()).any(|window| {
        window
            .iter()
            .map(String::as_str)
            .eq(expected.iter().copied())
    })
}

fn declares_opcode_decoder(tokens: &[String]) -> bool {
    tokens.iter().enumerate().any(|(index, token)| {
        token == "fn"
            && tokens[index..tokens.len().min(index + 24)]
                .windows(2)
                .any(|window| window[0] == "opcode" && window[1] == "u16")
    })
}

fn dependency_names(manifest: &str) -> BTreeSet<String> {
    let document: toml::Table = manifest.parse().expect("valid Cargo manifest");
    ["dependencies", "dev-dependencies", "build-dependencies"]
        .into_iter()
        .filter_map(|key| document.get(key))
        .flat_map(|value| value.as_table().expect("dependency table").keys().cloned())
        .collect()
}

#[test]
fn arcade_does_not_own_a_cpu_or_decoder() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let arcade_src = workspace.join("crates/lgemu-arcade/src");

    assert!(!arcade_src.join("cpu.rs").exists());
    for path in rust_files(&arcade_src) {
        let tokens = rust_identifiers(&fs::read_to_string(&path).unwrap());
        assert!(
            !contains_sequence(&tokens, &["struct", "Cpu68000Lite"]),
            "CPU state remains in {}",
            path.display()
        );
        assert!(
            !contains_sequence(&tokens, &["impl", "Cpu68000Lite"]),
            "CPU implementation remains in {}",
            path.display()
        );
        assert!(
            !declares_opcode_decoder(&tokens),
            "opcode decoder remains in {}",
            path.display()
        );
    }
}

#[test]
fn cargo_dependencies_point_from_arcade_to_the_shared_core_only() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let shared = fs::read_to_string(workspace.join("crates/lgemu-m68k/Cargo.toml")).unwrap();
    let arcade = fs::read_to_string(workspace.join("crates/lgemu-arcade/Cargo.toml")).unwrap();
    let shared_dependencies = dependency_names(&shared);
    let arcade_dependencies = dependency_names(&arcade);

    assert!(!shared_dependencies.contains("lgemu-arcade"));
    assert!(arcade_dependencies.contains("lgemu-m68k"));
}

#[test]
fn shared_core_is_split_into_focused_modules() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let required = [
        "cpu.rs",
        "decode.rs",
        "effective_address.rs",
        "exception.rs",
        "flags.rs",
        "instructions/arithmetic.rs",
        "instructions/bit.rs",
        "instructions/branch.rs",
        "instructions/data_move.rs",
        "instructions/shift.rs",
        "instructions/system.rs",
    ];
    for relative in required {
        assert!(
            src.join(relative).is_file(),
            "missing focused module {relative}"
        );
    }

    for path in rust_files(&src) {
        let line_count = fs::read_to_string(&path).unwrap().lines().count();
        assert!(
            line_count < 3_000,
            "{} has {line_count} lines; shared M68K files must remain below 3,000",
            path.display()
        );
    }

    let decoder = fs::read_to_string(src.join("decode.rs")).unwrap();
    assert!(
        decoder.lines().count() < 200,
        "decoder orchestration became a giant module"
    );
    let decoder_tokens = rust_identifiers(&decoder);
    assert!(contains_sequence(
        &decoder_tokens,
        &["impl", "Cpu68000Lite", "pub", "crate", "fn", "execute"]
    ));
    assert!(declares_opcode_decoder(&decoder_tokens));

    let module_tokens =
        rust_identifiers(&fs::read_to_string(src.join("instructions/mod.rs")).unwrap());
    for family in [
        "arithmetic",
        "bit",
        "branch",
        "data_move",
        "shift",
        "system",
    ] {
        assert!(
            contains_sequence(&module_tokens, &["mod", family]),
            "instruction family {family} is not owned by instructions/mod.rs"
        );
        let path = src.join(format!("instructions/{family}.rs"));
        let tokens = rust_identifiers(&fs::read_to_string(&path).unwrap());
        assert!(
            contains_sequence(&tokens, &["impl", "Cpu68000Lite"]),
            "instruction family {family} does not own CPU behavior"
        );
        assert!(
            tokens.iter().any(|token| token.starts_with("execute_")),
            "instruction family {family} does not expose decoder behavior"
        );
    }
}
