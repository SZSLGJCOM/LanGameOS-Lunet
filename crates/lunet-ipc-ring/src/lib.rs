//! Cross-process single-producer / single-consumer byte ring.
//!
//! This is the shared-memory realisation of the `lunet_pc_runtime::ringbuf` protocol: the same
//! monotonic head/tail cursors with acquire/release publication, but backed by one mapping that
//! the app (bionic) and the guest (glibc, under PRoot) both map. On Linux/Android the mapping is
//! a `memfd` whose descriptor is handed to the guest, or a regular file in the session runtime
//! directory that the guest maps by path ([`RingRegion::create_file`]; the launcher binds that
//! directory at `/run/lunet`). [`RingRegion::anonymous`] gives an in-process mapping with the
//! identical layout.
//!
//! Layout (little-endian, every offset 64-byte aligned so the cursors never share a cache line):
//!
//! | offset | field |
//! |---|---|
//! | 0 | magic `LNRG` (u32) |
//! | 4 | layout version (u32) |
//! | 8 | data capacity in bytes (u64, power of two) |
//! | 64 | producer cursor `head` (atomic u64) |
//! | 128 | consumer cursor `tail` (atomic u64) |
//! | 192 | data |
//!
//! Attaching validates magic, version and size; any other layout is rejected.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;
use std::ptr;
use std::sync::Arc;
#[cfg(all(any(target_os = "linux", target_os = "android"), target_endian = "little"))]
use std::sync::atomic::AtomicU32;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use memmap2::MmapMut;

const MAGIC: [u8; 4] = *b"LNRG";
/// The only layout this build understands.
pub const LAYOUT_VERSION: u32 = 1;
/// Consumer-sleeping hint inside reserved header bytes `16..64` (0 = awake, 1 = waiting on futex).
/// Zero-initialized by existing producers, keeping binary compatibility with `LAYOUT_VERSION = 1`.
#[cfg(all(any(target_os = "linux", target_os = "android"), target_endian = "little"))]
const WAITERS_OFFSET: usize = 16;
const HEAD_OFFSET: usize = 64;
const TAIL_OFFSET: usize = 128;
/// Start of the data area inside the mapping.
pub const DATA_OFFSET: usize = 192;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RingError {
    NotPowerOfTwo,
    BadMagic,
    UnsupportedLayout(u32),
    SizeMismatch { expected: usize, actual: usize },
    Io(io::ErrorKind),
}

impl From<io::Error> for RingError {
    fn from(e: io::Error) -> Self {
        Self::Io(e.kind())
    }
}

/// Total mapping length for a ring with `capacity` data bytes.
pub fn region_len(capacity: usize) -> usize {
    DATA_OFFSET + capacity
}

/// One mapped ring. Hand it to exactly one side with [`RingRegion::into_producer`] or
/// [`RingRegion::into_consumer`], or [`RingRegion::split`] it inside one process.
pub struct RingRegion {
    _map: MmapMut,
    base: *mut u8,
    capacity: usize,
}

// SAFETY: `base` points into `_map`, which is owned by the region and never remapped. All shared
// accesses go through the atomic cursors and the SPSC protocol: the producer only writes bytes in
// `[head, tail + capacity)` and the consumer only reads bytes in `[tail, head)`.
unsafe impl Send for RingRegion {}
// SAFETY: see `Send`; `&RingRegion` only exposes the cursor protocol.
unsafe impl Sync for RingRegion {}

impl RingRegion {
    /// A fresh in-process mapping with the shared layout.
    pub fn anonymous(capacity: usize) -> Result<Self, RingError> {
        check_capacity(capacity)?;
        let map = MmapMut::map_anon(region_len(capacity))?;
        Ok(Self::initialize(map, capacity))
    }

    /// Create the ring in a new file at `path` (which must not exist yet). The peer maps the same
    /// file by path with [`RingRegion::attach_file`].
    pub fn create_file(path: &Path, capacity: usize) -> Result<Self, RingError> {
        check_capacity(capacity)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)?;
        file.set_len(region_len(capacity) as u64)?;
        // SAFETY: the file was just created and sized by us; the only other user is the ring
        // peer, which follows the ring protocol and never truncates it.
        let map = unsafe { MmapMut::map_mut(&file)? };
        Ok(Self::initialize(map, capacity))
    }

    /// Attach to a ring file created by the peer, validating its header.
    pub fn attach_file(path: &Path) -> Result<Self, RingError> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        Self::attach_open_file(&file)
    }

    fn attach_open_file(file: &File) -> Result<Self, RingError> {
        // SAFETY: the file holds a ring created by the peer, which never truncates it; the header
        // is validated before any cursor is used.
        let map = unsafe { MmapMut::map_mut(file)? };
        Self::attach_mapping(map)
    }

    /// Writes the header into a zero-filled mapping of `region_len(capacity)` bytes.
    fn initialize(mut map: MmapMut, capacity: usize) -> Self {
        map[0..4].copy_from_slice(&MAGIC);
        map[4..8].copy_from_slice(&LAYOUT_VERSION.to_le_bytes());
        map[8..16].copy_from_slice(&(capacity as u64).to_le_bytes());
        Self::wrap(map, capacity)
    }

    /// Adopt a mapping created by the peer, validating its header.
    pub fn attach_mapping(map: MmapMut) -> Result<Self, RingError> {
        if map.len() < DATA_OFFSET {
            return Err(RingError::SizeMismatch {
                expected: DATA_OFFSET,
                actual: map.len(),
            });
        }
        if map[0..4] != MAGIC {
            return Err(RingError::BadMagic);
        }
        let version = u32::from_le_bytes([map[4], map[5], map[6], map[7]]);
        if version != LAYOUT_VERSION {
            return Err(RingError::UnsupportedLayout(version));
        }
        let mut cap = [0u8; 8];
        cap.copy_from_slice(&map[8..16]);
        let capacity =
            usize::try_from(u64::from_le_bytes(cap)).map_err(|_| RingError::NotPowerOfTwo)?;
        check_capacity(capacity)?;
        if map.len() != region_len(capacity) {
            return Err(RingError::SizeMismatch {
                expected: region_len(capacity),
                actual: map.len(),
            });
        }
        Ok(Self::wrap(map, capacity))
    }

    fn wrap(mut map: MmapMut, capacity: usize) -> Self {
        let base = map.as_mut_ptr();
        Self {
            _map: map,
            base,
            capacity,
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    fn cursor(&self, offset: usize) -> &AtomicU64 {
        // SAFETY: mappings are page aligned and `offset` is a multiple of 8 inside the header, so
        // the pointer is valid and aligned for `AtomicU64` for as long as `self` lives. The cursor
        // words are only ever accessed atomically by both processes.
        unsafe { &*self.base.add(offset).cast::<AtomicU64>() }
    }

    fn head(&self) -> &AtomicU64 {
        self.cursor(HEAD_OFFSET)
    }

    fn tail(&self) -> &AtomicU64 {
        self.cursor(TAIL_OFFSET)
    }

    #[cfg(all(any(target_os = "linux", target_os = "android"), target_endian = "little"))]
    fn waiters(&self) -> &AtomicU32 {
        // SAFETY: `WAITERS_OFFSET` (16) is 4-byte aligned inside the reserved header space
        // (`16..64`), zero-initialized by all layout-v1 producers, and accessed only atomically.
        unsafe { &*self.base.add(WAITERS_OFFSET).cast::<AtomicU32>() }
    }

    #[cfg(all(any(target_os = "linux", target_os = "android"), target_endian = "little"))]
    fn head_wake_word(&self) -> &AtomicU32 {
        // SAFETY: on little-endian platforms the low 32 bits of the 64-byte-aligned `head`
        // cursor at `HEAD_OFFSET` are a valid 4-byte-aligned word for Linux `FUTEX_WAIT`/`WAKE`.
        unsafe { &*self.base.add(HEAD_OFFSET).cast::<AtomicU32>() }
    }

    fn wake_consumer(&self) {
        #[cfg(all(any(target_os = "linux", target_os = "android"), target_endian = "little"))]
        {
            // Pairs with the SeqCst fence in `Consumer::wait_for_data` so a sleeping consumer
            // cannot miss a write published right as it enters `FUTEX_WAIT`.
            std::sync::atomic::fence(Ordering::SeqCst);
            if self.waiters().load(Ordering::Relaxed) != 0 {
                let _ = rustix::thread::futex::wake(
                    self.head_wake_word(),
                    rustix::thread::futex::Flags::empty(),
                    1,
                );
            }
        }
    }

    /// Bytes currently queued, clamped so a misbehaving peer cannot push us out of bounds.
    fn used(&self, head: u64, tail: u64) -> usize {
        usize::try_from(head.wrapping_sub(tail))
            .unwrap_or(usize::MAX)
            .min(self.capacity)
    }

    fn write(&self, data: &[u8]) -> usize {
        let head = self.head().load(Ordering::Relaxed);
        let tail = self.tail().load(Ordering::Acquire);
        let n = data.len().min(self.capacity - self.used(head, tail));
        let start = (head as usize) & (self.capacity - 1);
        let first = n.min(self.capacity - start);
        // SAFETY: `start + first <= capacity` and `n - first <= capacity`, so both copies stay in
        // the data area. The consumer does not read `[head, head + n)` until `head` is published.
        unsafe {
            let data_area = self.base.add(DATA_OFFSET);
            ptr::copy_nonoverlapping(data.as_ptr(), data_area.add(start), first);
            ptr::copy_nonoverlapping(data.as_ptr().add(first), data_area, n - first);
        }
        self.head()
            .store(head.wrapping_add(n as u64), Ordering::Release);
        if n > 0 {
            self.wake_consumer();
        }
        n
    }

    fn read(&self, out: &mut [u8]) -> usize {
        let tail = self.tail().load(Ordering::Relaxed);
        let head = self.head().load(Ordering::Acquire);
        let n = out.len().min(self.used(head, tail));
        let start = (tail as usize) & (self.capacity - 1);
        let first = n.min(self.capacity - start);
        // SAFETY: bounds as in `write`; the producer does not overwrite `[tail, tail + n)` until
        // `tail` is published.
        unsafe {
            let data_area = self.base.add(DATA_OFFSET);
            ptr::copy_nonoverlapping(data_area.add(start), out.as_mut_ptr(), first);
            ptr::copy_nonoverlapping(data_area, out.as_mut_ptr().add(first), n - first);
        }
        self.tail()
            .store(tail.wrapping_add(n as u64), Ordering::Release);
        n
    }

    fn free(&self) -> usize {
        let head = self.head().load(Ordering::Relaxed);
        let tail = self.tail().load(Ordering::Acquire);
        self.capacity - self.used(head, tail)
    }

    fn available(&self) -> usize {
        let tail = self.tail().load(Ordering::Relaxed);
        let head = self.head().load(Ordering::Acquire);
        self.used(head, tail)
    }

    /// This process only writes.
    pub fn into_producer(self) -> Producer {
        Producer(Arc::new(self))
    }

    /// This process only reads.
    pub fn into_consumer(self) -> Consumer {
        Consumer(Arc::new(self))
    }

    /// Both halves in one process (tests, in-process relays).
    pub fn split(self) -> (Producer, Consumer) {
        let region = Arc::new(self);
        (Producer(region.clone()), Consumer(region))
    }
}

fn check_capacity(capacity: usize) -> Result<(), RingError> {
    if capacity == 0 || !capacity.is_power_of_two() {
        return Err(RingError::NotPowerOfTwo);
    }
    Ok(())
}

/// The writing half. Not `Clone`: SPSC has exactly one producer.
pub struct Producer(Arc<RingRegion>);

impl Producer {
    /// Write as many bytes as fit; returns how many were accepted.
    pub fn write(&self, data: &[u8]) -> usize {
        self.0.write(data)
    }

    /// Write the whole slice or nothing (fixed-size records).
    pub fn write_all(&self, data: &[u8]) -> bool {
        if self.0.free() < data.len() {
            return false;
        }
        self.0.write(data) == data.len()
    }

    pub fn free(&self) -> usize {
        self.0.free()
    }

    pub fn capacity(&self) -> usize {
        self.0.capacity()
    }
}

/// The reading half. Not `Clone`: SPSC has exactly one consumer.
pub struct Consumer(Arc<RingRegion>);

impl Consumer {
    /// Read up to `out.len()` bytes; returns how many were read.
    pub fn read(&self, out: &mut [u8]) -> usize {
        self.0.read(out)
    }

    /// Fill `out` completely or read nothing.
    pub fn read_exact(&self, out: &mut [u8]) -> bool {
        if self.0.available() < out.len() {
            return false;
        }
        self.0.read(out) == out.len()
    }

    pub fn available(&self) -> usize {
        self.0.available()
    }

    /// Wait until at least one byte is queued in the ring or `timeout` elapses.
    ///
    /// On Linux/Android this uses a shared cross-process futex on the ring's `head` word, so
    /// sleeping consumers wake in sub-millisecond time while consuming near-zero idle CPU.
    pub fn wait_for_data(&self, timeout: Duration) -> bool {
        if self.available() > 0 {
            return true;
        }
        if timeout.is_zero() {
            return false;
        }
        #[cfg(all(any(target_os = "linux", target_os = "android"), target_endian = "little"))]
        {
            let expected = self.0.head().load(Ordering::Acquire) as u32;
            self.0.waiters().store(1, Ordering::Relaxed);
            std::sync::atomic::fence(Ordering::SeqCst);
            if self.0.available() > 0 {
                self.0.waiters().store(0, Ordering::Relaxed);
                return true;
            }
            let ts = rustix::thread::futex::Timespec {
                tv_sec: timeout.as_secs().try_into().unwrap_or(i64::MAX),
                tv_nsec: i64::from(timeout.subsec_nanos()),
            };
            let _ = rustix::thread::futex::wait(
                self.0.head_wake_word(),
                rustix::thread::futex::Flags::empty(),
                expected,
                Some(&ts),
            );
            self.0.waiters().store(0, Ordering::Relaxed);
            self.available() > 0
        }
        #[cfg(not(all(any(target_os = "linux", target_os = "android"), target_endian = "little")))]
        {
            let deadline = std::time::Instant::now() + timeout;
            while self.available() == 0 {
                let now = std::time::Instant::now();
                if now >= deadline {
                    return false;
                }
                std::thread::sleep((deadline - now).min(Duration::from_millis(1)));
            }
            true
        }
    }
}

/// Safe `SO_PEERCRED` PID lookup for Unix domain sockets so `unsafe_code = "forbid"` crates
/// (such as `lunet-evdevd`) can classify connected clients by `/proc/<pid>`.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn unix_peer_pid(stream: &std::os::unix::net::UnixStream) -> Option<u32> {
    rustix::net::sockopt::socket_peercred(stream)
        .ok()
        .map(|cred| cred.pid.as_raw_nonzero().get() as u32)
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod memfd {
    use std::fs::File;
    use std::os::fd::OwnedFd;

    use memmap2::MmapMut;
    use rustix::fs::{MemfdFlags, ftruncate, memfd_create};

    use super::{RingError, RingRegion, check_capacity, region_len};

    impl RingRegion {
        /// Create the ring in a new `memfd`; the returned descriptor is what the guest attaches.
        pub fn create_memfd(name: &str, capacity: usize) -> Result<(Self, OwnedFd), RingError> {
            check_capacity(capacity)?;
            let fd = memfd_create(name, MemfdFlags::CLOEXEC).map_err(std::io::Error::from)?;
            ftruncate(&fd, region_len(capacity) as u64).map_err(std::io::Error::from)?;
            let file = File::from(fd);
            // SAFETY: the memfd was just created and sized by us; it is only shared with the guest
            // peer, which follows the ring protocol and never truncates it.
            let map = unsafe { MmapMut::map_mut(&file)? };
            Ok((Self::initialize(map, capacity), OwnedFd::from(file)))
        }

        /// Attach to a ring whose descriptor was received from the peer.
        pub fn attach_memfd(fd: OwnedFd) -> Result<Self, RingError> {
            let file = File::from(fd);
            // SAFETY: the descriptor is a ring memfd owned by the peer, which never truncates it;
            // the header is validated before any cursor is used.
            let map = unsafe { MmapMut::map_mut(&file)? };
            Self::attach_mapping(map)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn memfd_ring_attaches_through_a_duplicated_descriptor() {
            let (region, fd) = RingRegion::create_memfd("lunet-test", 64).expect("memfd");
            let peer = RingRegion::attach_memfd(fd.try_clone().expect("dup")).expect("attach");
            let producer = region.into_producer();
            let consumer = peer.into_consumer();
            assert!(producer.write_all(b"guest"));
            let mut out = [0u8; 5];
            assert!(consumer.read_exact(&mut out));
            assert_eq!(&out, b"guest");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_ring_is_shared_by_path() {
        let path = std::env::temp_dir().join(format!("lunet-ring-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let producer = RingRegion::create_file(&path, 64).expect("create").into_producer();
        let consumer = RingRegion::attach_file(&path).expect("attach").into_consumer();
        assert!(producer.write_all(b"pcm"));
        let mut out = [0u8; 3];
        assert!(consumer.read_exact(&mut out));
        assert_eq!(&out, b"pcm");
        assert!(RingRegion::create_file(&path, 64).is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn capacity_must_be_a_power_of_two() {
        assert_eq!(
            RingRegion::anonymous(0).err(),
            Some(RingError::NotPowerOfTwo)
        );
        assert_eq!(
            RingRegion::anonymous(48).err(),
            Some(RingError::NotPowerOfTwo)
        );
    }

    #[test]
    fn writes_wrap_around_the_data_area() {
        let (p, c) = RingRegion::anonymous(8).expect("ring").split();
        assert_eq!(p.write(b"abcdef"), 6);
        let mut out = [0u8; 4];
        assert_eq!(c.read(&mut out), 4);
        assert_eq!(&out, b"abcd");
        assert_eq!(p.write(b"ghijklmn"), 6);
        assert_eq!(p.free(), 0);
        let mut rest = [0u8; 8];
        assert_eq!(c.read(&mut rest), 8);
        assert_eq!(&rest, b"efghijkl");
    }

    #[test]
    fn write_all_and_read_exact_are_all_or_nothing() {
        let (p, c) = RingRegion::anonymous(8).expect("ring").split();
        assert!(p.write_all(b"12345"));
        assert!(!p.write_all(b"6789"));
        let mut out = [0u8; 6];
        assert!(!c.read_exact(&mut out));
        assert_eq!(c.available(), 5);
    }

    #[test]
    fn attach_rejects_foreign_or_other_layouts() {
        let zeroed = MmapMut::map_anon(region_len(64)).expect("map");
        assert_eq!(
            RingRegion::attach_mapping(zeroed).err(),
            Some(RingError::BadMagic)
        );

        let mut other = MmapMut::map_anon(region_len(64)).expect("map");
        other[0..4].copy_from_slice(&MAGIC);
        other[4..8].copy_from_slice(&2u32.to_le_bytes());
        other[8..16].copy_from_slice(&64u64.to_le_bytes());
        assert_eq!(
            RingRegion::attach_mapping(other).err(),
            Some(RingError::UnsupportedLayout(2))
        );

        let mut short = MmapMut::map_anon(region_len(32)).expect("map");
        short[0..4].copy_from_slice(&MAGIC);
        short[4..8].copy_from_slice(&LAYOUT_VERSION.to_le_bytes());
        short[8..16].copy_from_slice(&64u64.to_le_bytes());
        assert_eq!(
            RingRegion::attach_mapping(short).err(),
            Some(RingError::SizeMismatch {
                expected: region_len(64),
                actual: region_len(32)
            })
        );
    }

    #[test]
    fn streams_bytes_in_order_across_threads() {
        const TOTAL: usize = 1 << 20;
        let (p, c) = RingRegion::anonymous(256).expect("ring").split();
        let writer = std::thread::spawn(move || {
            let mut sent = 0usize;
            while sent < TOTAL {
                let chunk: Vec<u8> = (sent..(sent + 97).min(TOTAL)).map(|i| i as u8).collect();
                sent += p.write(&chunk);
            }
        });
        let mut received = 0usize;
        let mut buf = [0u8; 61];
        while received < TOTAL {
            let n = c.read(&mut buf);
            for (i, &b) in buf[..n].iter().enumerate() {
                assert_eq!(b, (received + i) as u8);
            }
            received += n;
        }
        writer.join().expect("writer");
    }

    #[test]
    fn wait_for_data_wakes_on_write_and_times_out_when_empty() {
        let (p, c) = RingRegion::anonymous(64).expect("ring").split();
        assert!(!c.wait_for_data(Duration::from_millis(5)));
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            assert!(p.write_all(b"hi"));
        });
        let started = std::time::Instant::now();
        assert!(c.wait_for_data(Duration::from_secs(1)));
        assert!(started.elapsed() < Duration::from_millis(250));
        let mut out = [0u8; 2];
        assert!(c.read_exact(&mut out));
        assert_eq!(&out, b"hi");
        t.join().expect("writer");
    }
}
