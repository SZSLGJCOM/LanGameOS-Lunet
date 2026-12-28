//! Host-side banner_ahb_v1 resource dispatch.
//!
//! Wire layout lives in crate::banner_ahb_v1. This module owns attach,
//! destroy, client EOF, fence reuse, permission and generation. It does not
//! advertise the Wayland global unless an independent guest producer can bind
//! it. A decode-only protocol model is not a completed compositor path.
//!
//! Handles must be a complete AHardwareBuffer received through the public
//! AHardwareBuffer_recvHandleFromUnixSocket API (or an equivalent complete
//! handle the host already owns). A ranked plane fd is rejected; invented
//! native_handle ints / createFromHandle guesses are not represented.

use crate::banner_ahb_v1::{AttachArgs, REQ_ATTACH, REQ_DESTROY};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandleKind {
    /// Public complete-AHB IPC succeeded (recvHandleFromUnixSocket).
    CompleteAhb,
    /// One plane fd from linux-dmabuf / export_share_fd. Not a full AHB.
    PlaneFdOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchError {
    AdvertiseDisabled,
    IncompleteHandle,
    NotOwner,
    BusyUnreleased,
    UnknownBuffer,
    InvalidOpcode,
    EmptySize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttachOffer {
    pub client_id: u32,
    pub buffer_id: u32,
    pub args: AttachArgs,
    pub handle: HandleKind,
    pub format: u32,
    pub usage: u32,
    pub acquire_fd_present: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BannerBuffer {
    pub client_id: u32,
    pub buffer_id: u32,
    pub width: u32,
    pub height: u32,
    pub stride_px: u32,
    pub format: u32,
    pub usage: u32,
    pub modifier: u64,
    pub acquire_fd_present: bool,
    pub release_signaled: bool,
    pub busy: bool,
    pub generation: u64,
    pub complete_handle: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct BannerStats {
    pub queued: u64,
    pub complete: u64,
    pub latch: u64,
    pub present_signal: u64,
    pub stale_callback: u64,
}

#[derive(Debug)]
pub struct BannerHost {
    advertise: bool,
    generation: u64,
    buffers: HashMap<(u32, u32), BannerBuffer>,
    stats: BannerStats,
    signaled_tokens: HashSet<u64>,
    latched_tokens: HashSet<u64>,
    next_token: u64,
}

impl Default for BannerHost {
    fn default() -> Self {
        Self {
            advertise: false,
            generation: 1,
            buffers: HashMap::new(),
            stats: BannerStats::default(),
            signaled_tokens: HashSet::new(),
            latched_tokens: HashSet::new(),
            next_token: 1,
        }
    }
}

impl BannerHost {
    pub fn new() -> Self {
        Self::default()
    }

    /// Advertise only when a real independent guest producer can bind the global.
    pub fn set_advertise_for_guest_producer(&mut self, producer_ready: bool) {
        self.advertise = producer_ready;
    }

    pub fn is_advertised(&self) -> bool {
        self.advertise
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn stats(&self) -> BannerStats {
        self.stats
    }

    pub fn buffer(&self, client_id: u32, buffer_id: u32) -> Option<&BannerBuffer> {
        self.buffers.get(&(client_id, buffer_id))
    }

    pub fn handle_request(&mut self, opcode: u32, offer: AttachOffer) -> Result<u64, DispatchError> {
        match opcode {
            REQ_DESTROY => {
                self.destroy(offer.client_id, offer.buffer_id)?;
                Ok(0)
            }
            REQ_ATTACH => self.attach(offer),
            _ => Err(DispatchError::InvalidOpcode),
        }
    }

    pub fn attach(&mut self, offer: AttachOffer) -> Result<u64, DispatchError> {
        if offer.args.width == 0 || offer.args.height == 0 {
            return Err(DispatchError::EmptySize);
        }
        if offer.handle != HandleKind::CompleteAhb {
            return Err(DispatchError::IncompleteHandle);
        }
        let key = (offer.client_id, offer.buffer_id);
        if self
            .buffers
            .get(&key)
            .is_some_and(|buf| buf.busy && !buf.release_signaled)
        {
            return Err(DispatchError::BusyUnreleased);
        }
        let token = self.next_token;
        self.next_token = self.next_token.saturating_add(1);
        self.buffers.insert(
            key,
            BannerBuffer {
                client_id: offer.client_id,
                buffer_id: offer.buffer_id,
                width: offer.args.width,
                height: offer.args.height,
                stride_px: offer.args.stride_px,
                format: offer.format,
                usage: offer.usage,
                modifier: offer.args.modifier(),
                acquire_fd_present: offer.acquire_fd_present,
                release_signaled: false,
                busy: true,
                generation: self.generation,
                complete_handle: true,
            },
        );
        self.stats.queued = self.stats.queued.saturating_add(1);
        Ok(token)
    }

    pub fn note_release(&mut self, client_id: u32, buffer_id: u32) -> Result<(), DispatchError> {
        let slot = self
            .buffers
            .get_mut(&(client_id, buffer_id))
            .ok_or(DispatchError::UnknownBuffer)?;
        slot.release_signaled = true;
        slot.busy = false;
        Ok(())
    }

    pub fn note_complete(&mut self, token_generation: u64) {
        if token_generation != self.generation {
            self.stats.stale_callback = self.stats.stale_callback.saturating_add(1);
            return;
        }
        self.stats.complete = self.stats.complete.saturating_add(1);
    }

    pub fn note_latch(&mut self, token: u64) {
        if !self.latched_tokens.insert(token) {
            return;
        }
        self.stats.latch = self.stats.latch.saturating_add(1);
    }

    /// Present-fence signal time, deduplicated by the apply token.
    pub fn note_present_signal(&mut self, token: u64) -> bool {
        if !self.signaled_tokens.insert(token) {
            return false;
        }
        self.stats.present_signal = self.stats.present_signal.saturating_add(1);
        true
    }

    pub fn destroy(&mut self, client_id: u32, buffer_id: u32) -> Result<(), DispatchError> {
        match self.buffers.get(&(client_id, buffer_id)) {
            None => Err(DispatchError::UnknownBuffer),
            Some(slot) if slot.client_id != client_id => Err(DispatchError::NotOwner),
            Some(_) => {
                self.buffers.remove(&(client_id, buffer_id));
                Ok(())
            }
        }
    }

    pub fn client_eof(&mut self, client_id: u32) {
        self.buffers.retain(|(cid, _), _| *cid != client_id);
    }

    pub fn stop(&mut self) {
        self.generation = self.generation.saturating_add(1);
        self.buffers.clear();
        self.signaled_tokens.clear();
        self.latched_tokens.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_args() -> AttachArgs {
        AttachArgs {
            width: 64,
            height: 64,
            stride_px: 64,
            modifier_hi: 0,
            modifier_lo: 0,
            image_count: 3,
        }
    }

    fn sample_offer(client: u32, buffer: u32, handle: HandleKind) -> AttachOffer {
        AttachOffer {
            client_id: client,
            buffer_id: buffer,
            args: sample_args(),
            handle,
            format: 1,
            usage: 0xb30,
            acquire_fd_present: true,
        }
    }

    #[test]
    fn advertise_stays_off_until_guest_producer_exists() {
        let mut host = BannerHost::new();
        assert!(!host.is_advertised());
        host.set_advertise_for_guest_producer(false);
        assert!(!host.is_advertised());
        host.set_advertise_for_guest_producer(true);
        assert!(host.is_advertised());
    }

    #[test]
    fn plane_fd_is_not_a_complete_ahb() {
        let mut host = BannerHost::new();
        let err = host
            .attach(sample_offer(1, 10, HandleKind::PlaneFdOnly))
            .unwrap_err();
        assert_eq!(err, DispatchError::IncompleteHandle);
        assert!(host.buffer(1, 10).is_none());
    }

    #[test]
    fn complete_attach_records_id_format_stride_modifier_usage_and_acquire() {
        let mut host = BannerHost::new();
        let token = host
            .attach(sample_offer(1, 10, HandleKind::CompleteAhb))
            .unwrap();
        assert_eq!(token, 1);
        let buf = host.buffer(1, 10).copied().unwrap();
        assert_eq!(buf.width, 64);
        assert_eq!(buf.stride_px, 64);
        assert_eq!(buf.format, 1);
        assert_eq!(buf.usage, 0xb30);
        assert_eq!(buf.modifier, 0);
        assert!(buf.acquire_fd_present);
        assert!(buf.complete_handle);
        assert!(buf.busy);
        assert!(!buf.release_signaled);
        assert_eq!(host.stats().queued, 1);
    }

    #[test]
    fn other_client_cannot_destroy() {
        let mut host = BannerHost::new();
        host.attach(sample_offer(1, 10, HandleKind::CompleteAhb))
            .unwrap();
        assert_eq!(
            host.destroy(2, 10).unwrap_err(),
            DispatchError::UnknownBuffer
        );
        assert!(host.buffer(1, 10).is_some());
    }

    #[test]
    fn no_reuse_before_release() {
        let mut host = BannerHost::new();
        host.attach(sample_offer(1, 10, HandleKind::CompleteAhb))
            .unwrap();
        assert_eq!(
            host.attach(sample_offer(1, 10, HandleKind::CompleteAhb))
                .unwrap_err(),
            DispatchError::BusyUnreleased
        );
        host.note_release(1, 10).unwrap();
        assert!(host
            .attach(sample_offer(1, 10, HandleKind::CompleteAhb))
            .is_ok());
    }

    #[test]
    fn eof_drops_only_that_client() {
        let mut host = BannerHost::new();
        host.attach(sample_offer(1, 10, HandleKind::CompleteAhb))
            .unwrap();
        host.attach(sample_offer(2, 10, HandleKind::CompleteAhb))
            .unwrap();
        host.client_eof(1);
        assert!(host.buffer(1, 10).is_none());
        assert!(host.buffer(2, 10).is_some());
    }

    #[test]
    fn stop_bumps_generation_and_late_complete_is_stale() {
        let mut host = BannerHost::new();
        host.attach(sample_offer(1, 10, HandleKind::CompleteAhb))
            .unwrap();
        let old_generation = host.generation();
        host.stop();
        assert_eq!(host.generation(), old_generation + 1);
        assert!(host.buffer(1, 10).is_none());
        host.note_complete(old_generation);
        assert_eq!(host.stats().stale_callback, 1);
        assert_eq!(host.stats().complete, 0);
        host.note_complete(host.generation());
        assert_eq!(host.stats().complete, 1);
    }

    #[test]
    fn present_signal_is_deduped_by_token() {
        let mut host = BannerHost::new();
        assert!(host.note_present_signal(7));
        assert!(!host.note_present_signal(7));
        assert!(host.note_present_signal(8));
        assert_eq!(host.stats().present_signal, 2);
        host.note_latch(7);
        host.note_latch(7);
        assert_eq!(host.stats().latch, 1);
    }

    #[test]
    fn invalid_opcode_is_rejected() {
        let mut host = BannerHost::new();
        assert_eq!(
            host.handle_request(99, sample_offer(1, 1, HandleKind::CompleteAhb))
                .unwrap_err(),
            DispatchError::InvalidOpcode
        );
        assert_eq!(REQ_ATTACH, 1);
        assert_eq!(REQ_DESTROY, 0);
    }
}
