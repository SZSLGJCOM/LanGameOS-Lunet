use lunet_pc_runtime::compositor::{DstRect, ScaleMode};
use lunet_wl_compositor::guest_output::{
    SessionDisplayGuard, map_host_to_guest, pointer_rect, present_blit_rects, present_rect,
};

// Separate test process: the present workers and JNI seat share one session mode.
#[test]
fn visible_seat_and_source_crop_follow_the_session_and_reset_on_drop() {
    let video = (1280, 720);
    let screen = (2400, 1080);
    let full = DstRect { x: 0, y: 0, w: 2400, h: 1080 };
    let fit = DstRect { x: 240, y: 0, w: 1920, h: 1080 };
    let seat = || pointer_rect((2400, 1080), Some((1280, 720)));
    let touch = |x, y| map_host_to_guest(Some((2400, 1080)), Some((1280, 720)), x, y);
    assert_eq!(seat(), fit);
    assert_eq!(touch(240.0, 540.0), (0.0, 360.0));
    {
        let _session = SessionDisplayGuard::activate(ScaleMode::FillCrop);
        assert_eq!(seat(), full);
        assert_eq!(present_rect(video, screen), DstRect { x: 0, y: -135, w: 2400, h: 1350 });
        assert_eq!(present_blit_rects(video, screen), (DstRect { x: 0, y: 72, w: 1280, h: 576 }, full));
        assert_eq!(touch(1200.0, 0.0), (640.0, 72.0));
        assert_eq!(touch(1200.0, 1080.0), (640.0, 648.0));
        let (src, dst) = present_blit_rects((1920, 1080), (1440, 1080));
        assert_eq!(src, DstRect { x: 240, y: 0, w: 1440, h: 1080 });
        assert_eq!(dst, DstRect { x: 0, y: 0, w: 1440, h: 1080 });
        assert_eq!(map_host_to_guest(Some((1440, 1080)), Some((1920, 1080)), 0.0, 0.0), (240.0, 0.0));
    }
    assert_eq!(seat(), fit);
    {
        let _session = SessionDisplayGuard::activate(ScaleMode::Stretch);
        assert_eq!(seat(), full);
        assert_eq!(present_blit_rects(video, screen), (DstRect { x: 0, y: 0, w: 1280, h: 720 }, full));
        assert_eq!(touch(240.0, 540.0), (128.0, 360.0));
    }
    assert_eq!(present_rect(video, screen), fit);
}
