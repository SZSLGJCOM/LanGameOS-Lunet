//! Ignored smoke test over local CPS-3 CHDs (CPS3_CHD_DIR = arcade inbox root).
use lgemu_cps3::scsi_cd::{CPS3_CD_SECTOR_BYTES, Cps3CdImage, Cps3ChdCdImage};

#[test]
#[ignore = "needs local CHDs"]
fn cps3_chd_images_expose_iso9660_sectors() {
    let root = std::env::var("CPS3_CHD_DIR").expect("CPS3_CHD_DIR");
    for rel in [
        "sfiii/cap-sf3-3.chd",
        "sfiii2/cap-3ga000.chd",
        "sfiii3/cap-33s-1.chd",
        "sfiii3/cap-33s-2.chd",
    ] {
        let path = std::path::Path::new(&root).join(rel);
        let started = std::time::Instant::now();
        let mut image = Cps3ChdCdImage::open(&path).expect("open");
        let mut sector = [0_u8; CPS3_CD_SECTOR_BYTES];
        image.read_sector(16, &mut sector).expect("pvd");
        assert_eq!(&sector[1..6], b"CD001");
        let volume = String::from_utf8_lossy(&sector[40..72]).trim().to_string();
        let blocks = u32::from_le_bytes(sector[80..84].try_into().unwrap());
        let last = image.sector_count() - 1;
        image.read_sector(last, &mut sector).expect("last");
        println!(
            "{rel}: frames={} data_offset={} volume='{volume}' iso_blocks={blocks} open_ms={}",
            image.sector_count(),
            image.data_offset(),
            started.elapsed().as_millis()
        );
    }
}
