//! Shared Linux sync_file readiness and hardware signal timestamps.
//! A failed fence retires its reader but cannot confirm presentation.

use std::io;
use std::os::fd::RawFd;
use std::task::Poll;

/// Linux `<linux/sync_file.h>` ABI structs for non-blocking GPU hardware signal timestamps.
const SYNC_IOC_FILE_INFO: libc::c_ulong = 0xC038_3E04;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SyncFenceInfo {
    obj_name: [u8; 32],
    driver_name: [u8; 32],
    status: i32,
    flags: u32,
    timestamp_ns: u64,
}

#[repr(C)]
#[derive(Default)]
struct SyncFileInfo {
    name: [u8; 32],
    status: i32,
    flags: u32,
    num_fences: u32,
    pad: u32,
    sync_fence_info: u64,
}

const _: () = {
    assert!(std::mem::size_of::<SyncFileInfo>() == 56);
    assert!(std::mem::size_of::<SyncFenceInfo>() == 80);
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FenceStatus {
    Pending,
    Signaled,
    Failed,
}

pub(crate) fn fence_status(fd: RawFd) -> FenceStatus {
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let rc = unsafe { libc::poll(&mut pfd, 1, 0) };
    if rc != 1 || pfd.revents & libc::POLLNVAL != 0 {
        FenceStatus::Pending
    } else if pfd.revents & (libc::POLLERR | libc::POLLHUP) != 0 {
        FenceStatus::Failed
    } else if pfd.revents & libc::POLLIN != 0 {
        FenceStatus::Signaled
    } else {
        FenceStatus::Pending
    }
}

pub(crate) fn poll_signal_time_ns(fd: RawFd) -> Poll<Option<u64>> {
    match fence_status(fd) {
        FenceStatus::Pending => Poll::Pending,
        FenceStatus::Failed => Poll::Ready(None),
        FenceStatus::Signaled => Poll::Ready(signal_time_ns(fd)),
    }
}

#[cfg(target_os = "android")]
pub(crate) fn read_sync_file_signal_timestamp_ns(fd: RawFd) -> Option<u64> {
    match poll_signal_time_ns(fd) {
        Poll::Ready(time) => time,
        Poll::Pending => None,
    }
}

fn signal_time_ns(fd: RawFd) -> Option<u64> {
    latest_signal(|fences| {
        let mut info = SyncFileInfo {
            num_fences: fences.len() as u32,
            sync_fence_info: fences.as_mut_ptr() as u64,
            ..Default::default()
        };
        // The kernel fills at most num_fences descriptors. A zero count only
        // queries the number of fences in the immutable sync_file.
        let rc = unsafe { libc::ioctl(fd, SYNC_IOC_FILE_INFO as _, &mut info) };
        if rc == 0 { Ok(info) } else { Err(io::Error::last_os_error()) }
    })
}

fn latest_signal(
    mut query: impl FnMut(&mut [SyncFenceInfo]) -> io::Result<SyncFileInfo>,
) -> Option<u64> {
    let mut inline = [SyncFenceInfo::default(); 4];
    let mut merged = Vec::new();
    let (info, fences) = match query(&mut inline) {
        Ok(info) => (info, inline.as_slice()),
        // An undersized array fails with EINVAL. Only large merged fences need
        // an additional count query and a heap allocation.
        Err(error) if error.raw_os_error() == Some(libc::EINVAL) => {
            let count = query(&mut []).ok()?.num_fences as usize;
            if count <= inline.len() {
                return None;
            }
            merged.try_reserve_exact(count).ok()?;
            merged.resize(count, SyncFenceInfo::default());
            (query(&mut merged).ok()?, merged.as_slice())
        }
        Err(_) => return None,
    };
    if info.status <= 0 {
        return None;
    }
    fences
        .get(..info.num_fences as usize)?
        .iter()
        .filter(|f| f.status > 0 && f.timestamp_ns > 0)
        .map(|f| f.timestamp_ns)
        .max()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merged_fences_return_the_latest_signal_and_only_resize_when_needed() {
        for count in [2, 7] {
            let mut sizes = Vec::new();
            let time = latest_signal(|fences| {
                sizes.push(fences.len());
                if !fences.is_empty() {
                    if fences.len() < count {
                        return Err(io::Error::from_raw_os_error(libc::EINVAL));
                    }
                    for (i, fence) in fences.iter_mut().take(count).enumerate() {
                        fence.status = 1;
                        fence.timestamp_ns = if i == count - 1 { 17 } else { 5 };
                    }
                }
                Ok(SyncFileInfo {
                    num_fences: count as u32,
                    status: 1,
                    ..Default::default()
                })
            });
            assert_eq!(time, Some(17));
            assert_eq!(sizes, if count == 2 { vec![4] } else { vec![4, 0, 7] });
        }
    }

    #[test]
    fn failed_sync_file_does_not_report_a_successful_child_timestamp() {
        let time = latest_signal(|fences| {
            fences[0].status = 1;
            fences[0].timestamp_ns = 17;
            Ok(SyncFileInfo { status: -1, num_fences: 2, ..Default::default() })
        });
        assert_eq!(time, None);
    }
}
