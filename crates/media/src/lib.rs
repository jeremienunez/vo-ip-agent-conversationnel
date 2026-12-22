//! Media relay: joins the RTP streams of two call legs and measures their
//! quality.
//!
//! The RTP sockets, the jitter handling and the codecs belong to `rvoip-sip`
//! (ADR-001). This crate decides how two legs are joined, keeps the relay
//! alive for the duration of the call and turns its statistics into metrics.

use std::sync::Arc;
use std::time::Duration;

use dashmap::DashMap;
use rvoip_sip::{BridgeHandle, SessionId, UnifiedCoordinator};
use serde::Serialize;
use tokio::sync::watch;
use tokio::time::{self, MissedTickBehavior};
use tracing::{debug, info, instrument, warn};
use uuid::Uuid;

use voip_common::{Metrics, Result, VoipError};

/// How often the relay samples the quality of its sessions.
const SAMPLE_INTERVAL: Duration = Duration::from_secs(2);

/// Quality of the media received by the relay from one party.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct LegQuality {
    pub packets_received: u64,
    pub packets_sent: u64,
    pub packets_lost: u64,
    pub packet_loss_percent: f64,
    pub jitter_ms: f64,
    /// Mean Opinion Score, when enough media flowed to estimate it.
    pub mos: Option<f64>,
}

/// Quality of both directions of a call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct SessionQuality {
    pub caller: LegQuality,
    pub callee: LegQuality,
}

impl SessionQuality {
    /// `None` when no media was received: silence is not a perfect line.
    fn measured(self) -> Option<Self> {
        (self.caller.packets_received + self.callee.packets_received > 0).then_some(self)
    }

    /// Worst packet loss of the two directions.
    pub fn packet_loss_percent(&self) -> f64 {
        self.caller
            .packet_loss_percent
            .max(self.callee.packet_loss_percent)
    }

    /// Worst jitter of the two directions.
    pub fn jitter_ms(&self) -> f64 {
        self.caller.jitter_ms.max(self.callee.jitter_ms)
    }

    /// Worst MOS of the two directions.
    pub fn mos(&self) -> Option<f64> {
        match (self.caller.mos, self.callee.mos) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

struct MediaSession {
    caller: SessionId,
    callee: SessionId,
    quality: SessionQuality,
    /// Dropping the handle stops the relay.
    _bridge: BridgeHandle,
}

struct RelayMetrics {
    active: prometheus::Gauge,
    packet_loss: prometheus::Histogram,
    jitter: prometheus::Histogram,
}

/// Owns every RTP bridge of the process.
pub struct MediaRelay {
    coordinator: Arc<UnifiedCoordinator>,
    sessions: DashMap<Uuid, MediaSession>,
    metrics: RelayMetrics,
    stop_tx: watch::Sender<bool>,
}

impl MediaRelay {
    /// Build a relay on top of the SIP stack that owns the RTP sockets.
    pub fn new(coordinator: Arc<UnifiedCoordinator>, metrics: &Metrics) -> Self {
        let (stop_tx, _rx) = watch::channel(false);
        Self {
            coordinator,
            sessions: DashMap::new(),
            metrics: RelayMetrics {
                active: metrics
                    .register_gauge("voip_media_sessions_active", "RTP relays currently running"),
                packet_loss: metrics.register_histogram_with_buckets(
                    "voip_rtp_packet_loss_ratio",
                    "Share of RTP packets lost, per call and per direction (0 to 1)",
                    &[0.0, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5],
                ),
                jitter: metrics.register_histogram_with_buckets(
                    "voip_rtp_jitter_seconds",
                    "RTP interarrival jitter, per call and per direction",
                    &[0.001, 0.005, 0.01, 0.02, 0.03, 0.05, 0.1, 0.2],
                ),
            },
            stop_tx,
        }
    }

    /// Join the media of two answered legs under the identifier `call_id`.
    ///
    /// Packets are forwarded untouched when both legs negotiated the same
    /// codec, and transcoded otherwise.
    #[instrument(name = "media.start", skip_all, fields(%call_id))]
    pub async fn start(&self, call_id: Uuid, caller: &SessionId, callee: &SessionId) -> Result<()> {
        use rvoip_sip::BridgeMode;

        let bridge = match self
            .coordinator
            .bridge_with_mode(caller, callee, BridgeMode::Relay)
            .await
        {
            Ok(bridge) => bridge,
            Err(relay_error) => {
                debug!(%relay_error, "plain relay refused, transcoding instead");
                self.coordinator
                    .bridge_with_mode(caller, callee, BridgeMode::Transcode)
                    .await
                    .map_err(|e| VoipError::Media(e.to_string()))?
            }
        };

        self.sessions.insert(
            call_id,
            MediaSession {
                caller: caller.clone(),
                callee: callee.clone(),
                quality: SessionQuality::default(),
                _bridge: bridge,
            },
        );
        self.metrics.active.set(self.sessions.len() as f64);
        info!("media relay started");
        Ok(())
    }

    /// Stop relaying `call_id` and return its last known quality.
    ///
    /// The statistics disappear with the SIP sessions, so this returns the
    /// last sample when the legs are already gone.
    #[instrument(name = "media.stop", skip_all, fields(%call_id))]
    pub async fn stop_session(&self, call_id: Uuid) -> Option<SessionQuality> {
        self.sample(call_id).await;
        let (_, session) = self.sessions.remove(&call_id)?;
        self.metrics.active.set(self.sessions.len() as f64);
        let quality = session.quality;
        for leg in [quality.caller, quality.callee] {
            if leg.packets_received > 0 {
                self.metrics
                    .packet_loss
                    .observe(leg.packet_loss_percent / 100.0);
                self.metrics.jitter.observe(leg.jitter_ms / 1000.0);
            }
        }
        info!("media relay stopped");
        quality.measured()
    }

    /// Quality of a live call, once media has been received.
    pub async fn quality(&self, call_id: Uuid) -> Option<SessionQuality> {
        self.sample(call_id).await;
        self.sessions
            .get(&call_id)
            .and_then(|session| session.quality.measured())
    }

    /// Number of calls being relayed.
    pub fn active_sessions(&self) -> usize {
        self.sessions.len()
    }

    /// Sample the quality of every session until [`Self::stop`] is called.
    pub async fn supervise(&self) {
        let mut stop_rx = self.stop_tx.subscribe();
        let mut ticker = time::interval(SAMPLE_INTERVAL);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    let calls: Vec<Uuid> = self.sessions.iter().map(|entry| *entry.key()).collect();
                    for call_id in calls {
                        self.sample(call_id).await;
                    }
                }
                // The guard returned by `wait_for` must not outlive this block.
                () = async { drop(stop_rx.wait_for(|stop| *stop).await) } => break,
            }
        }
        if !self.sessions.is_empty() {
            warn!(
                sessions = self.sessions.len(),
                "media supervisor stopped with live sessions"
            );
        }
    }

    /// Request the supervision loop to stop.
    pub fn stop(&self) {
        self.stop_tx.send_replace(true);
    }

    async fn sample(&self, call_id: Uuid) {
        // Copy the identifiers out: a map guard must not be held across awaits.
        let Some((caller, callee)) = self
            .sessions
            .get(&call_id)
            .map(|session| (session.caller.clone(), session.callee.clone()))
        else {
            return;
        };
        let caller = self.leg_quality(&caller).await;
        let callee = self.leg_quality(&callee).await;
        if let Some(mut session) = self.sessions.get_mut(&call_id) {
            if let Some(quality) = caller {
                session.quality.caller = quality;
            }
            if let Some(quality) = callee {
                session.quality.callee = quality;
            }
        }
    }

    async fn leg_quality(&self, leg: &SessionId) -> Option<LegQuality> {
        let stats = self.coordinator.media_quality(leg).await?;
        Some(LegQuality {
            packets_received: stats.packets_received,
            packets_sent: stats.packets_sent,
            packets_lost: stats.packets_lost,
            packet_loss_percent: f64::from(stats.packet_loss_percent),
            jitter_ms: f64::from(stats.jitter_ms),
            mos: stats.mos.map(f64::from),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leg(loss: f64, jitter: f64, mos: Option<f64>) -> LegQuality {
        LegQuality {
            packet_loss_percent: loss,
            jitter_ms: jitter,
            mos,
            ..Default::default()
        }
    }

    #[test]
    fn a_call_is_as_good_as_its_worst_direction() {
        let quality = SessionQuality {
            caller: leg(0.5, 12.0, Some(4.3)),
            callee: leg(3.0, 4.0, Some(3.1)),
        };
        assert_eq!(quality.packet_loss_percent(), 3.0);
        assert_eq!(quality.jitter_ms(), 12.0);
        assert_eq!(quality.mos(), Some(3.1));
    }

    #[test]
    fn mos_is_unknown_until_one_direction_has_it() {
        assert_eq!(SessionQuality::default().mos(), None);
        let quality = SessionQuality {
            caller: leg(0.0, 0.0, None),
            callee: leg(0.0, 0.0, Some(4.0)),
        };
        assert_eq!(quality.mos(), Some(4.0));
    }
}
