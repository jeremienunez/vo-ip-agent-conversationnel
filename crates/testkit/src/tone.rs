use std::f32::consts::TAU;
use std::time::Duration;

use crate::audio::FRAME;
use crate::PhoneCall;

const SAMPLE_RATE: f32 = 8000.0;

/// Both parties send a tone for `duration`. Returns what each of them heard,
/// in the same order.
pub async fn exchange_tones(
    first: (&PhoneCall, f32),
    second: (&PhoneCall, f32),
    duration: Duration,
) -> (Vec<i16>, Vec<i16>) {
    first.0.audio().forget();
    second.0.audio().forget();
    tokio::join!(send(first, duration), send(second, duration));
    // What is still on its way.
    tokio::time::sleep(Duration::from_millis(200)).await;
    (first.0.audio().samples(), second.0.audio().samples())
}

async fn send((call, hz): (&PhoneCall, f32), duration: Duration) {
    let mut ticker = tokio::time::interval(Duration::from_millis(20));
    for frame in 0..(duration.as_millis() as usize / 20) {
        ticker.tick().await;
        let samples: Vec<i16> = (0..FRAME)
            .map(|i| {
                let time = (frame * FRAME + i) as f32 / SAMPLE_RATE;
                ((time * hz * TAU).sin() * 10_000.0) as i16
            })
            .collect();
        call.audio().say(&samples).await;
    }
}

/// Check that both parties hear each other, and not themselves.
pub async fn assert_they_talk(first: &PhoneCall, second: &PhoneCall) {
    const TONES: [f32; 2] = [400.0, 1000.0];
    let duration = Duration::from_millis(600);
    let (heard_by_first, heard_by_second) =
        exchange_tones((first, TONES[0]), (second, TONES[1]), duration).await;
    for (who, samples, expected, own) in [
        ("first", heard_by_first, TONES[1], TONES[0]),
        ("second", heard_by_second, TONES[0], TONES[1]),
    ] {
        let count = samples.len();
        assert!(count >= 4000, "the {who} party only heard {count} samples");
        assert!(
            energy_at(&samples, expected) > 0.8,
            "the {who} party does not hear the other"
        );
        assert!(
            energy_at(&samples, own) < 0.05,
            "the {who} party hears themselves"
        );
    }
}

/// Share of the energy of `samples` found at `hz` (Goertzel algorithm).
pub fn energy_at(samples: &[i16], hz: f32) -> f32 {
    let total: f32 = samples.iter().map(|s| f32::from(*s).powi(2)).sum();
    if total == 0.0 {
        return 0.0;
    }
    // Short windows: a lost packet shifts the phase.
    let found: f32 = samples
        .chunks_exact(FRAME)
        .map(|window| {
            let coefficient = 2.0 * (hz * TAU / SAMPLE_RATE).cos();
            let (mut previous, mut before) = (0.0_f32, 0.0_f32);
            for sample in window {
                let current = f32::from(*sample) + coefficient * previous - before;
                before = previous;
                previous = current;
            }
            let power = previous.powi(2) + before.powi(2) - coefficient * previous * before;
            2.0 * power / FRAME as f32
        })
        .sum();
    found / total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_is_recognised_among_others() {
        let tone: Vec<i16> = (0..1600)
            .map(|i| ((i as f32 / SAMPLE_RATE * 400.0 * TAU).sin() * 9000.0) as i16)
            .collect();
        assert!(energy_at(&tone, 400.0) > 0.95);
        assert!(energy_at(&tone, 1000.0) < 0.05);
        assert_eq!(energy_at(&[], 400.0), 0.0);
    }
}
