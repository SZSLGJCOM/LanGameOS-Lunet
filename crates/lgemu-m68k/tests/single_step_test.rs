//! SingleStepTests MC68000 conformance harness
//! (<https://github.com/SingleStepTests/m68000>, generated with MAME's
//! microcoded 68000).
//!
//! Set `LGEMU_M68K_SINGLE_STEP_DIR` to a directory of decoded `*.json` files
//! (run the suite's `decode.py`). Without it the test is skipped, so a normal
//! workspace test run does not need the suite. Optionally set
//! `LGEMU_M68K_SINGLE_STEP_FILTER` to a file-name substring.
//!
//! Each case runs one `step_with_group_zero_delivery` and compares D0-D7,
//! A0-A6, USP, SSP, SR, PC and every final RAM byte. Cases whose bus log
//! contains an address-error cycle (`re`/`we`) are reported separately: this
//! core keeps its own Group-0 frame model (special status word layout and
//! stacked PC), which does not reproduce the MC68000 frame contents. Cycle
//! counts are reported, not gated. The test fails when any case without an
//! address error mismatches.

use lgemu_m68k::{Cpu68000Lite, M68kBus};
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
struct Case {
    name: String,
    initial: State,
    #[serde(rename = "final")]
    expected: State,
    transactions: Vec<Vec<serde_json::Value>>,
    length: u32,
}

#[derive(Deserialize)]
struct State {
    d0: u32,
    d1: u32,
    d2: u32,
    d3: u32,
    d4: u32,
    d5: u32,
    d6: u32,
    d7: u32,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
    usp: u32,
    ssp: u32,
    sr: u16,
    /// MAME's next-prefetch address: four bytes past the next opcode.
    pc: u32,
    ram: Vec<(u32, u8)>,
}

impl State {
    fn data(&self) -> [u32; 8] {
        [
            self.d0, self.d1, self.d2, self.d3, self.d4, self.d5, self.d6, self.d7,
        ]
    }

    fn address(&self) -> [u32; 7] {
        [
            self.a0, self.a1, self.a2, self.a3, self.a4, self.a5, self.a6,
        ]
    }
}

/// Sparse 24-bit bus: the MC68000 drives address lines A1-A23 only.
#[derive(Default)]
struct SparseBus {
    bytes: HashMap<u32, u8>,
    halted: bool,
}

impl SparseBus {
    fn byte(&self, address: u32) -> u8 {
        self.bytes
            .get(&(address & 0x00ff_ffff))
            .copied()
            .unwrap_or(0)
    }

    fn set_byte(&mut self, address: u32, value: u8) {
        self.bytes.insert(address & 0x00ff_ffff, value);
    }
}

impl M68kBus for SparseBus {
    fn read8(&self, address: u32) -> Result<u8, String> {
        Ok(self.byte(address))
    }

    fn read16(&self, address: u32) -> Result<u16, String> {
        Ok(u16::from_be_bytes([
            self.byte(address),
            self.byte(address.wrapping_add(1)),
        ]))
    }

    fn read32(&self, address: u32) -> Result<u32, String> {
        let high = u32::from(self.read16(address)?);
        let low = u32::from(self.read16(address.wrapping_add(2))?);
        Ok(high << 16 | low)
    }

    fn write8(&mut self, address: u32, value: u8) -> Result<(), String> {
        self.set_byte(address, value);
        Ok(())
    }

    fn write16(&mut self, address: u32, value: u16) -> Result<(), String> {
        let [high, low] = value.to_be_bytes();
        self.set_byte(address, high);
        self.set_byte(address.wrapping_add(1), low);
        Ok(())
    }

    fn write32(&mut self, address: u32, value: u32) -> Result<(), String> {
        self.write16(address, (value >> 16) as u16)?;
        self.write16(address.wrapping_add(2), value as u16)
    }

    fn halt_requested(&self) -> bool {
        self.halted
    }

    fn set_halt_requested(&mut self, halted: bool) {
        self.halted = halted;
    }

    fn raise_irq_pending(&mut self, _level: u8) {}
}

#[derive(Default)]
struct FileResult {
    cases: usize,
    passed: usize,
    address_error_cases: usize,
    address_error_passed: usize,
    cycles_matched: usize,
    first_failures: Vec<String>,
}

impl FileResult {
    fn failures_without_address_error(&self) -> usize {
        (self.cases - self.address_error_cases) - (self.passed - self.address_error_passed)
    }
}

/// Runs one case and returns the mismatch list plus the reported cycles.
fn run_case(case: &Case) -> (Vec<String>, Option<u8>) {
    let initial = &case.initial;
    let mut bus = SparseBus::default();
    for &(address, value) in &initial.ram {
        bus.set_byte(address, value);
    }
    let mut cpu = Cpu68000Lite::new(initial.pc.wrapping_sub(4));
    cpu.d = initial.data();
    cpu.a[..7].copy_from_slice(&initial.address());
    // Restore SR without a bank swap, then place both stack pointers.
    cpu.sr = initial.sr;
    cpu.set_user_stack_pointer(initial.usp);
    cpu.set_supervisor_stack_pointer(initial.ssp);

    let step = cpu.step_with_group_zero_delivery(&mut bus);
    let mut mismatches = Vec::new();
    let cycles = match step {
        Ok(cycles) => Some(cycles),
        Err(error) => {
            mismatches.push(format!("step error: {error}"));
            None
        }
    };

    let expected = &case.expected;
    let mut check = |label: &str, actual: u32, wanted: u32| {
        if actual != wanted {
            mismatches.push(format!("{label}: got {actual:#010x}, want {wanted:#010x}"));
        }
    };
    for (index, (&actual, wanted)) in cpu.d.iter().zip(expected.data()).enumerate() {
        check(&format!("d{index}"), actual, wanted);
    }
    for (index, (&actual, wanted)) in cpu.a.iter().zip(expected.address()).enumerate() {
        check(&format!("a{index}"), actual, wanted);
    }
    check("usp", cpu.user_stack_pointer(), expected.usp);
    check("ssp", cpu.supervisor_stack_pointer(), expected.ssp);
    check("sr", u32::from(cpu.sr), u32::from(expected.sr));
    // MAME reports the next prefetch address, four bytes past the next
    // opcode. A STOPped processor has not refilled its prefetch queue, so
    // there the reported address is the next opcode itself.
    let stopped = bus.halt_requested();
    let expected_pc = if stopped {
        expected.pc
    } else {
        expected.pc.wrapping_sub(4)
    };
    check("pc", cpu.pc, expected_pc);
    for &(address, wanted) in &expected.ram {
        let actual = bus.byte(address);
        if actual != wanted {
            mismatches.push(format!(
                "ram[{address:#08x}]: got {actual:#04x}, want {wanted:#04x}"
            ));
        }
    }
    (mismatches, cycles)
}

fn has_address_error(case: &Case) -> bool {
    case.transactions.iter().any(|transaction| {
        matches!(
            transaction.first().and_then(serde_json::Value::as_str),
            Some("re" | "we")
        )
    })
}

fn run_file(path: &Path) -> FileResult {
    let text =
        fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let cases: Vec<Case> =
        serde_json::from_str(&text).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let mut result = FileResult::default();
    for case in &cases {
        let address_error = has_address_error(case);
        let (mismatches, cycles) = run_case(case);
        result.cases += 1;
        result.address_error_cases += usize::from(address_error);
        if mismatches.is_empty() {
            result.passed += 1;
            result.address_error_passed += usize::from(address_error);
            if cycles.map(u32::from) == Some(case.length) {
                result.cycles_matched += 1;
            }
        } else if !address_error && result.first_failures.len() < 3 {
            result
                .first_failures
                .push(format!("{}: {}", case.name, mismatches.join("; ")));
        }
    }
    result
}

fn suite_files(directory: &Path, filter: Option<&str>) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(directory)
        .unwrap_or_else(|error| panic!("{}: {error}", directory.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .filter(|path| {
            filter.is_none_or(|filter| path.file_name().unwrap().to_string_lossy().contains(filter))
        })
        .collect();
    files.sort();
    files
}

#[test]
fn single_step_tests_match_the_mc68000() {
    let Some(directory) = std::env::var_os("LGEMU_M68K_SINGLE_STEP_DIR") else {
        eprintln!(
            "skipping SingleStepTests: set LGEMU_M68K_SINGLE_STEP_DIR to a directory of decoded \
             m68000 *.json files"
        );
        return;
    };
    let filter = std::env::var("LGEMU_M68K_SINGLE_STEP_FILTER").ok();
    let files = suite_files(Path::new(&directory), filter.as_deref());
    assert!(
        !files.is_empty(),
        "no *.json files in {}",
        Path::new(&directory).display()
    );

    let mut totals = FileResult::default();
    let mut failing_files = Vec::new();
    println!(
        "{:<22} {:>6} {:>6} {:>9} {:>9} {:>7} {:>7}",
        "file", "cases", "pass", "addr-err", "ae-pass", "non-ae", "cycles"
    );
    for path in &files {
        let result = run_file(path);
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        println!(
            "{:<22} {:>6} {:>6} {:>9} {:>9} {:>7} {:>7}",
            name,
            result.cases,
            result.passed,
            result.address_error_cases,
            result.address_error_passed,
            result.failures_without_address_error(),
            result.cycles_matched
        );
        for failure in &result.first_failures {
            println!("    {failure}");
        }
        if result.failures_without_address_error() > 0 {
            failing_files.push(name);
        }
        totals.cases += result.cases;
        totals.passed += result.passed;
        totals.address_error_cases += result.address_error_cases;
        totals.address_error_passed += result.address_error_passed;
        totals.cycles_matched += result.cycles_matched;
    }
    let plain_cases = totals.cases - totals.address_error_cases;
    let plain_passed = totals.passed - totals.address_error_passed;
    println!(
        "TOTAL: {}/{} cases; without address error {plain_passed}/{plain_cases}; with address \
         error {}/{}; cycle counts matched on {}/{} passing cases",
        totals.passed,
        totals.cases,
        totals.address_error_passed,
        totals.address_error_cases,
        totals.cycles_matched,
        totals.passed
    );
    assert!(
        failing_files.is_empty(),
        "cases without an address error failed in: {failing_files:?}"
    );
}
