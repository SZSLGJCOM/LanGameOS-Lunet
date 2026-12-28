//! Binds the Lunet Wayland socket in a runtime directory, serves clients for a few seconds and
//! reports how many toplevels were mapped. Used to check the full link (smithay + libxkbcommon)
//! on device: `wl_smoke <runtime-dir> [seconds] [--dump-last-frame <path>] [--verify-frames]`.
//!
//! `--dump-last-frame` keeps a copy of the newest committed toplevel buffer and writes it as an
//! uncompressed RGBA PNG on exit. shm buffers are read directly; dma-buf planes are read between
//! `DMA_BUF_IOCTL_SYNC` START and END.
//!
//! `--verify-frames` checks every committed frame and prints only a summary on exit: the buffer
//! is read twice inside the same read window (dma-buf: one SYNC START/END bracket) and the two
//! fingerprints must match; each frame must differ from the previous one; and the frame, cut
//! into horizontal bands, must have no all-zero band, background in the first and last band, and
//! a background band count within the range the rotating vkcube cube produces.

#[cfg(any(target_os = "linux", target_os = "android"))]
fn main() -> std::process::ExitCode {
    use std::path::PathBuf;
    use std::process::ExitCode;
    use std::time::{Duration, Instant};

    use lunet_wl_compositor::server::Server;
    use lunet_wl_compositor::socket::SocketPlan;

    let mut positional = Vec::new();
    let mut dump_path: Option<PathBuf> = None;
    let mut verify_frames = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--dump-last-frame" {
            let Some(path) = args.next() else {
                eprintln!("--dump-last-frame needs a path");
                return ExitCode::from(2);
            };
            dump_path = Some(PathBuf::from(path));
        } else if arg == "--verify-frames" {
            verify_frames = true;
        } else {
            positional.push(arg);
        }
    }
    let mut positional = positional.into_iter();
    let Some(dir) = positional.next().map(PathBuf::from) else {
        eprintln!(
            "usage: wl_smoke <runtime-dir> [seconds] [--dump-last-frame <path>] [--verify-frames]"
        );
        return ExitCode::from(2);
    };
    let seconds: u64 = positional.next().and_then(|s| s.parse().ok()).unwrap_or(5);
    let plan = match SocketPlan::new(&dir) {
        Ok(plan) => plan,
        Err(e) => {
            eprintln!("socket plan: {e:?}");
            return ExitCode::from(2);
        }
    };
    let mut server = match Server::bind(&plan) {
        Ok(server) => server,
        Err(e) => {
            eprintln!("bind: {e:?}");
            return ExitCode::FAILURE;
        }
    };
    println!("listening {}", plan.socket_path().display());
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut capture =
        (dump_path.is_some() || verify_frames).then(|| dump::Capture::new(verify_frames));
    while Instant::now() < deadline {
        if let Err(e) = server.dispatch() {
            eprintln!("dispatch: {e:?}");
            return ExitCode::FAILURE;
        }
        if let Some(capture) = capture.as_mut() {
            capture.poll(server.state());
        }
        server.wait_for_activity(deadline.saturating_duration_since(Instant::now()));
    }
    println!(
        "toplevels={} commits={}",
        server.state().toplevels().len(),
        server.state().commits()
    );
    if let Some(capture) = capture {
        return match capture.finish(dump_path.as_deref()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("wl_smoke capture: {e}");
                ExitCode::FAILURE
            }
        };
    }
    ExitCode::SUCCESS
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn main() {
    eprintln!("wl_smoke serves Wayland and only runs on Linux or Android");
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod dump {
    use std::cell::Cell;
    use std::path::Path;

    use lunet_wl_compositor::server::LunetCompositor;
    use smithay::backend::allocator::dmabuf::{DmabufMappingMode, DmabufSyncFlags};
    use smithay::backend::allocator::{Buffer as _, Fourcc, Modifier};
    use smithay::backend::renderer::utils::{CommitCounter, RendererSurfaceStateUserData};
    use smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer;
    use smithay::reexports::wayland_server::protocol::wl_shm;
    use smithay::wayland::compositor::with_states;
    use smithay::wayland::dmabuf::get_dmabuf;
    use smithay::wayland::shm::{BufferData, with_buffer_contents};

    /// One captured buffer as tightly packed top-down RGBA8888.
    pub struct Frame {
        pub width: u32,
        pub height: u32,
        pub rgba: Vec<u8>,
        pub source: &'static str,
        /// Second read taken inside the same read window, when frames are verified.
        pub reread: Option<Vec<u8>>,
    }

    /// Marker stored in the surface data map so each commit is copied once.
    struct DumpedCommit(Cell<Option<CommitCounter>>);

    #[derive(Default)]
    pub struct Capture {
        last: Option<Frame>,
        frames: u64,
        errors: u64,
        verify: Option<Verify>,
    }

    impl Capture {
        pub fn new(verify: bool) -> Self {
            Self {
                verify: verify.then(Verify::default),
                ..Self::default()
            }
        }

        /// Copy the current buffer of every toplevel whose commit counter moved since last poll.
        pub fn poll(&mut self, state: &LunetCompositor) {
            let reread = self.verify.is_some();
            for toplevel in state.toplevels() {
                let result = with_states(toplevel.wl_surface(), |states| {
                    let data = states.data_map.get::<RendererSurfaceStateUserData>()?;
                    let surface = data.lock().ok()?;
                    states
                        .data_map
                        .insert_if_missing(|| DumpedCommit(Cell::new(None)));
                    let seen = &states.data_map.get::<DumpedCommit>()?.0;
                    let commit = surface.current_commit();
                    if seen.get() == Some(commit) {
                        return None;
                    }
                    seen.set(Some(commit));
                    surface.buffer().map(|buffer| read_buffer(buffer, reread))
                });
                match result {
                    Some(Ok(mut frame)) => {
                        if let Some(verify) = self.verify.as_mut() {
                            verify.check(&frame);
                        }
                        frame.reread = None;
                        self.last = Some(frame);
                        self.frames += 1;
                    }
                    Some(Err(e)) => {
                        if self.errors == 0 {
                            eprintln!("dump-last-frame: unreadable buffer: {e}");
                        }
                        self.errors += 1;
                    }
                    None => {}
                }
            }
        }

        /// Print the verification summary, then write the newest frame (when a path is given)
        /// and print size, pixel ratios and the PNG SHA-256.
        pub fn finish(self, path: Option<&Path>) -> Result<(), String> {
            println!("dump_captured={} dump_errors={}", self.frames, self.errors);
            let verified = self.verify.as_ref().is_none_or(|verify| {
                verify.report(self.errors);
                verify.passed(self.errors)
            });
            let Some(path) = path else {
                return if verified {
                    Ok(())
                } else {
                    Err("frame verification failed".into())
                };
            };
            let frame = self.last.ok_or("no toplevel buffer was committed")?;
            let png = encode_png(frame.width, frame.height, &frame.rgba)?;
            std::fs::write(path, &png).map_err(|e| format!("write {}: {e}", path.display()))?;
            let (nonzero, nonblack) = pixel_ratios(&frame.rgba);
            println!(
                "dump source={} size={}x{} nonzero={:.4} nonblack={:.4} png={} bytes={} sha256={}",
                frame.source,
                frame.width,
                frame.height,
                nonzero,
                nonblack,
                path.display(),
                png.len(),
                hex(&sha256(&png))
            );
            if verified {
                Ok(())
            } else {
                Err("frame verification failed".into())
            }
        }
    }

    /// Horizontal bands each frame is cut into for the band check.
    pub const BANDS: usize = 20;
    /// Accepted number of all-background bands. The 500x500 shm reference frame
    /// (`m1-integ12g-last-frame.png`) has 6 of 20 (`BBBBccccccccccccccBB`); the spinning cube
    /// changes its vertical extent, so the cube must cover at least 8 bands and leave at least 2.
    pub const BACKGROUND_BANDS: std::ops::RangeInclusive<usize> = 2..=12;

    /// Band classification of one frame.
    #[derive(Debug, PartialEq, Eq)]
    pub struct Bands {
        /// Bands whose every pixel has zero RGB (memory the GPU never wrote).
        pub zero: usize,
        /// Bands whose every pixel equals the background colour (the top-left pixel).
        pub background: usize,
        /// Whether the first and the last band are background.
        pub edges_background: bool,
    }

    /// Cut a packed RGBA frame into `bands` row ranges and classify each one.
    pub fn bands(rgba: &[u8], width: usize, height: usize, bands: usize) -> Bands {
        let row = width * 4;
        let bands = bands.clamp(1, height.max(1));
        let background: [u8; 3] = rgba
            .get(..3)
            .and_then(|px| px.try_into().ok())
            .unwrap_or([0; 3]);
        let mut kinds = Vec::with_capacity(bands);
        for band in 0..bands {
            let rows = band * height / bands..(band + 1) * height / bands;
            let bytes = &rgba[rows.start * row..rows.end * row];
            let pixels = bytes.as_chunks::<4>().0;
            let zero = pixels.iter().all(|px| px[..3] == [0, 0, 0]);
            let bg = pixels.iter().all(|px| px[..3] == background);
            kinds.push((zero, bg));
        }
        Bands {
            zero: kinds.iter().filter(|k| k.0).count(),
            background: kinds.iter().filter(|k| k.1).count(),
            edges_background: kinds.first().is_some_and(|k| k.1)
                && kinds.last().is_some_and(|k| k.1),
        }
    }

    /// 64-bit FNV-1a frame fingerprint.
    pub fn fnv1a(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
            (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
        })
    }

    /// Per-frame checks, accumulated into counters for the exit summary.
    #[derive(Default)]
    pub struct Verify {
        previous: Option<u64>,
        frames: u64,
        reread_mismatch: u64,
        repeated: u64,
        zero_band_frames: u64,
        edge_failures: u64,
        background_out_of_range: u64,
        background_min: Option<usize>,
        background_max: Option<usize>,
        first_failure: Option<String>,
    }

    impl Verify {
        pub fn check(&mut self, frame: &Frame) {
            self.frames += 1;
            let n = self.frames;
            let fingerprint = fnv1a(&frame.rgba);
            let mut failures = Vec::new();
            if frame.reread.as_deref() != Some(frame.rgba.as_slice()) {
                self.reread_mismatch += 1;
                failures.push("reread differs");
            }
            if self.previous == Some(fingerprint) {
                self.repeated += 1;
                failures.push("same as previous frame");
            }
            self.previous = Some(fingerprint);
            let b = bands(
                &frame.rgba,
                frame.width as usize,
                frame.height as usize,
                BANDS,
            );
            if b.zero > 0 {
                self.zero_band_frames += 1;
                failures.push("all-zero band");
            }
            if !b.edges_background {
                self.edge_failures += 1;
                failures.push("first/last band not background");
            }
            if !BACKGROUND_BANDS.contains(&b.background) {
                self.background_out_of_range += 1;
                failures.push("background band count out of range");
            }
            self.background_min = Some(
                self.background_min
                    .map_or(b.background, |m| m.min(b.background)),
            );
            self.background_max = Some(
                self.background_max
                    .map_or(b.background, |m| m.max(b.background)),
            );
            if !failures.is_empty() && self.first_failure.is_none() {
                self.first_failure = Some(format!(
                    "frame {n} ({}, fnv {fingerprint:016x}, bands zero={} background={}): {}",
                    frame.source,
                    b.zero,
                    b.background,
                    failures.join(", ")
                ));
            }
        }

        pub fn passed(&self, errors: u64) -> bool {
            self.frames > 0
                && errors == 0
                && self.reread_mismatch == 0
                && self.repeated == 0
                && self.zero_band_frames == 0
                && self.edge_failures == 0
                && self.background_out_of_range == 0
        }

        fn report(&self, errors: u64) {
            println!(
                "verify frames={} errors={} reread_mismatch={} repeated={} zero_band_frames={} \
                 edge_failures={} background_out_of_range={} background_bands={}..={} of {} \
                 (accepted {}..={}) pass={}",
                self.frames,
                errors,
                self.reread_mismatch,
                self.repeated,
                self.zero_band_frames,
                self.edge_failures,
                self.background_out_of_range,
                self.background_min.unwrap_or(0),
                self.background_max.unwrap_or(0),
                BANDS,
                BACKGROUND_BANDS.start(),
                BACKGROUND_BANDS.end(),
                self.passed(errors)
            );
            if let Some(first) = &self.first_failure {
                println!("verify first_failure: {first}");
            }
        }
    }

    fn read_buffer(buffer: &WlBuffer, reread: bool) -> Result<Frame, String> {
        if let Ok(dmabuf) = get_dmabuf(buffer) {
            return read_dmabuf(dmabuf, reread);
        }
        match with_buffer_contents(buffer, |ptr, len, data| read_shm(ptr, len, data, reread)) {
            Ok(frame) => frame,
            Err(e) => Err(format!("neither dma-buf nor shm: {e:?}")),
        }
    }

    fn read_shm(
        ptr: *const u8,
        len: usize,
        data: BufferData,
        reread: bool,
    ) -> Result<Frame, String> {
        let opaque = match data.format {
            wl_shm::Format::Xrgb8888 => true,
            wl_shm::Format::Argb8888 => false,
            other => return Err(format!("unsupported shm format {other:?}")),
        };
        let dims = (
            usize::try_from(data.width),
            usize::try_from(data.height),
            usize::try_from(data.stride),
            usize::try_from(data.offset),
        );
        let (Ok(w), Ok(h), Ok(stride), Ok(offset)) = dims else {
            return Err("negative shm geometry".into());
        };
        if offset > len {
            return Err("shm offset past the pool".into());
        }
        // SAFETY: smithay maps the client's shm pool for the duration of the
        // `with_buffer_contents` closure that calls this; `ptr..ptr+len` is that mapping.
        let pool = unsafe { std::slice::from_raw_parts(ptr, len) };
        let rgba = to_rgba(&pool[offset..], w, h, stride, opaque, false)?;
        let reread = reread
            .then(|| to_rgba(&pool[offset..], w, h, stride, opaque, false))
            .transpose()?;
        Ok(Frame {
            width: w as u32,
            height: h as u32,
            rgba,
            source: "shm",
            reread,
        })
    }

    fn read_dmabuf(
        dmabuf: &smithay::backend::allocator::dmabuf::Dmabuf,
        reread: bool,
    ) -> Result<Frame, String> {
        let format = dmabuf.format();
        let (opaque, bgr) = match format.code {
            Fourcc::Xrgb8888 => (true, false),
            Fourcc::Argb8888 => (false, false),
            Fourcc::Xbgr8888 => (true, true),
            Fourcc::Abgr8888 => (false, true),
            other => return Err(format!("unsupported dma-buf format {other:?}")),
        };
        if format.modifier != Modifier::Linear || dmabuf.num_planes() != 1 {
            return Err(format!(
                "dma-buf is not single-plane linear (modifier {:?}, planes {})",
                format.modifier,
                dmabuf.num_planes()
            ));
        }
        let w = dmabuf.width() as usize;
        let h = dmabuf.height() as usize;
        let stride = dmabuf.strides().next().unwrap_or(0) as usize;
        // `map_plane` maps from the plane offset, so rows start at the mapping base.
        let mapping = dmabuf
            .map_plane(0, DmabufMappingMode::READ)
            .map_err(|e| format!("dma-buf mmap: {e}"))?;
        // Never trust HOST_COHERENT: bracket every CPU read with DMA_BUF_IOCTL_SYNC.
        dmabuf
            .sync_plane(0, DmabufSyncFlags::START | DmabufSyncFlags::READ)
            .map_err(|e| format!("DMA_BUF_IOCTL_SYNC START: {e}"))?;
        // SAFETY: `mapping` is a live read mapping of `mapping.length()` bytes and stays mapped
        // until it is dropped after this block.
        let bytes =
            unsafe { std::slice::from_raw_parts(mapping.ptr() as *const u8, mapping.length()) };
        let rgba = to_rgba(bytes, w, h, stride, opaque, bgr);
        // The verification read happens before END, inside the same SYNC window.
        let second = reread.then(|| to_rgba(bytes, w, h, stride, opaque, bgr));
        let end = dmabuf.sync_plane(0, DmabufSyncFlags::END | DmabufSyncFlags::READ);
        drop(mapping);
        end.map_err(|e| format!("DMA_BUF_IOCTL_SYNC END: {e}"))?;
        Ok(Frame {
            width: w as u32,
            height: h as u32,
            rgba: rgba?,
            source: "dma-buf",
            reread: second.transpose()?,
        })
    }

    /// Little-endian `[A|X]RGB8888` (or `[A|X]BGR8888` when `bgr`) rows into packed RGBA.
    pub fn to_rgba(
        src: &[u8],
        width: usize,
        height: usize,
        stride: usize,
        opaque: bool,
        bgr: bool,
    ) -> Result<Vec<u8>, String> {
        if width == 0 || height == 0 {
            return Err("empty buffer".into());
        }
        if stride < width * 4 || src.len() < stride * (height - 1) + width * 4 {
            return Err(format!(
                "buffer too small: {}B for {width}x{height} stride {stride}",
                src.len()
            ));
        }
        let mut rgba = Vec::with_capacity(width * height * 4);
        for row in src.chunks(stride).take(height) {
            for px in row[..width * 4].as_chunks::<4>().0 {
                let (r, b) = if bgr { (px[0], px[2]) } else { (px[2], px[0]) };
                rgba.extend_from_slice(&[r, px[1], b, if opaque { 0xFF } else { px[3] }]);
            }
        }
        Ok(rgba)
    }

    /// (pixels with any non-zero byte, pixels with non-zero RGB) as fractions of all pixels.
    pub fn pixel_ratios(rgba: &[u8]) -> (f64, f64) {
        let total = (rgba.len() / 4).max(1) as f64;
        let mut nonzero = 0u64;
        let mut nonblack = 0u64;
        for px in rgba.as_chunks::<4>().0 {
            if px.iter().any(|&b| b != 0) {
                nonzero += 1;
            }
            if px[..3].iter().any(|&b| b != 0) {
                nonblack += 1;
            }
        }
        (nonzero as f64 / total, nonblack as f64 / total)
    }

    /// RGBA8 PNG with a zlib stream of stored (uncompressed) deflate blocks.
    pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
        let row = width as usize * 4;
        if row == 0 || rgba.len() != row * height as usize {
            return Err("rgba length does not match the frame size".into());
        }
        let mut raw = Vec::with_capacity((row + 1) * height as usize);
        for line in rgba.chunks_exact(row) {
            raw.push(0); // filter: none
            raw.extend_from_slice(line);
        }
        let mut zlib = Vec::with_capacity(raw.len() + raw.len() / 65535 * 5 + 11);
        zlib.extend_from_slice(&[0x78, 0x01]);
        let mut blocks = raw.chunks(65535).peekable();
        if blocks.peek().is_none() {
            zlib.extend_from_slice(&[1, 0, 0, 0xFF, 0xFF]);
        }
        while let Some(block) = blocks.next() {
            let len = block.len() as u16;
            zlib.push(u8::from(blocks.peek().is_none()));
            zlib.extend_from_slice(&len.to_le_bytes());
            zlib.extend_from_slice(&(!len).to_le_bytes());
            zlib.extend_from_slice(block);
        }
        zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA, deflate, adaptive, no interlace
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        for (kind, body) in [
            (b"IHDR", &ihdr[..]),
            (b"IDAT", &zlib[..]),
            (b"IEND", &[][..]),
        ] {
            png.extend_from_slice(&(body.len() as u32).to_be_bytes());
            let start = png.len();
            png.extend_from_slice(kind);
            png.extend_from_slice(body);
            let crc = crc32(&png[start..]);
            png.extend_from_slice(&crc.to_be_bytes());
        }
        Ok(png)
    }

    fn adler32(data: &[u8]) -> u32 {
        let (mut a, mut b) = (1u32, 0u32);
        for chunk in data.chunks(5552) {
            for &byte in chunk {
                a += u32::from(byte);
                b += a;
            }
            a %= 65521;
            b %= 65521;
        }
        (b << 16) | a
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &byte in data {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
            }
        }
        !crc
    }

    /// FIPS 180-4 SHA-256, so the dump can report its own hash without a new dependency.
    pub fn sha256(data: &[u8]) -> [u8; 32] {
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
            0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
            0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
            0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
            0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
            0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
            0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
            0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
            0xc67178f2,
        ];
        let mut h: [u32; 8] = [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
            0x5be0cd19,
        ];
        let mut msg = data.to_vec();
        msg.push(0x80);
        while msg.len() % 64 != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
        for block in msg.as_chunks::<64>().0 {
            let mut w = [0u32; 64];
            for (i, word) in block.as_chunks::<4>().0.iter().enumerate() {
                w[i] = u32::from_be_bytes(*word);
            }
            for i in 16..64 {
                let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
                let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
                w[i] = w[i - 16]
                    .wrapping_add(s0)
                    .wrapping_add(w[i - 7])
                    .wrapping_add(s1);
            }
            let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
            for i in 0..64 {
                let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
                let ch = (e & f) ^ (!e & g);
                let t1 = hh
                    .wrapping_add(s1)
                    .wrapping_add(ch)
                    .wrapping_add(K[i])
                    .wrapping_add(w[i]);
                let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
                let maj = (a & b) ^ (a & c) ^ (b & c);
                let t2 = s0.wrapping_add(maj);
                hh = g;
                g = f;
                f = e;
                e = d.wrapping_add(t1);
                d = c;
                c = b;
                b = a;
                a = t1.wrapping_add(t2);
            }
            for (slot, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
                *slot = slot.wrapping_add(v);
            }
        }
        let mut out = [0u8; 32];
        for (i, v) in h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
        }
        out
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "android")))]
mod tests {
    use super::dump::{BACKGROUND_BANDS, BANDS, Bands, Capture, Frame, Verify, bands, fnv1a};

    const BG: [u8; 4] = [51, 51, 51, 255];

    /// 10x20 frame of background with a cube colour covering rows `cube`.
    fn frame(cube: std::ops::Range<usize>, zero_rows: std::ops::Range<usize>) -> Vec<u8> {
        let mut rgba = Vec::new();
        for y in 0..20 {
            for _ in 0..10 {
                let px = if zero_rows.contains(&y) {
                    [0, 0, 0, 255]
                } else if cube.contains(&y) {
                    [9, 90, 99, 255]
                } else {
                    BG
                };
                rgba.extend_from_slice(&px);
            }
        }
        rgba
    }

    fn f(rgba: Vec<u8>, reread: Option<Vec<u8>>) -> Frame {
        Frame {
            width: 10,
            height: 20,
            rgba,
            source: "test",
            reread,
        }
    }

    #[test]
    fn band_profile_matches_the_reference_shape() {
        // Same shape as the shm reference: 4 background bands on top, 2 at the bottom.
        let rgba = frame(4..18, 0..0);
        assert_eq!(
            bands(&rgba, 10, 20, BANDS),
            Bands {
                zero: 0,
                background: 6,
                edges_background: true
            }
        );
        assert!(BACKGROUND_BANDS.contains(&6));
        assert_eq!(bands(&frame(4..18, 10..12), 10, 20, BANDS).zero, 2);
    }

    #[test]
    fn verify_flags_reread_repeat_zero_band_and_missing_cube() {
        let mut v = Verify::default();
        let a = frame(4..18, 0..0);
        v.check(&f(a.clone(), Some(a.clone())));
        let b = frame(3..17, 0..0);
        v.check(&f(b.clone(), Some(b.clone())));
        assert!(v.passed(0));
        v.check(&f(b.clone(), Some(b.clone()))); // repeated frame
        let torn = frame(3..17, 15..20);
        v.check(&f(torn.clone(), Some(a.clone()))); // reread mismatch + zero band + edge
        v.check(&f(frame(0..0, 0..0), Some(frame(0..0, 0..0)))); // no cube
        assert!(!v.passed(0));
    }

    #[test]
    fn capture_without_frames_fails_verification() {
        assert!(Capture::new(true).finish(None).is_err());
        assert!(Capture::new(false).finish(None).is_ok());
    }

    #[test]
    fn fnv1a_matches_reference_vectors() {
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
    }
}
