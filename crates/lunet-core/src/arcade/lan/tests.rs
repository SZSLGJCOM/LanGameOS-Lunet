use super::lobby::{ONE, READY, THREE, TWO, WAITING};
use super::*;
use crate::arcade::{Session, tests::Library};
use lgemu_arcade::{ArcadeCabinetButtons, LgarcHeader};
use std::{fs, io::Read, net::TcpStream as StdStream, sync::mpsc, thread, time::Instant};

const WAIT: Duration = Duration::from_secs(5);

fn room() -> (Config, SocketAddrV4) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let host = Config {
        endpoint: Endpoint::Host(listener),
        code: Zeroizing::new("000042".to_owned()),
    };
    (host, SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))
}

fn guest(address: SocketAddrV4, code: &str) -> Config {
    Config {
        endpoint: Endpoint::Guest(address),
        code: Zeroizing::new(code.to_owned()),
    }
}

fn observe(session: &Session, until: impl Fn() -> bool) {
    let start = Instant::now();
    while !until() {
        assert!(
            start.elapsed() < WAIT,
            "worker status: {}",
            session.status()
        );
        thread::sleep(Duration::from_millis(5));
    }
}

fn both(host: &Session, guest: &Session, phase: u8) {
    observe(host, || {
        host.controller.lan_status() == Ok(phase) && guest.controller.lan_status() == Ok(phase)
    });
}

fn view(session: &Session) -> mpsc::Receiver<[u8; 4]> {
    let (tx, rx) = mpsc::channel();
    session
        .controller
        .set_surface(Some(Box::new(move || {
            Box::new(move |frame| {
                let _ = tx.send(*frame.raster().0.first_chunk().unwrap());
                Ok(())
            })
        })))
        .unwrap();
    session.controller.set_paused(false).unwrap();
    rx
}

pub(super) fn pad_fixture() -> Library {
    // 68000 guest continuously copies the two active-low input ports into
    // the first RGBA pixel. Observe both seats through the real board and AV.
    let game = Library::new();
    let program = [
        0x20, 0x7c, 0x00, 0xa0, 0, 0, // movea.l #IO_BASE,a0
        0x22, 0x7c, 0x00, 0x80, 0, 0, // movea.l #VIDEO_RAM_BASE,a1
        0x20, 0x10, 0x22, 0x80, 0x60, 0xfa, // move.l (a0),d0 / move.l d0,(a1) / repeat
    ];
    let image = LgarcHeader::build_m68k_v1_image("LAN INPUT", 0x100, 0, &program).unwrap();
    fs::write(game.game(), image).unwrap();
    game
}

#[test]
fn two_cabinets_share_inputs_pause_resume_and_end_together() {
    let (host, address) = room();
    let first = pad_fixture();
    let second = pad_fixture();
    let a = Session::open(first.game(), Some(host)).unwrap();
    let left = view(&a);
    a.controller.set_pad(1 << 11, 0xfff).unwrap(); // P1 coin. No second local seat.
    assert_eq!(a.controller.lan_status().unwrap(), 0);
    let slot = first.game().with_extension("state");
    assert!(a.controller.state(slot.clone(), true).is_err());
    assert!(a.controller.state(slot.clone(), false).is_err());
    assert!(!slot.exists());
    let b = Session::open(second.game(), Some(guest(address, "000042"))).unwrap();
    both(&a, &b, WAITING);
    b.controller.lan_room_action(1).unwrap();
    assert_eq!(b.controller.lan_status(), Ok(WAITING));
    assert!(left.try_recv().is_err(), "ran without a guest surface");
    let right = view(&b);
    // Actions before readiness or from the wrong seat must not be queued.
    a.controller.lan_room_action(3).unwrap();
    a.controller.lan_room_action(1).unwrap();
    b.controller.lan_room_action(3).unwrap();
    b.controller.lan_room_action(1).unwrap();
    both(&a, &b, READY);
    a.controller.lan_room_action(2).unwrap();
    b.controller.lan_room_action(3).unwrap();
    thread::sleep(Duration::from_millis(250));
    both(&a, &b, READY);
    assert!(left.try_recv().is_err());
    assert!(right.try_recv().is_err());
    b.controller.lan_room_action(2).unwrap();
    both(&a, &b, WAITING);
    b.controller.lan_room_action(1).unwrap();
    both(&a, &b, READY);
    let start = Instant::now();
    a.controller.lan_room_action(3).unwrap();
    for phase in [THREE, TWO, ONE] {
        both(&a, &b, phase);
        assert!(left.try_recv().is_err());
        assert!(right.try_recv().is_err());
    }
    b.controller.set_pad(1 << 4, 0xfff).unwrap(); // P2 button 1
    let wait_pixel = |rx: &mpsc::Receiver<[u8; 4]>, expected| {
        let start = Instant::now();
        loop {
            let pixel = rx.recv_timeout(WAIT).unwrap();
            if pixel == expected {
                return;
            }
            assert!(start.elapsed() < WAIT, "last pixel: {pixel:?}");
        }
    };
    for rx in [&left, &right] {
        wait_pixel(rx, [3, 0xef, 3, 0xbf]);
    }
    assert!(start.elapsed() >= Duration::from_secs(3));
    a.controller.set_paused(true).unwrap();
    observe(&b, || b.controller.lan_status() == Ok(PEER_PAUSED));
    while right.try_recv().is_ok() {}
    assert_eq!(
        right.recv_timeout(Duration::from_millis(180)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    b.controller.set_pad(1 << 10, 0).unwrap(); // P2 start
    a.controller.set_paused(false).unwrap();
    for rx in [&left, &right] {
        wait_pixel(rx, [3, 0xff, 3, 0xdf]);
    }
    assert_eq!(a.controller.lan_status(), Ok(CONNECTED));
    assert_eq!(b.controller.lan_status(), Ok(CONNECTED));
    // Run past the first periodic state comparison on both real board
    // workers, after mixed inputs and a pause at the previous frame.
    for session in [&a, &b] {
        let start = Instant::now();
        loop {
            let metrics = session.controller.lan_metrics().unwrap();
            if metrics[3] > CHECK_INTERVAL as i64 {
                assert!(metrics[6] >= CHECK_INTERVAL as i64);
                break;
            }
            assert!(session.status().is_empty(), "{}", session.status());
            assert!(start.elapsed() < Duration::from_secs(60), "{metrics:?}");
            thread::sleep(Duration::from_millis(25));
        }
    }
    a.stop().unwrap();
    observe(&b, || !b.status().is_empty());
    assert!(b.status().contains("连接中断"), "{}", b.status());
    b.stop().unwrap();
}

#[test]
fn live_cabinets_survive_a_stall_and_deliver_two_guest_coins_before_start() {
    let (host, address) = room();
    let game = pad_fixture();
    let a = Session::open(game.game(), Some(host)).unwrap();
    let left = view(&a);
    let b = Session::open(game.game(), Some(guest(address, "000042"))).unwrap();
    let (release, stall) = mpsc::channel();
    let (tx, right) = mpsc::channel();
    b.controller
        .set_surface(Some(Box::new(move || {
            let mut first = true;
            Box::new(move |frame| {
                let _ = tx.send(*frame.raster().0.first_chunk::<4>().unwrap());
                if std::mem::take(&mut first) {
                    // Simulate one device failing to send its next input for
                    // longer than the former eight-second disconnect limit.
                    stall.recv_timeout(Duration::from_secs(15)).unwrap();
                }
                Ok(())
            })
        })))
        .unwrap();
    b.controller.set_paused(false).unwrap();
    both(&a, &b, WAITING);
    b.controller.lan_room_action(1).unwrap();
    both(&a, &b, READY);
    a.controller.lan_room_action(3).unwrap();
    let idle = [3, 0xff, 3, 0xff];
    assert_eq!(right.recv_timeout(WAIT).unwrap(), idle);
    assert_eq!(left.recv_timeout(WAIT).unwrap(), idle);
    observe(&a, || a.controller.lan_status() == Ok(WAITING_FOR_FRAME));
    for button in [1 << 11, 1 << 11, 1 << 10] {
        b.controller.set_pad(button, 0).unwrap();
        b.controller.set_pad(0, 0).unwrap();
    }
    assert_eq!(
        left.recv_timeout(Duration::from_millis(7300)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    assert!(a.status().is_empty(), "{}", a.status());
    release.send(()).unwrap();
    both(&a, &b, CONNECTED);
    for receiver in [left, right] {
        // Active-low 68000 ports. Player one stays idle throughout.
        for value in [0xef, 0xff, 0xef, 0xff, 0xdf, 0xff] {
            for _ in 0..4 {
                assert_eq!(receiver.recv_timeout(WAIT).unwrap(), [3, 0xff, 3, value]);
            }
        }
    }
    // The worker publishes CONNECTED before counting the recovery.
    // Receiving subsequent rendered frames synchronizes with both writes.
    assert_eq!(a.controller.lan_metrics().unwrap()[5], 1);
    a.stop().unwrap();
    b.stop().unwrap();
}

#[test]
fn leaving_the_lobby_frees_the_seat_and_backgrounding_revokes_the_countdown() {
    let (host, address) = room();
    let game = Library::new();
    let a = Session::open(game.game(), Some(host)).unwrap();
    let left = view(&a);
    let b = Session::open(game.game(), Some(guest(address, "000042"))).unwrap();
    let _right = view(&b);
    both(&a, &b, WAITING);
    b.controller.lan_room_action(1).unwrap();
    both(&a, &b, READY);
    a.controller.lan_room_action(3).unwrap();
    both(&a, &b, THREE);
    b.controller.set_paused(true).unwrap();
    both(&a, &b, WAITING);
    b.controller.set_paused(false).unwrap();
    b.controller.lan_room_action(1).unwrap();
    both(&a, &b, READY);
    a.controller.lan_room_action(3).unwrap();
    both(&a, &b, THREE);
    b.stop().unwrap();
    observe(&a, || a.controller.lan_status() == Ok(0));
    assert!(a.status().is_empty());
    a.controller.lan_room_action(3).unwrap();
    let c = Session::open(game.game(), Some(guest(address, "000042"))).unwrap();
    let _right = view(&c);
    both(&a, &c, WAITING);
    c.controller.lan_room_action(1).unwrap();
    both(&a, &c, READY);
    a.controller.lan_room_action(3).unwrap();
    both(&a, &c, THREE);
    a.controller.set_surface(None).unwrap();
    both(&a, &c, WAITING);
    assert!(left.try_recv().is_err());
    a.stop().unwrap();
    observe(&c, || !c.status().is_empty());
    assert!(c.status().contains("房主"), "{}", c.status());
    c.stop().unwrap();
}

#[test]
fn wrong_code_or_media_cannot_take_the_seat() {
    let (host, address) = room();
    let game = Library::new();
    let other = pad_fixture();
    let a = Session::open(game.game(), Some(host)).unwrap();
    let room_notice = || a.controller.lan_metrics().unwrap().get(7).copied();
    let mut interrupted = StdStream::connect_timeout(&address.into(), WAIT).unwrap();
    interrupted.set_read_timeout(Some(WAIT)).unwrap();
    interrupted.read_exact(&mut [0; 24]).unwrap();
    drop(interrupted);
    observe(&a, || room_notice() == Some(5));
    assert_eq!(a.controller.lan_status(), Ok(0));
    for (library, code, error, notice) in [
        (&game, "000024", "房间码", 1),
        (&other, "000042", "不一致", 4),
    ] {
        let b = Session::open(library.game(), Some(guest(address, code))).unwrap();
        observe(&b, || !b.status().is_empty());
        assert!(b.status().contains(error), "{}", b.status());
        assert_eq!(a.controller.lan_status(), Ok(0));
        assert_eq!(room_notice(), Some(notice));
        b.stop().unwrap();
    }
    let b = Session::open(game.game(), Some(guest(address, "000042"))).unwrap();
    both(&a, &b, WAITING);
    assert_eq!(room_notice(), Some(0));
    b.stop().unwrap();
    observe(&a, || a.controller.lan_status() == Ok(0));
    assert_eq!(room_notice(), Some(6));
    let c = Session::open(game.game(), Some(guest(address, "000042"))).unwrap();
    both(&a, &c, WAITING);
    assert_eq!(room_notice(), Some(0));
    c.stop().unwrap();
    a.stop().unwrap();
}

#[test]
fn cancelling_during_accept_or_partial_handshake_releases_the_worker() {
    let game = Library::new();
    for stalled_peer in [false, true] {
        let (host, address) = room();
        let a = Session::open(game.game(), Some(host)).unwrap();
        let _socket = stalled_peer.then(|| {
            let mut socket = StdStream::connect_timeout(&address.into(), WAIT).unwrap();
            socket.set_read_timeout(Some(WAIT)).unwrap();
            socket.read_exact(&mut [0; 24]).unwrap();
            socket
        });
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || tx.send(a.stop()).unwrap());
        rx.recv_timeout(Duration::from_secs(2)).unwrap().unwrap();
    }
}

#[test]
fn limits_endpoints_and_rejects_invalid_input_before_it_reaches_the_board() {
    for address in [
        "0.0.0.0",
        "127.0.0.1",
        "8.8.8.8",
        "10.1.0.1:80",
        "host.local",
        "::1",
    ] {
        assert!(Config::new(false, address, "000042".into()).is_err());
    }
    for code in ["12345", "1234567", "abcd56", " 01234"] {
        assert!(Config::new(false, "192.168.1.4", code.into()).is_err());
    }
    assert!(Config::new(false, "192.168.1.4", "000042".into()).is_ok());
    let panel = Cabinet {
        hosting: true,
        actions: 4,
    };
    let buttons = ArcadeCabinetButtons {
        coin: true,
        start: true,
        action4: true,
        action5: true,
        ..Default::default()
    };
    let mut packet = panel.encode(0x123, Some(buttons));
    assert_eq!(packet, [0x23, 1, 0, 0, 0, 0, 0, 0, 0x30, 2, 0]);
    assert!(panel.decode(0x124, &packet).is_err());
    packet[10] = 1;
    assert!(panel.decode(0x123, &packet).is_err());
    packet[10] = 0;
    packet[9] |= 4;
    assert!(panel.decode(0x123, &packet).is_err());
}
