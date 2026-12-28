use super::*;
use crate::frame_transfer::TransferTracker;
use lunet_pc_runtime::host_ahb_export::{
    AHB_FORMAT_R8G8B8A8_UNORM, DmaBufIdentity, ExportedHandleShape, HostAhbPool,
    usage_guest_render_scanout,
};
use lunet_pc_runtime::host_export_image::{
    HostExportImage, HostExportImageSpec, HostExportPlane, VK_FORMAT_R8G8B8A8_UNORM,
};
use lunet_pc_runtime::host_export_swapchain::Message;
use std::cell::Cell;

const CONFIG: Config = Config {
    extent: (1280, 720),
    hz: 60,
};
const COUNT: usize = 1 + SETTLE + INTERVALS;

// Drive exactly one stable window through the same submit/callback boundary
// used by host_ahb_pool and ASurfaceTransaction_setOnComplete.
fn window(controller: &mut Controller, pressure: bool, dt_us: u64) -> Route {
    let now = Instant::now();
    for i in 0..COUNT {
        let ticket = match controller.route(CONFIG, true, pressure, now) {
            Route::Direct(Some(s)) | Route::Worker(Work::Copy(s)) => s,
            _ => panic!("missing ticket"),
        };
        controller.latch(ticket, (i as u64 + 1) * dt_us * 1_000);
    }
    controller.route(CONFIG, true, pressure, now)
}

#[test]
fn only_direct_producers_under_pressure_and_missing_target_get_a_copy_trial() {
    let mut c = Controller::new();
    assert!(matches!(window(&mut c, true, 16_667), Route::Direct(_)));
    assert!(matches!(window(&mut c, false, 20_000), Route::Direct(_)));
    assert!(matches!(window(&mut c, true, 42_000), Route::Direct(_)));
    assert!(matches!(
        window(&mut c, true, 20_000),
        Route::Worker(Work::Copy(_))
    ));
}

#[test]
fn copy_has_to_win_and_gets_rechecked_under_load() {
    let mut c = Controller::new();
    window(&mut c, true, 20_000);
    window(&mut c, false, 16_667);
    assert!(matches!(c.phase, Phase::Copy(_)));
    assert!(matches!(window(&mut c, false, 28_000), Route::Direct(_)));
    window(&mut c, true, 20_000);
    window(&mut c, false, 19_500);
    assert!(matches!(c.phase, Phase::Direct));
    for _ in 0..HOLD_WINDOWS {
        assert!(matches!(window(&mut c, true, 20_000), Route::Direct(_)));
    }
    window(&mut c, true, 20_000);
    window(&mut c, false, 16_667);
    for _ in 0..HOLD_WINDOWS {
        window(&mut c, true, 16_667);
    }
    assert!(matches!(c.phase, Phase::Direct));
}

#[test]
fn a_faster_mean_does_not_buy_a_worse_tail() {
    let direct = Score {
        mean_us: 20_000,
        p95_us: 25_000,
    };
    assert!(
        !Score {
            mean_us: 16_667,
            p95_us: 33_333
        }
        .improved_on(direct)
    );
    assert!(
        Score {
            mean_us: 20_000,
            p95_us: 21_000
        }
        .improved_on(direct)
    );
}

#[test]
fn pause_resize_cap_missing_latches_and_late_callbacks_cannot_keep_copying() {
    let mut c = Controller::new();
    let Route::Worker(Work::Copy(old)) = window(&mut c, true, 20_000) else {
        panic!()
    };
    let later = Instant::now() + Duration::from_secs(2);
    assert!(matches!(
        c.route(CONFIG, true, true, later),
        Route::Direct(_)
    ));
    c.latch(old, 9_000_000);
    assert_eq!(c.window.last_ns, None);
    window(&mut c, true, 20_000);
    assert!(matches!(
        c.route(Config { hz: 30, ..CONFIG }, true, true, later),
        Route::Direct(_)
    ));
    window(&mut c, true, 20_000);
    assert!(matches!(
        c.route(
            Config {
                extent: (1024, 768),
                ..CONFIG
            },
            true,
            true,
            later
        ),
        Route::Direct(_)
    ));
    window(&mut c, true, 20_000);
    for _ in 0..(3 * INTERVALS + 1) {
        c.route(CONFIG, true, true, Instant::now());
    }
    assert!(matches!(c.phase, Phase::Direct));
    assert_eq!(
        c.route(
            Config {
                extent: (3840, 2160),
                ..CONFIG
            },
            true,
            true,
            later
        ),
        Route::Direct(None)
    );
}

#[test]
fn production_dispatch_hands_off_one_fence_and_scores_only_real_latches() {
    use crate::framegen_policy::{FRAME_GEN_ENV, FrameGenMode};
    use crate::session_effects::{SessionEffects, TEST_LOCK, update_generation};

    let _serial = TEST_LOCK.lock().unwrap();
    let _effects = SessionEffects::activate(&[(FRAME_GEN_ENV.into(), "off".into())]);
    reset();
    for producer in [
        FrameCopy::Unknown("unreported"),
        FrameCopy::GpuBlit("format"),
        FrameCopy::CpuCopy("shm"),
    ] {
        assert_eq!(choose(CONFIG, producer, true), Route::Direct(None));
    }
    assert!(update_generation(FrameGenMode::Adaptive));
    assert_eq!(
        choose(CONFIG, FrameCopy::Direct, true),
        Route::Worker(Work::Interpolate)
    );
    assert!(update_generation(FrameGenMode::Off));

    for i in 0..COUNT {
        let route = choose(CONFIG, FrameCopy::Direct, true);
        let posted: Result<_, ()> = route.dispatch(
            7,
            |_, _| panic!("premature GPU work"),
            |ticket, fd| {
                assert_eq!(fd, 7);
                ticket.unwrap().latched(20_000_000 * (i as u64 + 1));
                Ok(())
            },
        );
        posted.unwrap();
    }
    let probe = choose(CONFIG, FrameCopy::Direct, true);
    let fallback: Result<_, ()> = probe.dispatch(
        9,
        |work, fd| {
            assert!(matches!(work, Work::Copy(_)));
            Err(fd) // cold worker
        },
        |ticket, fd| {
            assert_eq!((ticket, fd), (None, 9));
            Ok(())
        },
    );
    fallback.unwrap();
    let tracker = TransferTracker::default();
    let released = Cell::new(false);
    let ticket = probe
        .dispatch(
            11,
            |work, fd| {
                let Work::Copy(sample) = work else {
                    panic!("interpolation must stay off")
                };
                assert_eq!(fd, 11);
                finish_copy(
                    24,
                    |copy| tracker.record_host_post(Some(copy), 1, CONFIG.extent, 0, Duration::ZERO),
                    |fd| {
                        assert_eq!(fd, 24);
                        25
                    },
                    |fd| {
                        assert_eq!(fd, 24);
                        assert!(!released.replace(true));
                    },
                    |fd| {
                        assert_eq!(fd, 25);
                        assert!(released.get());
                        true
                    },
                )
                .unwrap();
                Ok(sample)
            },
            |_, _| -> Result<_, ()> { panic!("double post") },
        )
        .unwrap();
    assert_eq!(tracker.snapshot().host_real, 1);
    assert_eq!(tracker.snapshot().gpu_blit, 1);
    assert_eq!(
        tracker.snapshot().last,
        Some(FrameCopy::GpuBlit("adaptive_scanout"))
    );
    assert!(ticket.current());
    let fallback = ticket.failed("busy").unwrap();
    assert!(!ticket.current());
    assert!(fallback.current());
    assert_eq!(ticket.failed("stale"), None);
    reset();
    assert!(!fallback.current());
}

#[test]
fn host_export_ring_stops_being_full_as_soon_as_copy_returns_the_source() {
    let (width, height) = CONFIG.extent;
    let stride = u64::from(width) * 4;
    let size = stride * u64::from(height);
    let image = HostExportImage::try_new(HostExportImageSpec {
        width,
        height,
        layers: 1,
        drm_fourcc: u32::from_le_bytes(*b"AB24"),
        modifier: Some(0),
        vk_format: VK_FORMAT_R8G8B8A8_UNORM,
        ahb_format: AHB_FORMAT_R8G8B8A8_UNORM,
        usage: usage_guest_render_scanout(),
        alloc_size: size,
        planes: vec![HostExportPlane {
            fd_index: 0,
            offset: 0,
            stride,
            size,
        }],
        num_fds: 1,
        has_acquire_sync: true,
    })
    .unwrap();
    let mut pool = HostAhbPool::new();
    let ids = [1, 2, 3].map(|ino| {
        pool.register(
            image.clone(),
            ExportedHandleShape::from_allocator(3, 74),
            DmaBufIdentity { dev: 8, ino },
        )
        .unwrap()
    });
    let Message::Present(msg) = Message::decode_json(
        r#"{"protocol":"lunet-hexp-swapchain-v1","proto_version":1,"type":"present","pool_generation":1,"buffer_id":1,"has_release":true,"fd_count":1,"producer_copy":"direct"}"#,
    ).unwrap() else { panic!("expected host-export present") };
    assert_eq!(msg.producer_copy, FrameCopy::Direct);
    pool.note_commit(ids[1]).unwrap();
    pool.note_commit(ids[2]).unwrap();
    assert!(!pool_pressure(&pool, ids.into_iter()));
    pool.note_commit(msg.buffer_id).unwrap();
    assert!(pool_pressure(&pool, ids.into_iter()));
    let tracker = TransferTracker::default();
    let returned = Cell::new(false);
    finish_copy(
        18,
        |copy| tracker.record_host_post(Some(copy), 1, CONFIG.extent, 0, Duration::ZERO),
        |_| 19,
        |fd| {
            assert_eq!(fd, 18);
            assert!(pool.note_sf_release(msg.buffer_id));
            assert!(!pool_pressure(&pool, ids.into_iter()));
            assert!(pool.take_guest_owed(msg.buffer_id));
            assert!(!pool.take_guest_owed(msg.buffer_id));
            returned.set(true);
        },
        |fd| {
            assert!(returned.get());
            fd == 19
        },
    )
    .unwrap();
    assert_eq!(tracker.snapshot().gpu_blit, 1);
}

#[test]
fn failed_copy_post_returns_gpu_completion_once_without_counting_a_frame() {
    let tracker = TransferTracker::default();
    for (completion, duplicate, expect_post) in [(81, -1, false), (81, 82, true), (-1, -1, true)] {
        let posted = Cell::new(false);
        let returned = Cell::new(None);
        let result = finish_copy(
            completion,
            |copy| tracker.record_host_post(Some(copy), 1, CONFIG.extent, 0, Duration::ZERO),
            |_| {
                assert!(completion >= 0);
                duplicate
            },
            |fd| assert_eq!(returned.replace(Some(fd)), None),
            |fd| {
                assert_eq!(fd, duplicate);
                posted.set(true);
                false
            },
        );
        assert!(result.is_err());
        assert_eq!(returned.get(), Some(completion));
        assert_eq!(posted.get(), expect_post);
    }
    assert_eq!(tracker.snapshot().total(), 0);
}

#[test]
fn thermal_limits_cancel_copy_probes_and_only_pause_automatic_generation() {
    use crate::framegen_policy::{FRAME_GEN_ENV, FrameGenMode};
    use crate::session_effects::{
        SessionEffects, TEST_LOCK, current_generation, update_generation,
    };

    let _serial = TEST_LOCK.lock().unwrap();
    let effects = SessionEffects::activate(&[(FRAME_GEN_ENV.into(), "off".into())]);
    reset();
    let next = || choose(CONFIG, FrameCopy::Direct, true);
    let Route::Direct(Some(ticket)) = next() else {
        panic!("expected a measured frame")
    };
    effects.set_thermal_limit(true);
    assert!(!ticket.current());
    assert_eq!(next(), Route::Direct(None));
    assert!(update_generation(FrameGenMode::Adaptive));
    assert_eq!(current_generation(), FrameGenMode::Off);
    assert_eq!(next(), Route::Direct(None));
    effects.set_thermal_limit(false);
    assert_eq!(next(), Route::Worker(Work::Interpolate));
    effects.set_thermal_limit(true);
    assert_eq!(next(), Route::Direct(None));
    assert!(update_generation(FrameGenMode::X2));
    assert_eq!(current_generation(), FrameGenMode::X2);
    assert_eq!(next(), Route::Worker(Work::Interpolate));
    drop(effects);
    let _next_game = SessionEffects::activate(&[(FRAME_GEN_ENV.into(), "auto".into())]);
    assert_eq!(current_generation(), FrameGenMode::Adaptive);
}
