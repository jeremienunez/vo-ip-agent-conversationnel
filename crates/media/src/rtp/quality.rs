use std::time::Instant;

use super::Header;

/// Quality of the audio received from one phone.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StreamQuality {
    pub packets_received: u64,
    pub packets_lost: u64,
    pub jitter_ms: f64,
}

impl StreamQuality {
    pub fn loss_percent(&self) -> f64 {
        let expected = self.packets_received + self.packets_lost;
        if expected == 0 {
            return 0.0;
        }
        self.packets_lost as f64 * 100.0 / expected as f64
    }

    /// Estimated Mean Opinion Score, from 1 (unusable) to 4.4 (perfect), by a
    /// simplified E-model (ITU-T G.107). `None` when nothing was received.
    pub fn mos(&self) -> Option<f64> {
        if self.packets_received == 0 {
            return None;
        }
        // A phone hides the jitter by waiting about twice as long.
        let delay = self.jitter_ms * 2.0 + 10.0;
        let delay_cost = if delay < 160.0 {
            delay / 40.0
        } else {
            (delay - 120.0) / 10.0
        };
        let rating = (93.2 - delay_cost - 2.5 * self.loss_percent()).clamp(0.0, 100.0);
        let mos = 1.0 + 0.035 * rating + 7e-6 * rating * (rating - 60.0) * (100.0 - rating);
        Some(mos.clamp(1.0, 4.5))
    }
}

/// The stream being measured: a phone starts another one when its microphone
/// restarts, or when the call is transferred.
#[derive(Debug)]
struct Stream {
    ssrc: u32,
    first: u16,
    /// Highest sequence number, and how many times it went back to zero.
    highest: u16,
    cycles: u32,
    received: u64,
    last_timestamp: u32,
    last_arrival: Instant,
}

impl Stream {
    fn expected(&self) -> u64 {
        let highest = (u64::from(self.cycles) << 16) + u64::from(self.highest);
        (highest + 1).saturating_sub(u64::from(self.first))
    }

    fn lost(&self) -> u64 {
        self.expected().saturating_sub(self.received)
    }
}

/// Measures the loss and the jitter of the packets as they arrive (RFC 3550
/// §6.4.1 and appendix A).
#[derive(Debug, Default)]
pub struct QualityMeter {
    stream: Option<Stream>,
    /// Packets of the previous streams.
    received: u64,
    lost: u64,
    jitter_ms: f64,
}

impl QualityMeter {
    /// Take a packet into account. `clock_rate` is given for the voice only:
    /// the date of the other packets says nothing about the line.
    pub fn receive(&mut self, header: &Header, clock_rate: Option<u32>, arrival: Instant) {
        let Some(stream) = self
            .stream
            .as_mut()
            .filter(|stream| stream.ssrc == header.ssrc)
        else {
            self.start(header, arrival);
            return;
        };
        stream.received += 1;
        let ahead = header.sequence.wrapping_sub(stream.highest);
        if (1..0x8000).contains(&ahead) {
            if header.sequence < stream.highest {
                stream.cycles += 1;
            }
            stream.highest = header.sequence;
        }
        let Some(clock_rate) = clock_rate else {
            return;
        };
        if header.timestamp != stream.last_timestamp {
            let elapsed = arrival.duration_since(stream.last_arrival).as_secs_f64() * 1000.0;
            let samples = header.timestamp.wrapping_sub(stream.last_timestamp) as i32;
            let played = f64::from(samples) * 1000.0 / f64::from(clock_rate);
            self.jitter_ms += ((elapsed - played).abs() - self.jitter_ms) / 16.0;
        }
        stream.last_timestamp = header.timestamp;
        stream.last_arrival = arrival;
    }

    fn start(&mut self, header: &Header, arrival: Instant) {
        if let Some(previous) = self.stream.take() {
            self.received += previous.received;
            self.lost += previous.lost();
        }
        self.stream = Some(Stream {
            ssrc: header.ssrc,
            first: header.sequence,
            highest: header.sequence,
            cycles: 0,
            received: 1,
            last_timestamp: header.timestamp,
            last_arrival: arrival,
        });
    }

    pub fn quality(&self) -> StreamQuality {
        let (received, lost) = self
            .stream
            .as_ref()
            .map_or((0, 0), |stream| (stream.received, stream.lost()));
        StreamQuality {
            packets_received: self.received + received,
            packets_lost: self.lost + lost,
            jitter_ms: self.jitter_ms,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Receive packets of 20 ms, each with its number and its delay.
    fn receive(meter: &mut QualityMeter, ssrc: u32, packets: impl Iterator<Item = (u16, u64)>) {
        let start = Instant::now();
        for (index, (sequence, delay)) in packets.enumerate() {
            let header = Header {
                payload_type: 0,
                marker: false,
                sequence,
                timestamp: index as u32 * 160,
                ssrc,
            };
            let arrival = start + Duration::from_millis(index as u64 * 20 + delay);
            meter.receive(&header, Some(8000), arrival);
        }
    }

    #[test]
    fn a_perfect_line_is_measured_as_such() {
        let mut meter = QualityMeter::default();
        assert_eq!(meter.quality().mos(), None);
        // The numbers go back to zero on the way.
        receive(
            &mut meter,
            1,
            (0..100).map(|i| (65_500_u16.wrapping_add(i), 0)),
        );
        let quality = meter.quality();
        assert_eq!((quality.packets_received, quality.packets_lost), (100, 0));
        assert!(quality.jitter_ms < 0.001);
        assert!(quality.mos().unwrap() > 4.3);
    }

    #[test]
    fn losses_are_counted_and_late_packets_are_not_lost() {
        let mut meter = QualityMeter::default();
        let numbers = (0..100).filter(|i| i % 10 != 5).chain([15]);
        receive(&mut meter, 1, numbers.map(|i| (i, 0)));
        let quality = meter.quality();
        assert_eq!((quality.packets_received, quality.packets_lost), (91, 9));
        assert!((quality.loss_percent() - 9.0).abs() < 0.001);
        assert!(quality.mos().unwrap() < 4.0);
    }

    #[test]
    fn irregular_arrivals_are_jitter() {
        let mut meter = QualityMeter::default();
        receive(&mut meter, 1, (0..200).map(|i| (i, u64::from(i % 2) * 30)));
        let jitter = meter.quality().jitter_ms;
        assert!((25.0..=30.0).contains(&jitter), "{jitter}");
    }

    #[test]
    fn a_new_stream_is_not_a_loss() {
        let mut meter = QualityMeter::default();
        receive(&mut meter, 1, (0..10).map(|i| (i, 0)));
        receive(&mut meter, 2, (40_000..40_010).map(|i| (i, 0)));
        let quality = meter.quality();
        assert_eq!((quality.packets_received, quality.packets_lost), (20, 0));
    }
}
