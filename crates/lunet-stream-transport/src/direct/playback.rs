//! One authenticated connection's latest measured playback report. The network reader owns
//! ordering validation; the media sender selects the active video session. Consumption is
//! destructive so a slow/stopped receiver cannot repeatedly lower a host's bitrate.
use std::time::Instant;

use super::wire::{PLAYBACK_REPORT_MAX_AGE, PlaybackReceiveReport};
use crate::TransportError;

#[derive(Default)]
pub(super) struct PlaybackReportInbox {
    active_video_session: u64,
    previous: Option<PlaybackReceiveReport>,
    pending: Option<(PlaybackReceiveReport, Instant)>,
}

impl PlaybackReportInbox {
    pub fn set_video_session(&mut self, session_id: u64) {
        if self.active_video_session != session_id {
            self.active_video_session = session_id;
            self.pending = None;
        }
    }

    pub fn accept(
        &mut self,
        report: PlaybackReceiveReport,
        now: Instant,
    ) -> Result<(), TransportError> {
        report.validate()?;
        // A report for the previous video can still be in flight during reconfiguration.
        // It must not affect the new video, but is not a reason to disconnect that stream.
        if report.video_session_id != self.active_video_session {
            return Ok(());
        }
        report.validate_after(self.previous.as_ref())?;
        self.previous = Some(report);
        self.pending = Some((report, now));
        Ok(())
    }

    pub fn take(&mut self, now: Instant) -> Option<PlaybackReceiveReport> {
        self.pending.take().and_then(|(report, observed)| {
            (now.saturating_duration_since(observed) <= PLAYBACK_REPORT_MAX_AGE).then_some(report)
        })
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn sample(sequence: u64) -> PlaybackReceiveReport {
        PlaybackReceiveReport {
            video_session_id: 7,
            sequence,
            submitted_frames: 12,
            decoded_frames: 10,
            presented_frames: 8,
            queue_pressure_dropped_frames: 2,
            presentation_dropped_frames: 1,
            decode_faults: 0,
            decode_fps_x100: Some(6_000),
            present_fps_x100: None,
            target_fps: 60,
            decoded_visible_size: Some((1280, 720)),
            present_timing: None,
        }
    }

    #[test]
    fn reports_are_latest_only_consumed_once_and_expire() {
        let mut inbox = PlaybackReportInbox::default();
        inbox.set_video_session(7);
        let now = Instant::now();
        inbox.accept(sample(1), now).unwrap();
        inbox.accept(sample(2), now).unwrap();
        assert_eq!(inbox.take(now), Some(sample(2)));
        assert_eq!(inbox.take(now), None);
        inbox.accept(sample(3), now).unwrap();
        assert_eq!(
            inbox.take(now + PLAYBACK_REPORT_MAX_AGE + Duration::from_nanos(1)),
            None
        );
        assert_eq!(
            inbox.accept(sample(3), now),
            Err(TransportError::Protocol),
            "taking/expiry must retain the ordering baseline"
        );
    }

    #[test]
    fn wrong_video_is_ignored_and_new_video_keeps_connection_sequence() {
        let mut inbox = PlaybackReportInbox::default();
        let now = Instant::now();
        inbox.accept(sample(1), now).unwrap();
        assert_eq!(inbox.take(now), None, "no video has been sent");
        inbox.set_video_session(7);
        inbox.accept(sample(3), now).unwrap();
        inbox.set_video_session(8);
        assert_eq!(
            inbox.take(now),
            None,
            "retired video pending report removed"
        );
        inbox.accept(sample(4), now).unwrap();
        assert_eq!(inbox.take(now), None);
        let next = PlaybackReceiveReport {
            video_session_id: 8,
            ..sample(4)
        };
        inbox.accept(next, now).unwrap();
        assert_eq!(inbox.take(now), Some(next));
        assert_eq!(
            inbox.accept(
                PlaybackReceiveReport {
                    sequence: 3,
                    ..next
                },
                now
            ),
            Err(TransportError::Protocol)
        );
        inbox.clear();
        assert_eq!(inbox.take(now), None);
    }
}
