use std::{net::SocketAddr, num::NonZeroU64, sync::Arc, time::{Duration, Instant}};

use lunet_stream_transport::{
    ConnectFailureKind, DirectQuicClientSession, DirectQuicStreamConnector, MediaFrameSink,
    SofaLinkClientIdentity, SofaLinkMediaRouteClass, SofaLinkMediaSubscriberId,
    StreamClientSession, StreamConnectRequest, StreamConnector, TransportError,
};
use tokio::{sync::watch, task::JoinHandle};

use crate::LunetPlaybackCapabilities;

struct ReceiveTask(JoinHandle<Result<(), TransportError>>);

impl Drop for ReceiveTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Material obtained through an explicitly authorized Nearby pairing/activity.
/// Importing this configuration does not create trust on the host. The host
/// still validates the client certificate, subscriber and activity authorization.
#[derive(Clone)]
pub struct LunetNearbyGrant {
    pub server_addr: SocketAddr,
    pub host_certificate_fingerprint: String,
    pub client_identity: SofaLinkClientIdentity,
    pub subscriber_id: SofaLinkMediaSubscriberId,
    pub download_limit_bps: Option<NonZeroU64>,
}

/// Direct QUIC with a pinned host certificate and client certificate authentication.
pub fn default_stream_connector() -> Arc<dyn StreamConnector> {
    Arc::new(DirectQuicStreamConnector)
}

/// Owns the Nearby direct receive path behind the `StreamConnector` boundary.
/// The supplied sink routes video and audio to their platform-specific consumers.
pub struct LunetNearbyReceiver {
    session: Arc<dyn StreamClientSession>,
    receive_task: Option<JoinHandle<Result<(), TransportError>>>,
    stop: watch::Sender<bool>,
}

/// A failed first-connect or subscribe. `cleanup_complete` is a local receipt only
/// and does not mean the host has released a remote session slot.
pub struct NearbyConnectFailure {
    pub error: TransportError,
    pub cleanup_complete: bool,
}


impl LunetNearbyReceiver {
    /// Historical public entry that still accepts a [`StreamConnector`].
    /// Timeout and cancel can drop the inner connect/subscribe future; this
    /// path cannot prove local cleanup. The Android first-connect retry path
    /// must use [`Self::connect_direct`] instead. Pairing continues to use
    /// [`default_stream_connector`].
    pub async fn connect(
        connector: &dyn StreamConnector,
        grant: LunetNearbyGrant,
        capabilities: &LunetPlaybackCapabilities,
        sink: Arc<dyn MediaFrameSink>,
        mut cancelled: watch::Receiver<bool>,
    ) -> Result<Self, TransportError> {
        let connect = connector.connect(StreamConnectRequest {
            server_addr: grant.server_addr,
            host_certificate_fingerprint: grant.host_certificate_fingerprint,
            client_identity: grant.client_identity,
        });
        let session = tokio::select! {
            biased;
            _ = wait_cancelled(&mut cancelled) => return Err(cancelled_error()),
            result = tokio::time::timeout(Duration::from_secs(10), connect) => {
                result.map_err(|_| TransportError::Connect {
                    kind: ConnectFailureKind::Timeout,
                    message: TransportError::Media("Lunet Nearby connection timed out".to_owned()).to_string(),
                })??
            }
        };
        session.configure_media_receive_target_cadence(capabilities.target().cadence());
        let subscription = capabilities.subscription(
            grant.subscriber_id,
            SofaLinkMediaRouteClass::LocalLan,
            grant.download_limit_bps,
        );
        let subscribe = session.subscribe_media_downstream(subscription, Duration::from_secs(5));
        let result = tokio::select! {
            biased;
            _ = wait_cancelled(&mut cancelled) => Err(cancelled_error()),
            result = subscribe => result,
        };
        if let Err(error) = result {
            session.close(b"Lunet Nearby subscription rejected or cancelled");
            return Err(error);
        }
        let mut media = ReceiveTask(session.spawn_media_frame_loop(sink));
        let owned_session = session.clone();
        let (stop, mut stopped) = watch::channel(false);
        let receive_task = tokio::spawn(async move {
            let result = tokio::select! {
                biased;
                _ = wait_cancelled(&mut stopped) => Ok(()),
                _ = wait_cancelled(&mut cancelled) => Ok(()),
                result = &mut media.0 => match result {
                    Ok(result) => result,
                    Err(error) => Err(TransportError::Media(format!("Lunet receive task failed: {error}"))),
                },
            };
            owned_session.close(b"Lunet Nearby receive owner stopped");
            // ReceiveTask also aborts if this supervisor itself is cancelled.
            media.0.abort();
            result
        });
        Ok(Self {
            session,
            receive_task: Some(receive_task),
            stop,
        })
    }

    /// Direct-QUIC first-connect entry used by the Android player.
    /// Cancel and the handshake deadline are observed inside
    /// [`DirectQuicClientSession::connect_cancellable`]; this future is always
    /// awaited so an outer `select!`/`timeout` cannot drop cleanup. `cleanup_complete`
    /// is `false` when local close/join/idle did not finish before `cleanup_deadline`.
    /// The existing 5s subscribe bound is further capped so cleanup still fits
    /// before `cleanup_deadline`.
    pub async fn connect_direct(
        grant: LunetNearbyGrant,
        capabilities: &LunetPlaybackCapabilities,
        sink: Arc<dyn MediaFrameSink>,
        cancelled: watch::Receiver<bool>,
        connect_deadline: Instant,
        cleanup_deadline: Instant,
    ) -> Result<Self, NearbyConnectFailure> {
        let request = StreamConnectRequest {
            server_addr: grant.server_addr,
            host_certificate_fingerprint: grant.host_certificate_fingerprint,
            client_identity: grant.client_identity,
        };
        let session = match DirectQuicClientSession::connect_cancellable(
            request,
            cancelled.clone(),
            connect_deadline,
            cleanup_deadline,
        )
        .await
        {
            Ok(session) => session,
            Err((error, cleanup_complete)) => {
                return Err(NearbyConnectFailure {
                    error,
                    cleanup_complete,
                });
            }
        };
        session.configure_media_receive_target_cadence(capabilities.target().cadence());
        let subscription = capabilities.subscription(
            grant.subscriber_id,
            SofaLinkMediaRouteClass::LocalLan,
            grant.download_limit_bps,
        );
        const SUBSCRIBE_CAP: Duration = Duration::from_secs(5);
        let now = Instant::now();
        let subscribe_budget = cleanup_deadline
            .checked_duration_since(now)
            .and_then(|left| left.checked_sub(DirectQuicClientSession::LOCAL_CLEANUP_CAP))
            .unwrap_or(Duration::ZERO);
        if subscribe_budget.is_zero() {
            let cleanup_complete = session.close_and_join(cleanup_deadline).await;
            return Err(NearbyConnectFailure {
                error: TransportError::Media("初连预算不足以完成媒体订阅".to_owned()),
                cleanup_complete,
            });
        }
        let subscribe_wait = subscribe_budget.min(SUBSCRIBE_CAP);
        let subscribe = session.subscribe_media_downstream(subscription, subscribe_wait);
        let mut cancel_watch = cancelled.clone();
        let result = tokio::select! {
            biased;
            _ = wait_cancelled(&mut cancel_watch) => Err(cancelled_error()),
            result = subscribe => result,
        };
        if let Err(error) = result {
            // The subscribe future may have been dropped on cancel; the session
            // is still owned here and cleanup is awaited before return.
            let cleanup_complete = session.close_and_join(cleanup_deadline).await;
            return Err(NearbyConnectFailure {
                error,
                cleanup_complete,
            });
        }
        let session = std::sync::Arc::new(session);
        let mut media = ReceiveTask(session.spawn_media_frame_loop(sink));
        let owned_session = session.clone();
        let (stop, mut stopped) = watch::channel(false);
        let mut cancelled = cancelled;
        let receive_task = tokio::spawn(async move {
            let result = tokio::select! {
                biased;
                _ = wait_cancelled(&mut stopped) => Ok(()),
                _ = wait_cancelled(&mut cancelled) => Ok(()),
                result = &mut media.0 => match result {
                    Ok(result) => result,
                    Err(error) => Err(TransportError::Media(format!("Lunet receive task failed: {error}"))),
                },
            };
            owned_session.close(b"Lunet Nearby receive owner stopped");
            // ReceiveTask also aborts if this supervisor itself is cancelled.
            media.0.abort();
            result
        });
        Ok(Self {
            session,
            receive_task: Some(receive_task),
            stop,
        })
    }

    pub fn transport(&self) -> &Arc<dyn StreamClientSession> {
        &self.session
    }

    pub async fn close(mut self) -> Result<(), TransportError> {
        let _ = self.stop.send(true);
        self.session.close(b"Lunet Surface or activity released");
        if let Some(mut task) = self.receive_task.take() {
            // Receive-task join bound, independent of
            // DirectQuicClientSession::LOCAL_CLEANUP_CAP (QUIC drain cap).
            // This 2s is not part of the first-connect drain adjustment.
            match tokio::time::timeout(Duration::from_secs(2), &mut task).await {
                Ok(result) => result.map_err(|error| TransportError::Media(error.to_string()))?,
                Err(_) => {
                    task.abort();
                    let _ = task.await;
                    Err(TransportError::Media(
                        "Lunet receive shutdown timed out".to_owned(),
                    ))
                }
            }
        } else {
            Ok(())
        }
    }
}

impl Drop for LunetNearbyReceiver {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        self.session.close(b"Lunet receive owner dropped");
        if let Some(task) = self.receive_task.take() {
            task.abort();
        }
    }
}

async fn wait_cancelled(cancelled: &mut watch::Receiver<bool>) {
    loop {
        let already_cancelled = *cancelled.borrow_and_update();
        if already_cancelled || cancelled.changed().await.is_err() {
            return;
        }
    }
}

fn cancelled_error() -> TransportError {
    TransportError::Media("Lunet Nearby connection was cancelled".to_owned())
}
