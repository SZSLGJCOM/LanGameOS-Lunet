//! Inspect guest ELF files and build Box64 launch arguments for x86 games.
//! The native ARM64 Steam client runs separately. The Box64 runtime expects:

//! * x86_64 libraries (Arch `usr/lib`) in [`X86_64_LIB_DIR`],
//! * i386 libraries (Arch multilib `usr/lib32`) in [`I386_LIB_DIR`],
//! * x86_64 executables (Arch `usr/bin`) in [`X86_BIN_DIR`].
//!
//! Both library directories are in box64's built-in search list (v0.4.4 `src/core.c`,
//! `LoadLDPath`: `/usr/lib/x86_64-linux-gnu` for 64-bit, `/usr/lib/i386-linux-gnu` for box32),
//! so no `BOX64_LD_LIBRARY_PATH` is set: box64 reads that one variable for both the 64-bit and
//! the box32 search path, and a single value cannot name the right directory for both.
//!
//! Every `BOX64_*` key used here is documented in box64 v0.4.4 `docs/USAGE.md`.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

/// box64 inside the guest (aarch64 ELF).
pub const BOX64_PATH: &str = "/usr/bin/box64";
/// x86_64 shared libraries; box64 default search directory for 64-bit programs.
pub const X86_64_LIB_DIR: &str = "/usr/lib/x86_64-linux-gnu";
/// i386 shared libraries; box64 default search directory for box32 programs.
pub const I386_LIB_DIR: &str = "/usr/lib/i386-linux-gnu";
/// x86_64 executables (kept off `PATH`, so guest-native tools are never shadowed).
pub const X86_BIN_DIR: &str = "/usr/lib/lunet-x86/bin";
/// x86_64 bash that box64 runs shell scripts with (`BOX64_BASH`).
pub const X86_BASH: &str = "/usr/lib/lunet-x86/bin/bash";

/// Env keys this crate sets on a box64 launch.
pub const BOX64_ENV_KEYS: [&str; 4] = ["BOX64_PATH", "BOX64_BASH", "BOX64_LOG", "BOX64_NOBANNER"];

const EM_386: u16 = 3;
const EM_X86_64: u16 = 62;
const EM_AARCH64: u16 = 183;

/// Machine of an ELF file, read from its header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElfMachine {
    /// `ELFCLASS64`, `EM_X86_64`: runs under box64.
    X86_64,
    /// `ELFCLASS32`, `EM_386`: runs under box32 (box64 built with `BOX32=ON`).
    I386,
    /// `ELFCLASS64`, `EM_AARCH64`: runs natively.
    Aarch64,
    /// Any other class/machine pair.
    Other { class: u8, machine: u16 },
}

impl ElfMachine {
    pub fn is_x86(self) -> bool {
        matches!(self, Self::X86_64 | Self::I386)
    }
}

/// Bytes of the ELF identification plus `e_type` and `e_machine`.
pub const ELF_PROBE_LEN: usize = 20;

/// Classify an ELF header. `None` for anything that is not a little-endian ELF file (scripts,
/// big-endian objects, short reads).
pub fn elf_machine(header: &[u8]) -> Option<ElfMachine> {
    let header = header.get(..ELF_PROBE_LEN)?;
    if header[..4] != *b"\x7fELF" || header[5] != 1 {
        return None;
    }
    let class = header[4];
    let machine = u16::from_le_bytes([header[18], header[19]]);
    Some(match (class, machine) {
        (2, EM_X86_64) => ElfMachine::X86_64,
        (1, EM_386) => ElfMachine::I386,
        (2, EM_AARCH64) => ElfMachine::Aarch64,
        (class, machine) => ElfMachine::Other { class, machine },
    })
}

/// [`elf_machine`] of a file; `Ok(None)` when it is not an ELF file.
pub fn elf_machine_of(path: &Path) -> io::Result<Option<ElfMachine>> {
    let mut header = [0u8; ELF_PROBE_LEN];
    let mut file = File::open(path)?;
    let mut filled = 0;
    while filled < header.len() {
        match file.read(&mut header[filled..])? {
            0 => return Ok(None),
            n => filled += n,
        }
    }
    Ok(elf_machine(&header))
}

/// Host path of a guest absolute path inside the rootfs at `rootfs`.
pub fn host_path(rootfs: &Path, guest: &str) -> std::path::PathBuf {
    rootfs.join(guest.trim_start_matches('/'))
}

/// What the x86 runtime is missing from an imported rootfs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum X86LayoutError {
    /// [`BOX64_PATH`] is absent or not an aarch64 ELF.
    Box64,
    /// [`X86_BASH`] is absent or not an x86_64 ELF.
    Bash,
    /// [`X86_64_LIB_DIR`] has no x86_64 `libc.so.6`.
    X86_64Libs,
    /// [`I386_LIB_DIR`] has no i386 `libc.so.6`.
    I386Libs,
}

/// Check the steamos-x86 rootfs layout on the host side, before PRoot starts.
pub fn check_layout(rootfs: &Path) -> Result<(), X86LayoutError> {
    let is = |guest: &str, want: ElfMachine| {
        matches!(elf_machine_of(&host_path(rootfs, guest)), Ok(Some(m)) if m == want)
    };
    if !is(BOX64_PATH, ElfMachine::Aarch64) {
        return Err(X86LayoutError::Box64);
    }
    if !is(X86_BASH, ElfMachine::X86_64) {
        return Err(X86LayoutError::Bash);
    }
    if !is(&format!("{X86_64_LIB_DIR}/libc.so.6"), ElfMachine::X86_64) {
        return Err(X86LayoutError::X86_64Libs);
    }
    if !is(&format!("{I386_LIB_DIR}/libc.so.6"), ElfMachine::I386) {
        return Err(X86LayoutError::I386Libs);
    }
    Ok(())
}

/// `BOX64_LOG` levels (USAGE.md: 0 none, 1 minimal, 2 debug, 3 verbose).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Box64Log {
    Off = 0,
    Minimal = 1,
    Debug = 2,
    Verbose = 3,
}

/// One x86 program run through box64.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Box64Launch {
    /// x86 argv; `program[0]` is an absolute guest path (an x86 ELF or a script for
    /// [`X86_BASH`]).
    pub program: Vec<String>,
    pub log: Box64Log,
}

impl Box64Launch {
    /// `box64 <program...>`.
    pub fn argv(&self) -> Vec<String> {
        let mut argv = Vec::with_capacity(self.program.len() + 1);
        argv.push(BOX64_PATH.to_owned());
        argv.extend(self.program.iter().cloned());
        argv
    }

    /// `BOX64_PATH` (where x86 binaries are looked up), `BOX64_BASH` (x86 bash for scripts),
    /// `BOX64_LOG`, `BOX64_NOBANNER`.
    pub fn env(&self) -> Vec<(String, String)> {
        vec![
            ("BOX64_PATH".into(), X86_BIN_DIR.into()),
            ("BOX64_BASH".into(), X86_BASH.into()),
            ("BOX64_LOG".into(), (self.log as u8).to_string()),
            ("BOX64_NOBANNER".into(), "1".into()),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(class: u8, data: u8, machine: u16) -> [u8; ELF_PROBE_LEN] {
        let mut h = [0u8; ELF_PROBE_LEN];
        h[..4].copy_from_slice(b"\x7fELF");
        h[4] = class;
        h[5] = data;
        h[18..20].copy_from_slice(&machine.to_le_bytes());
        h
    }

    #[test]
    fn elf_headers_are_classified() {
        assert_eq!(elf_machine(&header(2, 1, 62)), Some(ElfMachine::X86_64));
        assert_eq!(elf_machine(&header(1, 1, 3)), Some(ElfMachine::I386));
        assert_eq!(elf_machine(&header(2, 1, 183)), Some(ElfMachine::Aarch64));
        assert_eq!(
            elf_machine(&header(1, 1, 40)),
            Some(ElfMachine::Other { class: 1, machine: 40 })
        );
        assert!(ElfMachine::I386.is_x86() && !ElfMachine::Aarch64.is_x86());
    }

    #[test]
    fn non_elf_and_big_endian_are_rejected() {
        assert_eq!(elf_machine(b"#!/bin/sh\nexec steam\n"), None);
        assert_eq!(elf_machine(&header(2, 2, 62)), None);
        assert_eq!(elf_machine(&header(2, 1, 62)[..10]), None);
    }

    #[test]
    fn launch_prefixes_box64_and_sets_documented_env() {
        let launch = Box64Launch {
            program: vec![X86_BASH.into(), "/mnt/steam/steam.sh".into()],
            log: Box64Log::Minimal,
        };
        assert_eq!(launch.argv(), vec![BOX64_PATH, X86_BASH, "/mnt/steam/steam.sh"]);
        let env = launch.env();
        let keys: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, BOX64_ENV_KEYS);
        assert!(env.contains(&("BOX64_LOG".into(), "1".into())));
    }

    #[test]
    fn layout_check_names_the_first_missing_piece() {
        let root = std::env::temp_dir().join(format!("lunet-x86-layout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(check_layout(&root), Err(X86LayoutError::Box64));
        let put = |guest: &str, h: [u8; ELF_PROBE_LEN]| {
            let p = host_path(&root, guest);
            std::fs::create_dir_all(p.parent().expect("parent")).expect("dir");
            std::fs::write(p, h).expect("write");
        };
        put(BOX64_PATH, header(2, 1, 183));
        assert_eq!(check_layout(&root), Err(X86LayoutError::Bash));
        put(X86_BASH, header(2, 1, 62));
        put(&format!("{X86_64_LIB_DIR}/libc.so.6"), header(2, 1, 62));
        assert_eq!(check_layout(&root), Err(X86LayoutError::I386Libs));
        put(&format!("{I386_LIB_DIR}/libc.so.6"), header(1, 1, 3));
        assert_eq!(check_layout(&root), Ok(()));
        let _ = std::fs::remove_dir_all(&root);
    }
}
