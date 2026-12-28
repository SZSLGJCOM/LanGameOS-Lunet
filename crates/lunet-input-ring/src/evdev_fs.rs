//! Host-side fake device tree that PRoot binds into the guest.
//!
//! Layout under `root` (host path, e.g. `filesDir/guest/run/evdev-fs`):
//!
//! | host | guest |
//! |---|---|
//! | `dev-input/event<64+N>` (empty regular file) | `/dev/input` |
//! | `sys-class-input/{input,event}<64+N>` (symlinks) | `/sys/class/input` |
//! | `sys-devices-input/input<64+N>/...` | `/sys/devices/virtual/input` |
//! | `run-udev/{control,data/c13:<64+N>}` | `/run/udev` |
//! | `run-host/container-manager` | `/run/host` |
//!
//! Symlink targets are guest paths; PRoot resolves them inside the guest view. The node in
//! `dev-input` is created last on attach and removed first on detach, so an inotify watcher on
//! `/dev/input` only sees a device whose sysfs and udev entries are complete.

use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use crate::evdev_model::{
    BUS_VIRTUAL, DEVICE_VERSION, INPUT_MAJOR, MAX_SLOTS, abs_bits, device_name, ev_bits,
    event_minor, key_bits, sysfs_bitmap,
};

/// (host subdirectory, guest mount point) pairs for the PRoot command line.
pub const BINDS: [(&str, &str); 5] = [
    ("dev-input", "/dev/input"),
    ("sys-class-input", "/sys/class/input"),
    ("sys-devices-input", "/sys/devices/virtual/input"),
    ("run-udev", "/run/udev"),
    ("run-host", "/run/host"),
];

const CLASS: &str = "/sys/class/input";
const DEVICES: &str = "/sys/devices/virtual/input";

/// Recreate the empty tree (no devices) and the container marker.
pub fn prepare(root: &Path) -> io::Result<()> {
    match fs::remove_dir_all(root) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    for (dir, _) in BINDS {
        fs::create_dir_all(root.join(dir))?;
    }
    fs::create_dir_all(root.join("run-udev/data"))?;
    fs::write(root.join("run-udev/control"), b"")?;
    fs::write(root.join("run-host/container-manager"), b"lunet\n")?;
    Ok(())
}

fn input_name(slot: u8) -> String {
    format!("input{}", event_minor(slot))
}

fn event_name(slot: u8) -> String {
    format!("event{}", event_minor(slot))
}

fn udev_data(root: &Path, slot: u8) -> PathBuf {
    root.join(format!(
        "run-udev/data/c{INPUT_MAJOR}:{}",
        event_minor(slot)
    ))
}

/// Publish one slot: sysfs, udev data, then the `/dev/input` node.
pub fn attach(root: &Path, slot: u8, vendor: u16, product: u16) -> io::Result<()> {
    if usize::from(slot) >= MAX_SLOTS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "slot out of range",
        ));
    }
    detach(root, slot)?;
    let input = input_name(slot);
    let event = event_name(slot);
    let minor = event_minor(slot);
    let name = device_name(slot);
    let dev = root.join("sys-devices-input").join(&input);
    let ev = sysfs_bitmap(&ev_bits());
    let key = sysfs_bitmap(&key_bits());
    let abs = sysfs_bitmap(&abs_bits());

    fs::create_dir_all(dev.join("id"))?;
    fs::create_dir_all(dev.join("capabilities"))?;
    fs::create_dir_all(dev.join(&event))?;
    let write = |rel: &str, text: String| fs::write(dev.join(rel), text);
    write("name", format!("{name}\n"))?;
    write("phys", format!("lunet/{input}\n"))?;
    write("uniq", "\n".into())?;
    write("properties", "0\n".into())?;
    write("id/bustype", format!("{BUS_VIRTUAL:04x}\n"))?;
    write("id/vendor", format!("{vendor:04x}\n"))?;
    write("id/product", format!("{product:04x}\n"))?;
    write("id/version", format!("{DEVICE_VERSION:04x}\n"))?;
    for (cap, text) in [
        ("ev", ev.clone()),
        ("key", key.clone()),
        ("abs", abs.clone()),
        ("rel", "0".into()),
        ("msc", "0".into()),
        ("sw", "0".into()),
        ("led", "0".into()),
        ("snd", "0".into()),
        ("ff", "0".into()),
    ] {
        write(&format!("capabilities/{cap}"), format!("{text}\n"))?;
    }
    write(
        "uevent",
        format!(
            "PRODUCT={BUS_VIRTUAL:x}/{vendor:x}/{product:x}/{DEVICE_VERSION:x}\nNAME=\"{name}\"\n\
             PHYS=\"lunet/{input}\"\nPROP=0\nEV={ev}\nKEY={key}\nABS={abs}\n"
        ),
    )?;
    symlink(CLASS, dev.join("subsystem"))?;
    write(&format!("{event}/dev"), format!("{INPUT_MAJOR}:{minor}\n"))?;
    write(
        &format!("{event}/uevent"),
        format!("MAJOR={INPUT_MAJOR}\nMINOR={minor}\nDEVNAME=input/{event}\n"),
    )?;
    symlink(CLASS, dev.join(&event).join("subsystem"))?;
    symlink(
        format!("{DEVICES}/{input}"),
        dev.join(&event).join("device"),
    )?;

    let class = root.join("sys-class-input");
    symlink(format!("{DEVICES}/{input}"), class.join(&input))?;
    symlink(format!("{DEVICES}/{input}/{event}"), class.join(&event))?;

    fs::write(
        udev_data(root, slot),
        "I:1\nE:ID_INPUT=1\nE:ID_INPUT_JOYSTICK=1\nE:ID_SERIAL=noserial\n",
    )?;
    fs::write(root.join("dev-input").join(&event), b"")
}

/// Remove one slot: the `/dev/input` node first, then udev data and sysfs. Absent entries are
/// not an error.
pub fn detach(root: &Path, slot: u8) -> io::Result<()> {
    let input = input_name(slot);
    let event = event_name(slot);
    for path in [
        root.join("dev-input").join(&event),
        udev_data(root, slot),
        root.join("sys-class-input").join(&event),
        root.join("sys-class-input").join(&input),
    ] {
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    match fs::remove_dir_all(root.join("sys-devices-input").join(&input)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("lunet-evdev-fs-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn attach_publishes_node_sysfs_and_udev_then_detach_removes_them() {
        let root = scratch("cycle");
        prepare(&root).expect("prepare");
        assert_eq!(
            fs::read_to_string(root.join("run-host/container-manager")).expect("marker"),
            "lunet\n"
        );
        attach(&root, 1, 0x045e, 0x028e).expect("attach");
        assert!(root.join("dev-input/event65").is_file());
        let dev = root.join("sys-devices-input/input65");
        assert_eq!(
            fs::read_to_string(dev.join("event65/dev")).expect("dev"),
            "13:65\n"
        );
        assert_eq!(
            fs::read_to_string(dev.join("id/vendor")).expect("vendor"),
            "045e\n"
        );
        assert_eq!(
            fs::read_to_string(dev.join("capabilities/ev")).expect("ev"),
            "b\n"
        );
        assert_eq!(
            fs::read_to_string(dev.join("capabilities/abs")).expect("abs"),
            "3003f\n"
        );
        assert_eq!(
            fs::read_link(root.join("sys-class-input/event65")).expect("link"),
            PathBuf::from("/sys/devices/virtual/input/input65/event65")
        );
        assert!(udev_data(&root, 1).is_file());
        detach(&root, 1).expect("detach");
        assert!(!root.join("dev-input/event65").exists());
        assert!(!dev.exists());
        assert!(fs::symlink_metadata(root.join("sys-class-input/event65")).is_err());
        detach(&root, 1).expect("idempotent");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn key_capabilities_match_xpad() {
        // BTN_A..BTN_THUMBR without 0x132/0x135/0x138/0x139: word 4 (codes 256..319).
        assert_eq!(sysfs_bitmap(&key_bits()), "7cdb000000000000 0 0 0 0");
    }
}
