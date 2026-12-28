//! Android GPUs expose different combinations of readable counters, even on the same SoC.
use super::{
    Reading, is_gpu_devfreq_name, is_real_sys, parse_busy_percentage, parse_devfreq_load, parse_freq_mhz, parse_gpubusy,
};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

// Cache persistent failures per file. A denied cur_freq must never disable a readable load,
// and retrying blocked sysfs paths every second floods the device's audit log.
struct Node<T> {
    path: PathBuf,
    parse: fn(&str) -> Option<T>,
    blocked: OnceLock<ErrorKind>,
}

impl<T> Node<T> {
    fn new(path: PathBuf, parse: fn(&str) -> Option<T>) -> Self {
        Self {
            path,
            parse,
            blocked: OnceLock::new(),
        }
    }

    fn read(&self) -> Option<T> {
        if self.blocked.get().is_some() {
            return None;
        }
        match fs::read_to_string(&self.path) {
            Ok(text) => (self.parse)(&text),
            Err(error) => {
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::PermissionDenied) {
                    let _ = self.blocked.set(error.kind());
                }
                None
            }
        }
    }

    fn denied(&self) -> bool {
        self.blocked.get() == Some(&ErrorKind::PermissionDenied)
    }
}

// MediaTek GED exports loading/blocking/idle and OPP index/frequency as separate columns.
fn ged_load(text: &str) -> Option<u32> {
    let mut fields = text.split_whitespace();
    let load = parse_busy_percentage(fields.next()?)?;
    parse_busy_percentage(fields.next()?)?;
    parse_busy_percentage(fields.next()?)?;
    fields.next().is_none().then_some(load)
}

fn ged_clock(text: &str) -> Option<u32> {
    let mut fields = text.split_whitespace();
    fields.next()?.parse::<u32>().ok()?;
    let mhz = parse_freq_mhz(fields.next()?)?;
    fields.next().is_none().then_some(mhz)
}

struct Sources {
    kgsl: Node<u32>,
    busy: Node<(u64, u64)>,
    loads: Vec<Node<u32>>,
    clocks: Vec<Node<u32>>,
    listing_denied: bool,
}

impl Sources {
    fn discover(root: &Path) -> Self {
        let kgsl = root.join("class/kgsl/kgsl-3d0");
        let mut clocks = vec![
            Node::new(kgsl.join("clock_mhz"), parse_freq_mhz),
            Node::new(kgsl.join("gpuclk"), parse_freq_mhz),
        ];
        let mut loads = Vec::new();
        let base = root.join("class/devfreq");
        let mut listing_denied = false;
        let mut dirs = match fs::read_dir(&base) {
            Ok(entries) => entries
                .flatten()
                .filter(|e| e.file_name().to_str().is_some_and(is_gpu_devfreq_name))
                .map(|e| e.path())
                .collect::<Vec<_>>(),
            Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                // Android may forbid listing a directory while allowing specific children.
                listing_denied = true;
                vec![base.join("13000000.mali")]
            }
            Err(_) => Vec::new(),
        };
        dirs.sort();
        for dir in dirs {
            for file in ["load", "utilisation", "utilization", "gpu_utilization"] {
                loads.push(Node::new(dir.join(file), parse_devfreq_load));
            }
            clocks.push(Node::new(dir.join("cur_freq"), parse_freq_mhz));
        }
        let mali = root.join("class/misc/mali0/device");
        for file in ["utilisation", "utilization"] {
            loads.push(Node::new(mali.join(file), parse_busy_percentage));
        }
        clocks.push(Node::new(mali.join("clock"), parse_freq_mhz));
        let ged = root.join("kernel/ged/hal");
        loads.push(Node::new(ged.join("gpu_utilization"), ged_load));
        clocks.push(Node::new(ged.join("current_freqency"), ged_clock));
        Self {
            kgsl: Node::new(kgsl.join("gpu_busy_percentage"), parse_busy_percentage),
            busy: Node::new(kgsl.join("gpubusy"), parse_gpubusy),
            loads,
            clocks,
            listing_denied,
        }
    }

    fn load(&self) -> (Option<u32>, Option<(u64, u64)>) {
        let percent = self.kgsl.read();
        let counters = self.busy.read();
        if percent.is_some() || counters.is_some_and(|(_, total)| total > 0) {
            return (percent, counters);
        }
        (self.loads.iter().find_map(Node::read), counters)
    }

    fn clock(&self) -> Option<u32> {
        self.clocks.iter().find_map(Node::read)
    }

    fn enrich(&self, reading: &mut Reading) {
        reading.gpu_clock_mhz = self.clock();
        reading.gpu_clock_restricted =
            reading.gpu_clock_mhz.is_none() && (self.listing_denied || self.clocks.iter().any(Node::denied));
        reading.gpu_load_restricted = reading.gpu_percent.is_none()
            && (self.listing_denied || self.kgsl.denied() || self.busy.denied() || self.loads.iter().any(Node::denied));
    }
}

fn with_sources<T>(root: &Path, read: impl FnOnce(&Sources) -> T) -> T {
    static SYS: OnceLock<Sources> = OnceLock::new();
    if is_real_sys(root) {
        read(SYS.get_or_init(|| Sources::discover(root)))
    } else {
        read(&Sources::discover(root))
    }
}

pub fn gpu_nodes(sys_root: &Path) -> (Option<u32>, Option<(u64, u64)>) {
    with_sources(sys_root, Sources::load)
}

pub fn gpu_clock_mhz(sys_root: &Path) -> Option<u32> {
    with_sources(sys_root, Sources::clock)
}

pub(super) fn enrich(reading: &mut Reading, sys_root: &Path) {
    with_sources(sys_root, |sources| sources.enrich(reading));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::perf::Sample;

    #[test]
    fn restricted_counters_do_not_mask_readable_values_or_turn_missing_into_zero() {
        let root = crate::tests::scratch();
        let dir = root.join("class/devfreq/13000000.mali");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("load"), "0@850000000").unwrap();
        fs::write(dir.join("cur_freq"), "850000000").unwrap();
        let src = Sources::discover(&root);
        src.kgsl.blocked.set(ErrorKind::PermissionDenied).unwrap();
        let freq = src.clocks.iter().find(|n| n.path.ends_with("cur_freq")).unwrap();
        freq.blocked.set(ErrorKind::PermissionDenied).unwrap();
        let mut reading = Reading::from_gpu_sample(&Sample {
            gpu_percent: src.load().0,
            ..Sample::default()
        });
        src.enrich(&mut reading);
        assert_eq!(reading.gpu_clock_mhz, None);
        assert!(reading.gpu_clock_restricted);
        assert!(!reading.gpu_load_restricted);
        assert_eq!(reading.gpu_percent, Some(0.0));
        fs::write(dir.join("load"), "62").unwrap();
        assert_eq!(src.load().0, Some(62));

        let src = Sources::discover(&root);
        src.loads[0].blocked.set(ErrorKind::PermissionDenied).unwrap();
        assert_eq!(src.load(), (None, None));
        let mut reading = Reading::default();
        src.enrich(&mut reading);
        assert!(reading.gpu_load_restricted);
        assert!(!reading.gpu_clock_restricted);
        assert_eq!(reading.gpu_clock_mhz, Some(850));
        let json = serde_json::to_value(&reading).unwrap();
        assert_eq!(json["gpuLoadRestricted"], true);
        assert!(json["gpuPercent"].is_null());
    }
}
