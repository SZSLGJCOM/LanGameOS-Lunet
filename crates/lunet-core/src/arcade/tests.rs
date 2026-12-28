use super::*;
use lgemu_arcade::build_synthetic_arcade_rom;
use std::fs;

pub(super) struct Library(PathBuf);

impl Library {
    fn empty() -> Self {
        let dir = std::env::temp_dir().join(format!("lunet-arcade-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    pub(super) fn new() -> Self {
        let library = Self::empty();
        fs::write(library.game(), build_synthetic_arcade_rom()).unwrap();
        library
    }

    pub(super) fn game(&self) -> PathBuf {
        self.0.join("demo.lgarc")
    }
}

// The board tests exercise the game. This companion check goes through the
// same import, presentation and control boundary as the Android JNI calls.
#[test]
#[ignore = "Requires LUNET_ARCADE_WORKER_ZIP and its companion firmware"]
fn local_arcade_session() -> Result<(), String> {
    let zip = std::env::var_os("LUNET_ARCADE_WORKER_ZIP")
        .map(PathBuf::from)
        .ok_or("Missing LUNET_ARCADE_WORKER_ZIP")?;
    let info: serde_json::Value =
        serde_json::from_str(&inspect(&zip)?).map_err(|e| e.to_string())?;
    assert!(info["title"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(info["board"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(matches!(info["players"].as_u64(), Some(1..=4)));
    assert!(matches!(info["buttons"].as_u64(), Some(0..=6)));

    let dir = Library::empty();
    let slot = dir.0.join("worker.state");
    let session = Session::start(zip)?;
    let control = &session.controller;
    assert_eq!(info["players"], control.local_players);
    for resume in [false, true] {
        if resume {
            control.state(slot.clone(), false)?;
        }
        let (sender, receiver) = mpsc::channel();
        control.set_surface(Some(Box::new(move || {
            let mut rotated = Vec::new();
            Box::new(move |frame| {
                let mut canvas = [0; 4 * 40 * 30];
                frame.blit(&mut Default::default(), &mut canvas, (40, 30, 40), &mut rotated);
                let (_, w, h) = frame.raster();
                sender
                    .send((w, h, canvas[(15 * 40 + 20) * 4 + 3]))
                    .map_err(|e| e.to_string())
            })
        })))?;
        control.set_paused(false)?;
        control.set_pad(if resume { 1 << 10 } else { 1 << 11 }, 0)?;
        let mut samples = 0;
        for i in 0..12 {
            let (w, h, alpha) = receiver
                .recv_timeout(Duration::from_secs(5))
                .map_err(|e| format!("Frame {i}: {e} {}", session.status()))?;
            assert!(w > 0 && h > 0);
            assert_eq!(alpha, 255);
            if i == 4 {
                control.set_pad(0, 0)?;
            }
            let pcm = control.poll_audio()?;
            assert_eq!(pcm.len() % 2, 0);
            samples += pcm.len();
        }
        assert!(samples > 0, "Empty Android stereo queue");
        control.set_paused(true)?;
        control.set_surface(None)?;
        assert!(control.poll_audio()?.is_empty());
        if !resume {
            control.state(slot.clone(), true)?;
        }
    }
    assert_eq!(session.status(), "");
    session.stop()?;
    println!("SESSION_OK\t{info}");
    Ok(())
}

impl Drop for Library {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn pgm_seat_count_depends_on_the_verified_panel() {
    let board = lgemu_arcade::board_descriptor(ArcadeBoardId::IgsPgm);
    assert_eq!(board.input.coin_slots, 4);
    assert!(board.input.has_service_button && board.input.has_dip_switches);
    for panel in ["kovsh", "kov2", "orlegend", "olds103t"] {
        assert_eq!(panel_players(board, Some(panel)), 4);
    }
    for panel in [Some("killbld"), Some("photoy2k"), Some("drgw2"), None] {
        assert_eq!(panel_players(board, panel), 2);
    }
}

#[test]
fn cps1_panels_follow_the_verified_layout_including_qsound() {
    assert_eq!(cps1_panel("sf2").unwrap().1, 6);
    assert_eq!(cps1_panel("dino").unwrap().1, 2);
    assert!(cps1_panel("not-registered").is_err());
}

#[test]
fn strict_import_uses_verified_media_and_rejects_bad_firmware() {
    let dir = Library::new();
    let info: serde_json::Value = serde_json::from_str(&inspect(&dir.game()).unwrap()).unwrap();
    assert_eq!(info["title"], "SYNTH ARCADE");
    assert_eq!(info["board"], "LanGame Arcade M68K v1");
    assert_eq!(info["buttons"], 4);
    assert_eq!(info["players"], 2);
    let zip = dir.0.join("sf2.zip");
    fs::write(&zip, b"not a valid set").unwrap();
    assert!(inspect(&zip).is_err());
    assert!(Session::start(zip).is_err());
    if product_board_descriptor(ArcadeBoardId::IgsPgm).is_some() {
        let path = dir.0.join("pgm.zip");
        fs::write(&path, b"invalid firmware").unwrap();
        let issue = validate_firmware(&path).unwrap_err();
        assert!(issue.contains("PGM 主板固件"), "{issue}");
    }
    for name in ["qsound.zip", "dl-1425.bin", "neogeo.zip", "aes.zip"] {
        let path = dir.0.join(name);
        fs::write(&path, b"not valid firmware").unwrap();
        let error = validate_firmware(&path).unwrap_err();
        assert!(
            !error.contains("文件名"),
            "{name} was not sent to its validator"
        );
    }
}

#[test]
fn cartridge_errors_stay_distinct_from_bios_and_bad_zip_errors() {
    let first = media_error("PGM: kov requires the original IGS027A firmware".into());
    assert!(first.contains("《三国战纪》初代") && first.contains("尚不支持"));
    let dir = Library::new();
    for name in ["kov.zip", "kov2.zip"] {
        let path = dir.0.join(name);
        fs::write(&path, b"broken zip").unwrap();
        let error = inspect(&path).unwrap_err();
        assert!(error.contains("ZIP") && !error.contains("卡带"), "{error}");
    }
}

#[test]
fn board_worker_presents_plays_audio_and_restores_while_detached() {
    let dir = Library::new();
    let slot = dir.0.join("test.state");
    let initial = dir.0.join("initial.state");
    let session = Session::start(dir.game()).unwrap();
    let control = &session.controller;
    let (sender, receiver) = mpsc::channel();
    control
        .set_surface(Some(Box::new(move || {
            Box::new(move |frame| {
                let mut canvas = [0; 4 * 4 * 3];
                frame.blit(&mut Default::default(), &mut canvas, (4, 3, 4), &mut Vec::new());
                sender.send(canvas).unwrap();
                Ok(())
            })
        })))
        .unwrap();
    control.state(initial.clone(), true).unwrap();
    assert!(control.poll_audio().unwrap().is_empty());
    assert!(receiver.try_recv().is_err());

    control.set_paused(false).unwrap();
    control.set_pad(1 << 11, 1 << 4).unwrap();
    let output = receiver.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(&output[..4], &[0x20, 0x18, 0x38, 0xff]);
    let pcm = control.poll_audio().unwrap();
    assert_eq!(pcm.len() % 2, 0);
    assert!(pcm.iter().any(|&sample| sample != 0));

    control.set_surface(None).unwrap();
    assert!(control.poll_audio().unwrap().is_empty());
    control.state(slot.clone(), true).unwrap();
    let mut check = ArcadeMachine::from_path(&dir.game()).unwrap();
    check.load_state(&fs::read(&slot).unwrap()).unwrap();
    assert!(check.frame() > 0);
    control.state(initial, false).unwrap();
    control.state(slot.clone(), true).unwrap();
    check.load_state(&fs::read(&slot).unwrap()).unwrap();
    assert_eq!(check.frame(), 0);
    fs::write(&slot, b"truncated state").unwrap();
    assert!(control.state(slot.clone(), false).is_err());
    control.state(slot.clone(), true).unwrap();
    check.load_state(&fs::read(&slot).unwrap()).unwrap();
    assert_eq!(check.frame(), 0);
    assert_eq!(session.status(), "");
    session.stop().unwrap();
}

#[test]
fn presentation_resources_are_created_and_released_on_the_worker_even_when_paused() {
    let dir = Library::new();
    let session = Session::start(dir.game()).unwrap();
    let (sender, receiver) = mpsc::channel();
    struct Owner(mpsc::Sender<thread::ThreadId>);
    impl Drop for Owner {
        fn drop(&mut self) {
            let _ = self.0.send(thread::current().id());
        }
    }
    let worker = session.worker.thread().id();
    session
        .controller
        .set_surface(Some(Box::new(move || {
            let owner = Owner(sender);
            owner.0.send(thread::current().id()).unwrap();
            Box::new(move |_| {
                let _keep_alive = &owner;
                Err("should remain paused".into())
            })
        })))
        .unwrap();
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(5)).unwrap(),
        worker
    );
    session.controller.set_surface(None).unwrap();
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(5)).unwrap(),
        worker
    );
    session.stop().unwrap();
}

#[test]
fn a_failed_present_reaches_status_and_disconnects_state_requests() {
    let dir = Library::new();
    let session = Session::start(dir.game()).unwrap();
    let control = &session.controller;
    let (sender, receiver) = mpsc::channel();
    control
        .set_surface(Some(Box::new(move || {
            Box::new(move |_| {
                sender.send(()).unwrap();
                Err("test presentation failure".into())
            })
        })))
        .unwrap();
    control.set_paused(false).unwrap();
    receiver.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(control.state(dir.0.join("unwritten"), true).is_err());
    session.worker.join().unwrap();
    assert_eq!(
        session.controller.shared.failure.get().unwrap(),
        "test presentation failure"
    );
}
