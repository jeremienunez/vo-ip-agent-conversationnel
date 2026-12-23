/// Quality of the audio received from one party.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LineQuality {
    pub packets_received: u64,
    pub packets_sent: u64,
    pub packet_loss_percent: f64,
    pub jitter_ms: f64,
    /// Mean Opinion Score, when enough audio was received to estimate it.
    pub mos: Option<f64>,
}

/// Quality of both directions of a call.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CallQuality {
    pub caller: LineQuality,
    pub callee: LineQuality,
}

impl CallQuality {
    /// `None` when no audio was received: silence is not a perfect line.
    pub fn measured(self) -> Option<Self> {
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

    /// Worst score of the two directions.
    pub fn mos(&self) -> Option<f64> {
        match (self.caller.mos, self.callee.mos) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(loss: f64, jitter: f64, mos: Option<f64>) -> LineQuality {
        LineQuality {
            packet_loss_percent: loss,
            jitter_ms: jitter,
            mos,
            ..Default::default()
        }
    }

    #[test]
    fn a_call_is_as_good_as_its_worst_direction() {
        let quality = CallQuality {
            caller: line(0.5, 12.0, Some(4.3)),
            callee: line(3.0, 4.0, Some(3.1)),
        };
        assert!((quality.packet_loss_percent() - 3.0).abs() < f64::EPSILON);
        assert!((quality.jitter_ms() - 12.0).abs() < f64::EPSILON);
        assert_eq!(quality.mos(), Some(3.1));
    }

    #[test]
    fn silence_has_no_quality() {
        assert_eq!(CallQuality::default().mos(), None);
        assert_eq!(CallQuality::default().measured(), None);
        let quality = CallQuality {
            caller: line(0.0, 0.0, None),
            callee: LineQuality {
                packets_received: 1,
                ..line(0.0, 0.0, Some(4.0))
            },
        };
        assert_eq!(quality.mos(), Some(4.0));
        assert!(quality.measured().is_some());
    }
}
