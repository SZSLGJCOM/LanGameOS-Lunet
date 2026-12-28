//! Stream framing and descriptor ownership for the Host Export socket.

use lunet_pc_runtime::host_ahb_export::MAX_POOL_BUFFERS;
use lunet_pc_runtime::host_export_frame::frame_prefix;
use smithay::reexports::rustix;
use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags,
    SendAncillaryBuffer, SendAncillaryMessage, SendFlags, recvmsg, sendmsg,
};
use std::collections::VecDeque;
use std::io::{self, ErrorKind, IoSlice, IoSliceMut};
use std::mem::MaybeUninit;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;

const CONTROL_SPACE: usize = rustix::cmsg_space!(ScmRights(MAX_POOL_BUFFERS));

/// The first byte of the length prefix carries the rights. Never retransmit
/// them when a short write consumes only part of the prefix or JSON.
pub(super) fn send(stream: &UnixStream, json: &str, fds: &[BorrowedFd<'_>]) -> io::Result<()> {
    let prefix = frame_prefix(json).map_err(io::Error::other)?;
    let mut parts = [IoSlice::new(&prefix), IoSlice::new(json.as_bytes())];
    let mut remaining = &mut parts[..];
    let mut space = [MaybeUninit::uninit(); CONTROL_SPACE];
    let mut control = SendAncillaryBuffer::new(&mut space);
    if !fds.is_empty() && !control.push(SendAncillaryMessage::ScmRights(fds)) {
        return Err(io::Error::new(ErrorKind::InvalidInput, "too many pool descriptors"));
    }
    while !remaining.is_empty() {
        match sendmsg(stream, remaining, &mut control, SendFlags::NOSIGNAL) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(sent) => {
                control.clear();
                IoSlice::advance_slices(&mut remaining, sent);
            }
            Err(rustix::io::Errno::INTR) => continue,
            Err(err) => return Err(err.into()),
        }
    }
    Ok(())
}

/// A stream read may contain a partial frame or several complete frames.
/// Keep descriptors in wire order until their corresponding message is decoded.
pub(super) fn receive(
    stream: &UnixStream,
    buf: &mut [u8],
    pending: &mut VecDeque<OwnedFd>,
) -> io::Result<Option<usize>> {
    let mut space = [MaybeUninit::uninit(); CONTROL_SPACE];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    let read = match recvmsg(
        stream,
        &mut [IoSliceMut::new(buf)],
        &mut control,
        RecvFlags::DONTWAIT | RecvFlags::CMSG_CLOEXEC,
    ) {
        Ok(read) => read,
        Err(rustix::io::Errno::AGAIN | rustix::io::Errno::INTR) => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    if read.bytes == 0 {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    if read.flags.contains(ReturnFlags::CTRUNC) {
        return Err(io::Error::new(ErrorKind::InvalidData, "incomplete SCM_RIGHTS"));
    }
    for message in control.drain() {
        if let RecvAncillaryMessage::ScmRights(fds) = message {
            pending.extend(fds);
        }
    }
    Ok(Some(read.bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lunet_pc_runtime::host_export_frame::FrameDecoder;
    use std::io::{Read, Write};
    use std::os::fd::AsFd;

    #[test]
    fn rights_follow_the_first_byte_and_survive_a_split_prefix() {
        let (tx, rx) = UnixStream::pair().unwrap();
        let (mut writer, reader) = UnixStream::pair().unwrap();
        let mut pending = VecDeque::new();
        let mut bytes = [0; 256];
        let mut decoder = FrameDecoder::new();
        let json = r#"{"reason":"就绪"}"#;
        assert_eq!(receive(&rx, &mut bytes, &mut pending).unwrap(), None);
        send(&tx, json, &[reader.as_fd()]).unwrap();
        drop(reader);
        assert_eq!(receive(&rx, &mut bytes[..1], &mut pending).unwrap(), Some(1));
        assert!(decoder.push(&bytes[..1]).unwrap().is_empty());
        assert_eq!(pending.len(), 1);
        let n = receive(&rx, &mut bytes, &mut pending).unwrap().unwrap();
        assert_eq!(decoder.push(&bytes[..n]).unwrap(), [json]);
        let fd = pending.pop_front().unwrap();
        assert!(pending.is_empty());
        assert!(rustix::io::fcntl_getfd(&fd).unwrap().contains(rustix::io::FdFlags::CLOEXEC));
        writer.write_all(b"ok").unwrap();
        let mut ack = [0; 2];
        UnixStream::from(fd).read_exact(&mut ack).unwrap();
        assert_eq!(&ack, b"ok");
    }

    #[test]
    fn full_pool_and_fenceless_reply_use_the_same_framing() {
        let (tx, rx) = UnixStream::pair().unwrap();
        let mut pending = VecDeque::new();
        let mut bytes = [0; 128];
        let mut decoder = FrameDecoder::new();
        for count in [MAX_POOL_BUFFERS, 0] {
            send(&tx, "{}", &[tx.as_fd(); MAX_POOL_BUFFERS][..count]).unwrap();
            let n = receive(&rx, &mut bytes, &mut pending).unwrap().unwrap();
            assert_eq!(decoder.push(&bytes[..n]).unwrap(), ["{}"]);
            assert_eq!(pending.len(), count);
            pending.clear();
        }
        drop(tx);
        assert_eq!(receive(&rx, &mut bytes, &mut pending).unwrap_err().kind(), ErrorKind::UnexpectedEof);
    }
}
