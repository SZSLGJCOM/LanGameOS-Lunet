use super::*;
use crate::compositor::{PresentCaps, PresentPath, select_present_path};

#[test]
fn drm_channels_match_the_shader_and_surface_replay_codes() {
    for (fourcc, code, rgba) in [
        (FOURCC_AB24, 0, [1, 2, 3, 4]),
        (FOURCC_AR24, 1, [3, 2, 1, 4]),
        (FOURCC_XB24, 2, [1, 2, 3, 255]),
        (FOURCC_XR24, 3, [3, 2, 1, 255]),
    ] {
        let swizzle = PixelSwizzle::from_fourcc(fourcc).expect("32-bit format");
        assert_eq!(swizzle as u8, code);
        assert_eq!(swizzle.to_rgba([1, 2, 3, 4]), rgba);
    }
    assert_eq!(PixelSwizzle::from_fourcc(0), None);
}

#[test]
fn pack_rows_reuses_storage_across_padded_and_tight_frames() {
    let spare = vec![0xff; 24];
    let ptr = spare.as_ptr();
    let padded = [1, 2, 3, 4, 0xee, 0xee, 5, 6, 7, 8];
    let packed = pack_pixel_rows(&padded, 1, 2, 6, false, spare).expect("no final padding");
    assert_eq!(packed.as_ptr(), ptr);
    assert_eq!(packed, [1, 2, 3, 4, 5, 6, 7, 8]);
    let flipped = pack_pixel_rows(&padded, 1, 2, 6, true, packed).expect("inverted rows");
    assert_eq!(flipped.as_ptr(), ptr);
    assert_eq!(flipped, [5, 6, 7, 8, 1, 2, 3, 4]);
    let tight = pack_pixel_rows(&[11; 20], 2, 2, 8, false, flipped).expect("extra data ignored");
    assert_eq!(tight.as_ptr(), ptr);
    assert_eq!(tight, [11; 16]);
}

#[test]
fn pack_rows_rejects_invalid_geometry_before_allocating() {
    for (width, height, stride) in [
        (0, 1, 0),
        (1, 0, 4),
        (1, 2, 3),
        (1, 2, 5),
        (usize::MAX, 1, 4),
        (1, 2, usize::MAX),
        (1, usize::MAX, 4),
    ] {
        assert!(pack_pixel_rows(&[0; 8], width, height, stride, false, Vec::new()).is_none());
    }
}

#[test]
fn shm_upload_and_dmabuf_map_are_not_zero_copy() {
    assert_eq!(
        transfer_from_why("cpu", FrameSource::Shm),
        PresentTransfer::ShmCpuUpload
    );
    assert_eq!(
        transfer_from_why("cpu", FrameSource::Dmabuf),
        PresentTransfer::DmabufCpuMapCopy
    );
    assert!(!is_zero_copy(PresentTransfer::ShmCpuUpload));
    assert!(!is_zero_copy(PresentTransfer::DmabufCpuMapCopy));
}

#[test]
fn import_blit_why_tags_are_gpu_copy_not_zero_copy() {
    for why in [
        "dmabuf-egl",
        "dmabuf-vk",
        "ahb-alloc-gpu",
        "ahb-import-cfh",
        "ahb-vk",
        "ahb-pool-share-fd",
    ] {
        let t = transfer_from_why(why, FrameSource::Dmabuf);
        assert_eq!(t, PresentTransfer::GpuBlitImport, "{why}");
        assert!(!is_zero_copy(t), "{why}");
    }
}

#[test]
fn unknown_why_never_invents_shared_no_copy() {
    assert_eq!(
        transfer_from_why("mystery", FrameSource::Dmabuf),
        PresentTransfer::DmabufCpuMapCopy
    );
    assert!(!admit_shared_no_copy(false, true));
    assert!(admit_shared_no_copy(true, true));
}

#[test]
fn historical_import_path_is_gpu_blit_not_zero_copy() {
    let full = PresentCaps {
        dmabuf_export: true,
        ahb_import: true,
        format_compatible: true,
    };
    assert_eq!(select_present_path(&full), PresentPath::GpuImportBlit);
    assert!(!is_zero_copy(PresentTransfer::GpuBlitImport));
}

#[test]
fn import_contract_rejects_bad_stride_and_unknown_fourcc() {
    let mut c = ImportContract {
        width: 2322,
        height: 1038,
        fourcc: FOURCC_AR24,
        stride_bytes: 2322 * 4,
        modifier: DRM_FORMAT_MOD_LINEAR,
        explicit_in_fence: false,
    };
    assert_eq!(
        admit_gpu_blit_import(&c, false),
        Ok(PresentTransfer::GpuBlitImport)
    );
    c.stride_bytes = 16;
    assert_eq!(
        admit_gpu_blit_import(&c, false),
        Err(ImportReject::StrideTooSmall)
    );
    c.stride_bytes = 2322 * 4;
    c.fourcc = 0;
    assert_eq!(
        admit_gpu_blit_import(&c, false),
        Err(ImportReject::UnknownFourcc)
    );
    c.fourcc = FOURCC_AB24;
    c.width = u32::MAX / 4 + 1;
    c.stride_bytes = u32::MAX;
    assert_eq!(validate_import_contract(&c), Err(ImportReject::StrideTooSmall));
}

#[test]
fn non_linear_modifier_needs_an_explicit_gpu_import_claim() {
    let c = ImportContract {
        width: 64,
        height: 64,
        fourcc: FOURCC_AR24,
        stride_bytes: 256,
        modifier: 0x0100_0000_0000_0001,
        explicit_in_fence: true,
    };
    assert_eq!(
        admit_gpu_blit_import(&c, false),
        Err(ImportReject::ModifierUnsupportedForPath)
    );
    assert_eq!(
        admit_gpu_blit_import(&c, true),
        Ok(PresentTransfer::GpuBlitImport)
    );
    assert!(!is_zero_copy(PresentTransfer::GpuBlitImport));
}

#[test]
fn cpu_fallback_is_always_a_copy() {
    assert!(!is_zero_copy(fallback_cpu(FrameSource::Shm)));
    assert!(!is_zero_copy(fallback_cpu(FrameSource::Dmabuf)));
}

#[test]
fn route_falls_back_when_contract_or_caps_fail() {
    let full = PresentCaps {
        dmabuf_export: true,
        ahb_import: true,
        format_compatible: true,
    };
    let ok = ImportContract {
        width: 64,
        height: 64,
        fourcc: FOURCC_AR24,
        stride_bytes: 256,
        modifier: DRM_FORMAT_MOD_LINEAR,
        explicit_in_fence: false,
    };
    let routed = route_present(&full, "dmabuf-egl", FrameSource::Dmabuf, &ok, false);
    assert_eq!(routed.path, PresentPath::GpuImportBlit);
    assert_eq!(routed.transfer, PresentTransfer::GpuBlitImport);
    assert!(!routed.used_cpu_fallback);
    assert!(!is_zero_copy(routed.transfer));

    let mut bad = ok;
    bad.stride_bytes = 8;
    let fb = route_present(&full, "dmabuf-egl", FrameSource::Dmabuf, &bad, false);
    assert_eq!(fb.path, PresentPath::CpuReadback);
    assert_eq!(fb.transfer, PresentTransfer::DmabufCpuMapCopy);
    assert!(fb.used_cpu_fallback);

    let no_import = PresentCaps {
        ahb_import: false,
        ..full
    };
    let fb2 = route_present(&no_import, "dmabuf-egl", FrameSource::Dmabuf, &ok, false);
    assert!(fb2.used_cpu_fallback);
    assert_eq!(fb2.transfer, PresentTransfer::DmabufCpuMapCopy);
}

#[test]
fn borrowed_fd_is_never_closed_by_presenter() {
    let borrowed = FdLease {
        ownership: FdOwnership::BorrowedMustNotClose,
        in_fence_attached: true,
    };
    assert!(!presenter_must_close(borrowed, true));
    assert!(!presenter_must_close(borrowed, false));
    let owned = FdLease {
        ownership: FdOwnership::OwnedMustCloseAfterSignal,
        in_fence_attached: true,
    };
    assert!(!presenter_must_close(owned, true));
    assert!(presenter_must_close(owned, false));
    let duped = FdLease {
        ownership: FdOwnership::DupedIndependent,
        in_fence_attached: false,
    };
    assert!(!presenter_must_close(duped, true));
    assert!(presenter_must_close(duped, false));
}

#[test]
fn ahb_alloc_cpu_still_attempts_presenter_when_contract_is_legal() {
    let full = PresentCaps {
        dmabuf_export: true,
        ahb_import: true,
        format_compatible: true,
    };
    let ok = ImportContract {
        width: 64,
        height: 64,
        fourcc: FOURCC_AR24,
        stride_bytes: 256,
        modifier: DRM_FORMAT_MOD_LINEAR,
        explicit_in_fence: false,
    };
    let routed = route_present(&full, "ahb-alloc-cpu", FrameSource::Dmabuf, &ok, false);
    assert!(!routed.used_cpu_fallback);
    assert_eq!(routed.transfer, PresentTransfer::DmabufCpuMapCopy);
    assert!(!is_zero_copy(routed.transfer));
}

#[test]
fn resize_to_empty_and_unknown_fourcc_reject_the_presenter() {
    let full = PresentCaps {
        dmabuf_export: true,
        ahb_import: true,
        format_compatible: true,
    };
    let empty = ImportContract {
        width: 0,
        height: 64,
        fourcc: FOURCC_AR24,
        stride_bytes: 256,
        modifier: DRM_FORMAT_MOD_LINEAR,
        explicit_in_fence: false,
    };
    let fb = route_present(&full, "dmabuf-egl", FrameSource::Dmabuf, &empty, false);
    assert!(fb.used_cpu_fallback);
    assert_eq!(fb.path, PresentPath::CpuReadback);

    let bad_fmt = ImportContract {
        width: 64,
        height: 64,
        fourcc: 0,
        stride_bytes: 256,
        modifier: DRM_FORMAT_MOD_LINEAR,
        explicit_in_fence: false,
    };
    let fb2 = route_present(&full, "dmabuf-egl", FrameSource::Dmabuf, &bad_fmt, false);
    assert!(fb2.used_cpu_fallback);
    assert_eq!(fb2.transfer, PresentTransfer::DmabufCpuMapCopy);
}

#[test]
fn host_known_pixel_test_is_not_dmabuf_copy_or_zero_copy() {
    let t = transfer_from_why("ahb-direct-host-test", FrameSource::Dmabuf);
    assert_eq!(t, PresentTransfer::HostKnownPixelTest);
    assert!(!is_zero_copy(t));
    let t = transfer_from_why("ahb-direct-host-test", FrameSource::Shm);
    assert_eq!(t, PresentTransfer::HostKnownPixelTest);
}


fn scanout_ok() -> SharedNoCopyAdmit {
    SharedNoCopyAdmit {
        import_flag: true,
        contract_ok: true,
        create_from_handle_ok: true,
        composer_overlay_usage: true,
        scanout_api: true,
        fence_sync: true,
    }
}

fn linear_contract() -> ImportContract {
    ImportContract {
        width: 2322,
        height: 1038,
        fourcc: FOURCC_XR24,
        stride_bytes: 2322 * 4,
        modifier: DRM_FORMAT_MOD_LINEAR,
        explicit_in_fence: false,
    }
}

#[test]
fn linear_modifier0_vk_import_is_blit_not_scanout() {
    // Root cause of the 2026-11-10 vkcube GpuBlitImport path:
    // LINEAR tiling + DMA_BUF_EXT is not importable; modifier-explicit 0 is a blit source only.
    assert!(!vk_import_kind_is_scanout(
        VkDmaBufImportKind::LinearTilingExternal
    ));
    assert!(!vk_import_kind_allows_blit(
        VkDmaBufImportKind::LinearTilingExternal,
        false
    ));
    assert!(!vk_import_kind_is_scanout(
        VkDmaBufImportKind::DrmModifierExplicitLinear
    ));
    assert!(vk_import_kind_allows_blit(
        VkDmaBufImportKind::DrmModifierExplicitLinear,
        true
    ));
    assert!(!vk_import_kind_allows_blit(
        VkDmaBufImportKind::DrmModifierExplicitLinear,
        false
    ));
}

#[test]
fn bare_fd_homemade_handle_is_not_the_vendor_shape() {
    assert!(!bare_fd_handle_is_vendor_complete(1, 0));
    assert!(bare_fd_handle_is_vendor_complete(3, 74));
}

#[test]
fn shared_no_copy_is_gated_and_requires_cfh_overlay_scanout_and_fence() {
    assert!(admit_shared_no_copy_scanout(scanout_ok()));
    let mut a = scanout_ok();
    a.import_flag = false;
    assert!(!admit_shared_no_copy_scanout(a));
    a = scanout_ok();
    a.create_from_handle_ok = false;
    assert!(!admit_shared_no_copy_scanout(a));
    a = scanout_ok();
    a.composer_overlay_usage = false;
    assert!(!admit_shared_no_copy_scanout(a));
    a = scanout_ok();
    a.scanout_api = false;
    assert!(!admit_shared_no_copy_scanout(a));
    a = scanout_ok();
    a.fence_sync = false;
    assert!(!admit_shared_no_copy_scanout(a));
    a = scanout_ok();
    a.contract_ok = false;
    assert!(!admit_shared_no_copy_scanout(a));
}

#[test]
fn acquire_fence_prefers_sync_file_but_implicit_is_enough() {
    assert_eq!(
        choose_acquire_fence(false, false),
        AcquireFencePolicy::ImplicitDmaBuf
    );
    assert_eq!(
        choose_acquire_fence(true, false),
        AcquireFencePolicy::ExplicitSyncFile
    );
    assert_eq!(
        choose_acquire_fence(false, true),
        AcquireFencePolicy::ExplicitSyncFile
    );
    assert!(fence_sync_ready(AcquireFencePolicy::ImplicitDmaBuf));
    assert!(fence_sync_ready(AcquireFencePolicy::ExplicitSyncFile));
}

#[test]
fn route_prefers_shared_no_copy_then_falls_back_to_gpu_blit() {
    let full = PresentCaps {
        dmabuf_export: true,
        ahb_import: true,
        format_compatible: true,
    };
    let c = linear_contract();
    let zero = route_guest_dmabuf(
        &full,
        "ahb-dmabuf-scanout",
        FrameSource::Dmabuf,
        &c,
        true,
        Some(scanout_ok()),
    );
    assert_eq!(zero.path, PresentPath::SharedNoCopy);
    assert_eq!(zero.transfer, PresentTransfer::SharedNoCopy);
    assert!(is_zero_copy(zero.transfer));
    assert!(!zero.used_cpu_fallback);

    let mut failed_cfh = scanout_ok();
    failed_cfh.create_from_handle_ok = false;
    let blit = route_guest_dmabuf(
        &full,
        "dmabuf-vk",
        FrameSource::Dmabuf,
        &c,
        true,
        Some(failed_cfh),
    );
    assert_eq!(blit.path, PresentPath::GpuImportBlit);
    assert_eq!(blit.transfer, PresentTransfer::GpuBlitImport);
    assert!(!is_zero_copy(blit.transfer));
    assert!(!blit.used_cpu_fallback);
}

#[test]
fn transfer_from_why_scanout_tag_is_shared_no_copy() {
    assert_eq!(
        transfer_from_why("ahb-dmabuf-scanout", FrameSource::Dmabuf),
        PresentTransfer::SharedNoCopy
    );
    assert_eq!(
        transfer_from_why("ahb-import-cfh", FrameSource::Dmabuf),
        PresentTransfer::GpuBlitImport
    );
    assert_eq!(
        transfer_from_why("ahb-host-export-scanout", FrameSource::Dmabuf),
        PresentTransfer::SharedNoCopy
    );
    assert!(is_zero_copy(transfer_from_why(
        "ahb-host-export-scanout",
        FrameSource::Dmabuf
    )));
}

#[test]
fn shared_no_copy_sticky_logs_once_and_does_not_retry() {
    let mut s = SharedNoCopySticky::new();
    assert!(s.should_try());
    assert!(!s.failed());
    assert!(s.record_failure("createFromHandle scanout failed: BadBuffer { rc: 2 }"));
    assert_eq!(
        s.reason(),
        Some("createFromHandle scanout failed: BadBuffer { rc: 2 }")
    );
    assert!(!s.should_try());
    assert!(s.failed());
    // Subsequent frames: no retry, no second log.
    assert!(!s.record_failure("createFromHandle scanout failed: BadBuffer { rc: 2 }"));
    assert!(!s.should_try());
    let mut logs = 0u32;
    for _ in 0..8 {
        if s.should_try() || s.record_failure("again") {
            logs += 1;
        }
    }
    assert_eq!(logs, 0);
}

#[test]
fn shared_no_copy_sticky_reset_only_on_shutdown() {
    let mut s = SharedNoCopySticky::new();
    assert!(s.record_failure("cfh"));
    // A later success path must not implicitly clear the sticky fail.
    assert!(!s.should_try());
    s.reset();
    assert!(s.should_try());
    assert!(!s.failed());
    assert!(s.reason().is_none());
    assert!(s.record_failure("cfh-again"));
}
