use std::fs;
use std::path::{Path, PathBuf};

use crate::manifest::{Catalog, Slot};
use crate::session_tests::{full_store, install};
use crate::store::Store;
use crate::tests::manifest;

pub(crate) fn store_with_fex_rootfs_and_wine() -> (PathBuf, Store, Catalog) {
    let (root, store, mut catalog) = full_store();
    for (id, slot, payload) in [
        ("fexfs", Slot::FexRootfs, &b"fex rootfs"[..]),
        ("wine-a", Slot::Wine, b"wine a"),
        ("proton-b", Slot::Wine, b"proton b"),
    ] {
        let component = manifest(id, slot, payload, vec![], 0);
        install(&root, &store, &component, payload);
        catalog.components.push(component);
    }
    (root, store, catalog)
}

pub(crate) fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}
