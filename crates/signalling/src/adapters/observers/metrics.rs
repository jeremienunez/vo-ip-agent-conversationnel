use voip_common::{Metrics, Result};
use voip_core::domain::{Call, LineQuality};
use voip_core::ports::{CallEvent, Notice, Observer};

/// Counts and measures the calls for Prometheus.
pub struct CallMetrics {
    active: prometheus::Gauge,
    talking: prometheus::Gauge,
    total: prometheus::CounterVec,
    setup: prometheus::Histogram,
    duration: prometheus::Histogram,
    loss: prometheus::Histogram,
    jitter: prometheus::Histogram,
}

impl CallMetrics {
    pub fn new(metrics: &Metrics) -> Result<Self> {
        Ok(Self {
            active: metrics.register_gauge("voip_calls_active_total", "Calls in progress")?,
            talking: metrics.register_gauge(
                "voip_media_sessions_active",
                "Calls whose audio goes through the relay",
            )?,
            total: metrics.register_counter_vec(
                "voip_calls_total",
                "Finished calls by outcome",
                &["outcome"],
            )?,
            setup: metrics.register_histogram_with_buckets(
                "voip_call_setup_duration_seconds",
                "Time between the call request and the answer, ringing included",
                &[0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 20.0, 30.0, 60.0],
            )?,
            duration: metrics.register_histogram_with_buckets(
                "voip_call_duration_seconds",
                "Conversation time of the answered calls",
                &[1.0, 10.0, 30.0, 60.0, 180.0, 600.0, 1800.0, 3600.0],
            )?,
            loss: metrics.register_histogram_with_buckets(
                "voip_rtp_packet_loss_ratio",
                "Share of the audio packets lost, one observation per direction of a call",
                &[0.0, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5],
            )?,
            jitter: metrics.register_histogram_with_buckets(
                "voip_rtp_jitter_seconds",
                "Jitter of the audio, one observation per direction of a call",
                &[0.001, 0.005, 0.01, 0.02, 0.03, 0.05, 0.1, 0.2],
            )?,
        })
    }

    fn finished(&self, call: &Call) {
        self.active.dec();
        self.total.with_label_values(&[call.outcome()]).inc();
        let (Some(answered), Some(ended)) = (call.answered_at, call.ended_at) else {
            return;
        };
        self.talking.dec();
        self.duration.observe((ended - answered).as_seconds_f64());
        if let Some(quality) = &call.quality {
            self.heard(&quality.caller);
            self.heard(&quality.callee);
        }
    }

    fn heard(&self, line: &LineQuality) {
        if line.packets_received > 0 {
            self.loss.observe(line.packet_loss_percent / 100.0);
            self.jitter.observe(line.jitter_ms / 1000.0);
        }
    }
}

impl Observer for CallMetrics {
    fn notify(&self, notice: &Notice) {
        let Notice::Call(event, call) = notice else {
            return;
        };
        match event {
            CallEvent::Started => self.active.inc(),
            CallEvent::Answered => {
                self.talking.inc();
                let setup = call.answered_at.unwrap_or(call.started_at) - call.started_at;
                self.setup.observe(setup.as_seconds_f64());
            }
            CallEvent::Ended | CallEvent::Failed => self.finished(call),
            CallEvent::Ringing | CallEvent::Held | CallEvent::Resumed | CallEvent::Transferred => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use time::OffsetDateTime;
    use uuid::Uuid;

    use voip_core::domain::{Address, CallOrigin, CallQuality};

    use super::*;

    #[test]
    fn calls_are_counted_by_outcome_and_measured() {
        let metrics = Metrics::new().unwrap();
        let observer = CallMetrics::new(&metrics).unwrap();
        let address = |user| Address::new(user, "pbx");
        let mut call = Call::new(
            Uuid::nil(),
            String::new(),
            address("alice"),
            address("bob"),
            CallOrigin::Phone,
        );
        let notify =
            |event, call: &Call| observer.notify(&Notice::Call(event, Box::new(call.clone())));

        notify(CallEvent::Started, &call);
        notify(CallEvent::Started, &call);
        call.answered_at = Some(OffsetDateTime::now_utc());
        notify(CallEvent::Answered, &call);
        let text = metrics.export();
        assert!(text.contains("voip_calls_active_total 2"), "{text}");
        assert!(text.contains("voip_media_sessions_active 1"), "{text}");

        call.ended_at = Some(OffsetDateTime::now_utc());
        call.quality = Some(CallQuality {
            caller: LineQuality {
                packets_received: 10,
                ..Default::default()
            },
            ..Default::default()
        });
        notify(CallEvent::Ended, &call);
        call.answered_at = None;
        call.sip_status = Some(486);
        notify(CallEvent::Failed, &call);
        let text = metrics.export();
        for line in [
            "voip_calls_active_total 0",
            "voip_media_sessions_active 0",
            "voip_calls_total{outcome=\"completed\"} 1",
            "voip_calls_total{outcome=\"busy\"} 1",
            // The callee was never heard: that is not a perfect line.
            "voip_rtp_packet_loss_ratio_count 1",
        ] {
            assert!(text.lines().any(|found| found == line), "{line}:\n{text}");
        }
    }
}
