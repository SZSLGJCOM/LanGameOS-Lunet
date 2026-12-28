//! Android hardware buffer ownership, CPU writes and pixel conversion.

use std::ffi::c_void;
use std::ptr;
use std::time::Instant;

use crate::present_cpu_stats::CpuStageSample;
use lunet_pc_runtime::present_transfer::PixelSwizzle;

pub const AHARDWAREBUFFER_USAGE_CPU_WRITE_OFTEN: u64 = 3 << 4;
pub(crate) type LockFn =
    unsafe extern "C" fn(*mut c_void, u64, i32, *const c_void, *mut *mut c_void) -> i32;
pub(crate) type UnlockFn = unsafe extern "C" fn(*mut c_void, *mut i32) -> i32;
pub(crate) type RefFn = unsafe extern "C" fn(*mut c_void);

/// Owns exactly one AHardwareBuffer reference, including during failed imports.
pub(crate) struct RetainedAhb {
    ptr: *mut c_void,
    release: RefFn,
}

impl RetainedAhb {
    /// # Safety
    /// Transfer an existing, non-null reference. No acquire is performed.
    pub(crate) unsafe fn from_owned(ptr: *mut c_void, release: RefFn) -> Self {
        Self { ptr, release }
    }

    /// # Safety
    /// The borrowed reference must remain live until acquire returns.
    pub(crate) unsafe fn acquire(ptr: *mut c_void, acquire: RefFn, release: RefFn) -> Self {
        unsafe { acquire(ptr) };
        Self { ptr, release }
    }

    pub(crate) fn as_ptr(&self) -> *mut c_void {
        self.ptr
    }
}

impl Drop for RetainedAhb {
    fn drop(&mut self) {
        unsafe { (self.release)(self.ptr) };
    }
}

/// # Safety
/// The buffer must be a live, CPU-writable BGRA allocation of `len` bytes.
/// Both functions must belong to the allocator that supplied the buffer.
/// A nonnegative read fence transfers to lock, including on lock failure.
pub(crate) unsafe fn write_locked_pixels(
    buf: *mut c_void,
    len: usize,
    lock: LockFn,
    unlock: UnlockFn,
    read_fence: i32,
    write: impl FnOnce(&mut [u8]) -> Result<CpuStageSample, String>,
) -> Result<CpuStageSample, String> {
    let mut vaddr = ptr::null_mut();
    let t_lock = Instant::now();
    let rc = unsafe {
        lock(
            buf,
            AHARDWAREBUFFER_USAGE_CPU_WRITE_OFTEN,
            read_fence,
            ptr::null(),
            &mut vaddr,
        )
    };
    let lock_us = u64::try_from(t_lock.elapsed().as_micros()).unwrap_or(u64::MAX);
    if rc != 0 {
        return Err(format!("AHardwareBuffer_lock failed rc={rc}"));
    }
    // No early return between a successful lock and unlock, even if mapping
    // or synchronizing the guest plane fails.
    let copied = if vaddr.is_null() {
        Err("AHardwareBuffer_lock returned no pixels".into())
    } else {
        // SAFETY: the lock grants exclusive write access for the described plane.
        let dst = unsafe { std::slice::from_raw_parts_mut(vaddr.cast::<u8>(), len) };
        write(dst)
    };
    // EGL and Vulkan consume these pixels immediately. Neither takes an
    // unlock fence, so wait for the write instead of leaking a fence fd.
    let t_unlock = Instant::now();
    let rc = unsafe { unlock(buf, ptr::null_mut()) };
    let unlock_us = u64::try_from(t_unlock.elapsed().as_micros()).unwrap_or(u64::MAX);
    if rc != 0 {
        return Err(format!("AHardwareBuffer_unlock failed rc={rc}"));
    }
    let mut sample = copied?;
    sample.ahb_lock_us = lock_us;
    sample.ahb_unlock_us = unlock_us;
    Ok(sample)
}

/// Interprets `LUNET_AHB_GPU_BLIT` without touching process environment (host-testable).
pub(crate) fn ahb_gpu_blit_probe_from_env(var: Option<&std::ffi::OsStr>) -> bool {
    match var {
        None => false,
        Some(v) => v == "1" || v.eq_ignore_ascii_case("true"),
    }
}

/// Change the next frame's path after eight consecutive slow blits. The
/// current GPU frame has already completed and must not be overwritten.
pub(crate) fn prefer_cpu(streak: &mut u8, gpu_us: u64, cpu_us: u64) -> bool {
    if gpu_us > cpu_us.saturating_add(cpu_us / 10) {
        *streak = streak.saturating_add(1);
    } else {
        *streak = 0;
    }
    *streak >= 8
}

/// Copy to BGRA, sampling the top-left pixel of each cell when downscaling.
/// Plane dimensions are (width, height, byte stride). A dma-buf's offset and
/// stride need not be word aligned, so borrow byte arrays rather than u32s.
pub(crate) fn blit_bgra(
    src: &[u8],
    (src_w, src_h, src_stride): (usize, usize, usize),
    dst: &mut [u8],
    (dst_w, dst_h, dst_stride): (usize, usize, usize),
    swizzle: PixelSwizzle,
    reduce: bool,
) -> Result<(), &'static str> {
    let src_row = src_w.checked_mul(4).ok_or("source width overflow")?;
    let dst_row = dst_w.checked_mul(4).ok_or("destination width overflow")?;
    if dst_w == 0
        || dst_h == 0
        || dst_w > src_w
        || dst_h > src_h
        || src_stride < src_row
        || dst_stride < dst_row
    {
        return Err("invalid blit geometry");
    }
    let fits = |rows: usize, stride: usize, row: usize, len: usize| {
        stride
            .checked_mul(rows - 1)
            .and_then(|n| n.checked_add(row))
            .is_some_and(|n| n <= len)
    };
    if !fits(src_h, src_stride, src_row, src.len()) || !fits(dst_h, dst_stride, dst_row, dst.len())
    {
        return Err("blit plane shorter than geometry");
    }
    let same_size = (src_w, src_h) == (dst_w, dst_h);
    if same_size && swizzle == PixelSwizzle::Bgra && src_stride == src_row && dst_stride == dst_row
    {
        let len = src_row * src_h;
        dst[..len].copy_from_slice(&src[..len]);
        return Ok(());
    }
    // Keep the byte conversion available for LUNET_COPY_REDUCE=0 comparisons.
    let convert = |pixel: [u8; 4]| {
        if !reduce {
            let [r, g, b, a] = swizzle.to_rgba(pixel);
            return [b, g, r, a];
        }
        let mut word = u32::from_le_bytes(pixel);
        if matches!(swizzle, PixelSwizzle::Rgba | PixelSwizzle::Rgbx) {
            word = (word & 0xff00_ff00) | ((word & 0xff) << 16) | ((word >> 16) & 0xff);
        }
        if matches!(swizzle, PixelSwizzle::Rgbx | PixelSwizzle::Bgrx) {
            word |= 0xff00_0000;
        }
        word.to_le_bytes()
    };
    for y in 0..dst_h {
        let sy = if same_size { y } else { y * src_h / dst_h };
        let input = &src[sy * src_stride..][..src_row];
        let output = &mut dst[y * dst_stride..][..dst_row];
        if same_size && swizzle == PixelSwizzle::Bgra {
            output.copy_from_slice(input);
            continue;
        }
        let (input, _) = input.as_chunks::<4>();
        let (output, _) = output.as_chunks_mut::<4>();
        if same_size {
            for (d, s) in output.iter_mut().zip(input) {
                *d = convert(*s);
            }
        } else {
            for (x, d) in output.iter_mut().enumerate() {
                *d = convert(input[x * src_w / dst_w]);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[derive(Default)]
    struct TestBuffer {
        pixel: [u8; 4],
        lock_rc: i32,
        lock_fence: i32,
        unlock_rc: i32,
        unlocks: usize,
        waited: bool,
        acquires: usize,
        releases: usize,
    }

    unsafe extern "C" fn lock(
        ptr: *mut c_void,
        usage: u64,
        fence: i32,
        rect: *const c_void,
        out: *mut *mut c_void,
    ) -> i32 {
        if usage != AHARDWAREBUFFER_USAGE_CPU_WRITE_OFTEN || !rect.is_null() {
            return -1;
        }
        let buffer = unsafe { &mut *ptr.cast::<TestBuffer>() };
        buffer.lock_fence = fence;
        unsafe { *out = buffer.pixel.as_mut_ptr().cast() };
        buffer.lock_rc
    }

    unsafe extern "C" fn unlock(ptr: *mut c_void, fence: *mut i32) -> i32 {
        let buffer = unsafe { &mut *ptr.cast::<TestBuffer>() };
        buffer.unlocks += 1;
        buffer.waited = fence.is_null();
        buffer.unlock_rc
    }

    unsafe extern "C" fn acquire(ptr: *mut c_void) {
        unsafe { (*ptr.cast::<TestBuffer>()).acquires += 1 };
    }

    unsafe extern "C" fn release(ptr: *mut c_void) {
        unsafe { (*ptr.cast::<TestBuffer>()).releases += 1 };
    }

    #[test]
    fn failed_copy_unlocks_before_releasing_the_allocation() {
        let mut buf = TestBuffer::default();
        let result = {
            let owned = unsafe { RetainedAhb::from_owned(ptr::from_mut(&mut buf).cast(), release) };
            let result =
                unsafe {
                    write_locked_pixels(owned.as_ptr(), 4, lock, unlock, -1, |_| {
                        Err("map failed".into())
                    })
                };
            assert_eq!(buf.lock_fence, -1);
            assert_eq!((buf.unlocks, buf.releases), (1, 0));
            assert!(buf.waited);
            result
        };
        assert_eq!(result.unwrap_err(), "map failed");
        assert_eq!((buf.acquires, buf.releases), (0, 1));
    }

    #[test]
    fn failed_lock_skips_unlock_and_failed_unlock_discards_sample() {
        for (lock_rc, unlock_rc, expected) in
            [(9, 0, "lock failed rc=9"), (0, 7, "unlock failed rc=7")]
        {
            let mut buf = TestBuffer {
                lock_rc,
                unlock_rc,
                ..Default::default()
            };
            let result = unsafe {
                write_locked_pixels(ptr::from_mut(&mut buf).cast(), 4, lock, unlock, 17, |dst| {
                    dst.fill(23);
                    Ok(CpuStageSample::default())
                })
            };
            assert!(result.unwrap_err().ends_with(expected));
            assert_eq!(buf.lock_fence, 17);
            assert_eq!(buf.unlocks, usize::from(lock_rc == 0));
            assert_eq!(buf.pixel, if lock_rc == 0 { [23; 4] } else { [0; 4] });
        }
    }

    #[test]
    fn pool_transfer_and_borrow_each_release_one_reference() {
        let mut buf = TestBuffer::default();
        let allocated = unsafe { RetainedAhb::from_owned(ptr::from_mut(&mut buf).cast(), release) };
        let pool_slot = allocated;
        assert_eq!((buf.acquires, buf.releases), (0, 0));
        let borrowed = unsafe { RetainedAhb::acquire(pool_slot.as_ptr(), acquire, release) };
        assert_eq!((buf.acquires, buf.releases), (1, 0));
        drop(pool_slot);
        assert_eq!(buf.releases, 1);
        drop(borrowed);
        assert_eq!(buf.releases, 2);
    }

    #[test]
    fn gpu_blit_probe_three_states_default_off() {
        assert!(
            !ahb_gpu_blit_probe_from_env(None),
            "unset must not probe GPU blit"
        );
        assert!(ahb_gpu_blit_probe_from_env(Some(OsStr::new("1"))));
        assert!(ahb_gpu_blit_probe_from_env(Some(OsStr::new("true"))));
        assert!(ahb_gpu_blit_probe_from_env(Some(OsStr::new("TRUE"))));
        assert!(!ahb_gpu_blit_probe_from_env(Some(OsStr::new("0"))));
        assert!(!ahb_gpu_blit_probe_from_env(Some(OsStr::new("false"))));
        assert!(!ahb_gpu_blit_probe_from_env(Some(OsStr::new("FALSE"))));
        assert!(
            !ahb_gpu_blit_probe_from_env(Some(OsStr::new("yes"))),
            "only 1/true enable the probe"
        );
    }

    #[test]
    fn fallback_requires_consecutive_frames_over_the_ten_percent_margin() {
        let mut streak = 0;
        for _ in 0..7 {
            assert!(!prefer_cpu(&mut streak, 111, 100));
        }
        assert!(!prefer_cpu(&mut streak, 110, 100));
        assert_eq!(streak, 0);
        for _ in 0..7 {
            assert!(!prefer_cpu(&mut streak, 111, 100));
        }
        assert!(prefer_cpu(&mut streak, 111, 100));
    }

    #[test]
    fn unaligned_rows_keep_padding_and_convert_every_channel_order() {
        let src = [0, 1, 2, 3, 4, 0xee, 5, 6, 7, 8];
        for (order, expected) in [
            (PixelSwizzle::Bgra, [1, 2, 3, 4, 0xaa, 5, 6, 7, 8]),
            (PixelSwizzle::Bgrx, [1, 2, 3, 255, 0xaa, 5, 6, 7, 255]),
            (PixelSwizzle::Rgba, [3, 2, 1, 4, 0xaa, 7, 6, 5, 8]),
            (PixelSwizzle::Rgbx, [3, 2, 1, 255, 0xaa, 7, 6, 5, 255]),
        ] {
            for reduce in [false, true] {
                let mut dst = [0xaa; 10];
                blit_bgra(
                    &src[1..],
                    (1, 2, 5),
                    &mut dst[1..],
                    (1, 2, 5),
                    order,
                    reduce,
                )
                .unwrap();
                assert_eq!(dst[0], 0xaa);
                assert_eq!(dst[1..], expected);
            }
        }
    }

    #[test]
    fn downscale_uses_source_stride_and_leaves_destination_padding() {
        let src: Vec<_> = (0..64u8).collect();
        for reduce in [false, true] {
            let mut dst = [0xee; 17];
            blit_bgra(
                &src[1..],
                (3, 4, 13),
                &mut dst,
                (2, 2, 9),
                PixelSwizzle::Rgbx,
                reduce,
            )
            .unwrap();
            assert_eq!(
                dst,
                [
                    3, 2, 1, 255, 7, 6, 5, 255, 0xee, 29, 28, 27, 255, 33, 32, 31, 255
                ]
            );
        }
    }

    #[test]
    fn short_or_overflowed_planes_leave_output_untouched() {
        let mut dst = [42; 16];
        for (src, target) in [
            ((2, 2, 9), (2, 2, 8)),
            ((2, 2, 8), (2, 2, 9)),
            ((2, 2, 8), (2, 2, 7)),
            ((2, 2, 8), (0, 0, 0)),
            ((2, 2, usize::MAX), (1, 2, 4)),
            ((1, 1, 4), (2, 2, 8)),
        ] {
            assert!(blit_bgra(&[1; 16], src, &mut dst, target, PixelSwizzle::Bgra, true).is_err());
            assert_eq!(dst, [42; 16]);
        }
        blit_bgra(
            &[1; 16],
            (2, 2, 8),
            &mut dst,
            (2, 2, 8),
            PixelSwizzle::Bgra,
            true,
        )
        .unwrap();
        assert_eq!(dst, [1; 16]);
    }
}
