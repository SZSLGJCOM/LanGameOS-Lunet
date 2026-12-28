//! One invitation on a trusted LAN. The short code filters unwanted joins.
//! No accounts, stored keys, game data or snapshots are exchanged.

use sha2::{Digest, Sha256};
use std::{io, net::Ipv4Addr, time::Duration};
use subtle::ConstantTimeEq;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use uuid::Uuid;

use super::{Config, Endpoint, Identity, Status, is_local, lobby, metrics::Metrics};
use crate::arcade::Shared;

// Bump the revision for incompatible wire formats or emulation changes.
const PROTOCOL: &[u8; 8] = b"LUNARC\0\x03";
const JOIN_TIMEOUT: Duration = Duration::from_secs(5);
const HOST_READY_TIMEOUT: Duration = Duration::from_secs(30);
const ACCEPTED: u8 = 0;
const WRONG_CODE: u8 = 1;
const DIFFERENT_GAME: u8 = 2;
const DIFFERENT_FIRMWARE: u8 = 3;
const DIFFERENT_STATE: u8 = 4;

// The host UI reuses the admission result above. These two additional
// notices are local only and are never sent as protocol replies.
const JOIN_INTERRUPTED: u8 = 5;
const SEAT_RELEASED: u8 = 6;

// Bind a one-time proof to both random challenges and the responding seat.
// This protocol does not encrypt traffic or secure an untrusted network.
fn proof(seat: u8, host: &[u8], guest: &[u8], code: &str, window: u8) -> [u8; 32] {
    Sha256::new()
        .chain_update(PROTOCOL)
        .chain_update([seat, window])
        .chain_update(host)
        .chain_update(guest)
        .chain_update(code.as_bytes())
        .finalize()
        .into()
}

async fn admit(
    socket: &mut TcpStream,
    code: &str,
    game: &Identity,
    metrics: &Metrics,
) -> io::Result<Option<u8>> {
    socket.set_nodelay(true)?;
    let host = Uuid::new_v4().into_bytes();
    let mut hello = [0; 24];
    hello[..8].copy_from_slice(PROTOCOL);
    hello[8..].copy_from_slice(&host);
    socket.write_all(&hello).await?;

    let mut request = [0; 145];
    socket.read_exact(&mut request).await?;
    let guest = &request[..16];
    let requested = request[144];
    let expected = proof(2, &host, guest, code, requested);
    let mut reply = [0; 34];
    reply[0] = if !bool::from(expected.ct_eq(&request[16..48])) {
        WRONG_CODE
    } else if request[48..80] != game.layout {
        DIFFERENT_GAME
    } else if request[80..112] != game.firmware {
        DIFFERENT_FIRMWARE
    } else if request[112..144] != game.state {
        DIFFERENT_STATE
    } else {
        let window = requested.min(game.window);
        reply[1..33].copy_from_slice(&proof(1, &host, guest, code, window));
        reply[33] = window;
        ACCEPTED
    };
    metrics.open_seat_notice(reply[0]);
    socket.write_all(&reply).await?;
    Ok((reply[0] == ACCEPTED).then_some(reply[33]))
}

async fn join(
    socket: &mut TcpStream,
    code: &str,
    game: &Identity,
) -> io::Result<Result<u8, &'static str>> {
    socket.set_nodelay(true)?;
    let mut hello = [0; 24];
    // Manual address entry can reach the listener while the host is still
    // loading its board. This wait is separate from connecting to the LAN.
    if let Ok(read) = timeout(HOST_READY_TIMEOUT, socket.read_exact(&mut hello)).await {
        read?;
    } else {
        return Ok(Err("已连接房主，等待机台加载超时，请确认房主已进入房间"));
    }
    if &hello[..8] != PROTOCOL {
        return Ok(Err("街机联机版本不匹配，请使用相同版本的 Lunet"));
    }
    let host = &hello[8..];
    let guest = Uuid::new_v4().into_bytes();
    let mut request = [0; 145];
    request[..16].copy_from_slice(&guest);
    request[16..48].copy_from_slice(&proof(2, host, &guest, code, game.window));
    request[48..80].copy_from_slice(&game.layout);
    request[80..112].copy_from_slice(&game.firmware);
    request[112..144].copy_from_slice(&game.state);
    request[144] = game.window;
    socket.write_all(&request).await?;
    let mut reply = [0; 34];
    socket.read_exact(&mut reply).await?;
    let window = reply[33];
    Ok(match reply[0] {
        ACCEPTED
            if window <= game.window
                && bool::from(proof(1, host, &guest, code, window).ct_eq(&reply[1..33])) =>
        {
            Ok(window)
        }
        WRONG_CODE => Err("房间码不正确，请核对房主显示的六位数字"),
        DIFFERENT_GAME => Err("机板或游戏版本不一致，请选择房主使用的同一版本"),
        DIFFERENT_FIRMWARE => Err("机板固件不一致，请核对双方导入的 BIOS 和音频固件"),
        DIFFERENT_STATE => Err("游戏内容或初始状态不一致，请核对游戏文件和 Lunet 版本"),
        _ => Err("无法确认街机房间，请核对房主地址和房间码"),
    })
}

fn allowed_peer(ip: Ipv4Addr) -> bool {
    is_local(ip) || (cfg!(test) && ip.is_loopback())
}

pub(super) async fn connect(
    config: Config,
    game: Identity,
    status: &Status,
    shared: &Shared,
) -> Result<(TcpStream, u8), String> {
    match config.endpoint {
        Endpoint::Host(listener) => {
            let listener = TcpListener::from_std(listener).map_err(|e| e.to_string())?;
            // Keep the listener through the countdown. An admitted guest
            // can leave before play without consuming a failed code attempt.
            let mut failures = 0;
            while failures < 8 {
                let (mut socket, peer) = listener
                    .accept()
                    .await
                    .map_err(|e| format!("街机房间监听失败：{e}"))?;
                if matches!(peer.ip(), std::net::IpAddr::V4(ip) if allowed_peer(ip)) {
                    let attempt = admit(&mut socket, &config.code, &game, &status.metrics);
                    match timeout(JOIN_TIMEOUT, attempt).await {
                        Ok(Ok(Some(window))) => {
                            status.metrics.configure(window);
                            if lobby::host(&mut socket, status, shared).await? {
                                return Ok((socket, window));
                            }
                            status.metrics.configure(0);
                            status.metrics.open_seat_notice(SEAT_RELEASED);
                            status.disconnected();
                            continue;
                        }
                        Ok(Ok(None)) => {} // The rejection is already visible to both players.
                        _ => status.metrics.open_seat_notice(JOIN_INTERRUPTED),
                    }
                }
                failures += 1;
            }
            Err("加入失败次数过多，请重新创建房间".into())
        }
        Endpoint::Guest(address) => {
            let mut socket = timeout(JOIN_TIMEOUT, TcpStream::connect(address))
                .await
                .map_err(|_| "连接房主超时，请检查局域网和房主地址")?
                .map_err(|_| "无法连接房主，请确认两台设备在同一局域网并核对地址")?;
            let window = timeout(
                HOST_READY_TIMEOUT + JOIN_TIMEOUT,
                join(&mut socket, &config.code, &game),
            )
            .await
            .map_err(|_| "等待房主核对游戏超时，请重新加入")?
            .map_err(|_| "房主已断开连接")??;
            status.metrics.configure(window);
            lobby::guest(&mut socket, status, shared).await?;
            Ok((socket, window))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(window: u8) -> Identity {
        Identity {
            layout: [1; 32],
            firmware: [2; 32],
            state: [3; 32],
            window,
        }
    }

    async fn negotiate(host: Identity, guest: Identity) -> Result<u8, &'static str> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (mut server, _) = listener.accept().await.unwrap();
        let metrics = Metrics::default();
        let (admission, reply) = tokio::join!(
            admit(&mut server, "320951", &host, &metrics),
            join(&mut client, "320951", &guest),
        );
        let reply = reply.unwrap();
        assert_eq!(admission.unwrap(), reply.ok());
        reply
    }

    #[test]
    fn both_peers_agree_on_the_common_mode_and_report_the_specific_mismatch() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                for (a, b, mode) in [
                    (0, 3, 0),
                    (3, 0, 0),
                    (0, 0, 0),
                    (3, 3, 3),
                    (1, 1, 1),
                    (1, 3, 1),
                    (3, 1, 1),
                    (1, 0, 0),
                    (0, 1, 0),
                ] {
                    assert_eq!(negotiate(identity(a), identity(b)).await, Ok(mode));
                }
                let mut other = identity(3);
                other.layout[0] ^= 1;
                assert!(
                    negotiate(identity(3), other)
                        .await
                        .unwrap_err()
                        .contains("机板")
                );
                let mut other = identity(3);
                other.firmware[0] ^= 1;
                other.state[0] ^= 1;
                assert!(
                    negotiate(identity(3), other)
                        .await
                        .unwrap_err()
                        .contains("BIOS")
                );
                let mut other = identity(3);
                other.state[0] ^= 1;
                assert!(
                    negotiate(identity(3), other)
                        .await
                        .unwrap_err()
                        .contains("初始状态")
                );
            });
    }
}
