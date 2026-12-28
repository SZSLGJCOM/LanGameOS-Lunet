//! A single-producer / single-consumer lock-free byte ring.
//!
//! This models the shared-memory ring that carries input events and PCM audio across the
//! process boundary (app/bionic side <-> guest/glibc side). The real buffer lives in a `memfd`
//! mapped into both processes; here the backing store is a `Vec<AtomicU8>` so the exact same
//! monotonic head/tail arithmetic and acquire/release publication can run - and be tested with
//! real threads - without any `unsafe` (the crate forbids it).
//!
//! Ordering: the producer owns `head`, the consumer owns `tail`; each publishes its cursor with
//! `Release` and reads the peer's cursor with `Acquire`, which is the standard SPSC protocol.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

struct Ring {
    buf: Vec<AtomicU8>,
    mask: usize,
    head: AtomicUsize,
    tail: AtomicUsize,
}

impl Ring {
    fn capacity(&self) -> usize {
        self.buf.len()
    }

    fn write(&self, data: &[u8]) -> usize {
        let head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        let free = self.capacity() - head.wrapping_sub(tail);
        let n = data.len().min(free);
        for (i, &b) in data[..n].iter().enumerate() {
            self.buf[head.wrapping_add(i) & self.mask].store(b, Ordering::Relaxed);
        }
        self.head.store(head.wrapping_add(n), Ordering::Release);
        n
    }

    fn read(&self, out: &mut [u8]) -> usize {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        let avail = head.wrapping_sub(tail);
        let n = out.len().min(avail);
        for (i, slot) in out[..n].iter_mut().enumerate() {
            *slot = self.buf[tail.wrapping_add(i) & self.mask].load(Ordering::Relaxed);
        }
        self.tail.store(tail.wrapping_add(n), Ordering::Release);
        n
    }

    fn available(&self) -> usize {
        let head = self.head.load(Ordering::Acquire);
        let tail = self.tail.load(Ordering::Acquire);
        head.wrapping_sub(tail)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RingError {
    NotPowerOfTwo,
    Empty,
}

/// Create a producer/consumer pair over a ring of `capacity` bytes (must be a power of two).
pub fn channel(capacity: usize) -> Result<(Producer, Consumer), RingError> {
    if capacity == 0 || !capacity.is_power_of_two() {
        return Err(RingError::NotPowerOfTwo);
    }
    let mut buf = Vec::with_capacity(capacity);
    buf.resize_with(capacity, || AtomicU8::new(0));
    let ring = Arc::new(Ring {
        buf,
        mask: capacity - 1,
        head: AtomicUsize::new(0),
        tail: AtomicUsize::new(0),
    });
    Ok((Producer(ring.clone()), Consumer(ring)))
}

/// The writing half. Not `Clone`: SPSC has exactly one producer.
pub struct Producer(Arc<Ring>);

impl Producer {
    /// Write as many bytes as fit; returns how many were accepted.
    pub fn write(&self, data: &[u8]) -> usize {
        self.0.write(data)
    }

    /// Write the whole slice or nothing (useful for fixed-size records).
    pub fn write_all(&self, data: &[u8]) -> bool {
        if self.free() < data.len() {
            return false;
        }
        self.0.write(data) == data.len()
    }

    pub fn free(&self) -> usize {
        self.0.capacity() - self.0.available()
    }

    pub fn capacity(&self) -> usize {
        self.0.capacity()
    }
}

/// The reading half.
pub struct Consumer(Arc<Ring>);

impl Consumer {
    /// Read up to `out.len()` bytes; returns how many were produced.
    pub fn read(&self, out: &mut [u8]) -> usize {
        self.0.read(out)
    }

    /// Read exactly one fixed-size record, or `None` if fewer than `N` bytes are available.
    pub fn read_record<const N: usize>(&self) -> Option<[u8; N]> {
        if self.available() < N {
            return None;
        }
        let mut rec = [0u8; N];
        if self.0.read(&mut rec) == N {
            Some(rec)
        } else {
            None
        }
    }

    pub fn available(&self) -> usize {
        self.0.available()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_must_be_power_of_two() {
        assert_eq!(channel(0).err(), Some(RingError::NotPowerOfTwo));
        assert_eq!(channel(100).err(), Some(RingError::NotPowerOfTwo));
        assert!(channel(128).is_ok());
    }

    #[test]
    fn write_then_read_round_trips_and_wraps() {
        let (p, c) = channel(8).expect("ring");
        assert_eq!(p.write(b"abcd"), 4);
        let mut out = [0u8; 4];
        assert_eq!(c.read(&mut out), 4);
        assert_eq!(&out, b"abcd");
        // force a wrap across the end of the backing store
        assert_eq!(p.write(b"efghij"), 6);
        let mut out2 = [0u8; 6];
        assert_eq!(c.read(&mut out2), 6);
        assert_eq!(&out2, b"efghij");
    }

    #[test]
    fn write_is_bounded_by_free_space() {
        let (p, c) = channel(4).expect("ring");
        assert_eq!(p.write(b"xxxxxx"), 4); // only 4 fit
        assert_eq!(p.free(), 0);
        assert!(!p.write_all(b"y"));
        let mut out = [0u8; 4];
        assert_eq!(c.read(&mut out), 4);
        assert!(p.write_all(b"z")); // space freed
    }

    #[test]
    fn fixed_records_are_all_or_nothing() {
        let (p, c) = channel(16).expect("ring");
        assert!(c.read_record::<4>().is_none());
        assert!(p.write_all(&[1, 2, 3, 4]));
        assert_eq!(c.read_record::<4>(), Some([1, 2, 3, 4]));
    }

    #[test]
    fn concurrent_producer_consumer_transfer_is_ordered_and_complete() {
        let (p, c) = channel(64).expect("ring");
        const TOTAL: usize = 100_000;
        let producer = std::thread::spawn(move || {
            let mut sent = 0usize;
            while sent < TOTAL {
                let byte = [(sent & 0xff) as u8];
                if p.write(&byte) == 1 {
                    sent += 1;
                } else {
                    std::thread::yield_now();
                }
            }
        });
        let mut received = 0usize;
        while received < TOTAL {
            let mut b = [0u8; 1];
            if c.read(&mut b) == 1 {
                assert_eq!(
                    b[0],
                    (received & 0xff) as u8,
                    "byte {received} out of order"
                );
                received += 1;
            } else {
                std::thread::yield_now();
            }
        }
        producer.join().expect("producer thread");
        assert_eq!(received, TOTAL);
    }
}
