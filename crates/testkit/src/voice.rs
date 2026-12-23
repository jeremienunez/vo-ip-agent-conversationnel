use std::path::Path;

use crate::audio::FRAME;
use crate::PhoneCall;

const SAMPLE_RATE: u32 = 8000;
/// Size of the header of the recordings, and of the files written here.
const WAV_HEADER: usize = 44;
/// G.711 alone leaves about 37 dB of a voice. Below this, something else was
/// lost on the way.
const CLEAR: f32 = 30.0;

/// A recorded voice. See the `voices` folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Voice {
    French,
    English,
}

impl Voice {
    pub fn samples(self) -> Vec<i16> {
        let file: &[u8] = match self {
            Self::French => include_bytes!("../voices/french.wav"),
            Self::English => include_bytes!("../voices/english.wav"),
        };
        let (header, samples) = file.split_at(WAV_HEADER);
        assert_eq!(header, wav_header(samples.len()), "not the expected format");
        let pairs = samples.chunks_exact(2);
        pairs.map(|b| i16::from_le_bytes([b[0], b[1]])).collect()
    }
}

/// Both parties speak at the same time. Returns what each of them heard, in
/// the same order.
pub async fn exchange_voices(
    first: (&PhoneCall, Voice),
    second: (&PhoneCall, Voice),
) -> (Vec<i16>, Vec<i16>) {
    let said = [first.1.samples(), second.1.samples()];
    let [one, two] = [&said[0], &said[1]].map(|s| s.chunks_exact(FRAME).map(<[i16]>::to_vec));
    crate::audio::exchange((first.0, one), (second.0, two)).await
}

/// Speak to someone who repeats everything. Returns what comes back.
pub async fn exchange_with_echo(call: &PhoneCall, voice: Voice) -> Vec<i16> {
    let said = voice.samples();
    crate::audio::monologue(call, said.chunks_exact(FRAME).map(<[i16]>::to_vec)).await
}

/// Check that a voice arrived whole and clear.
pub fn assert_clear(voice: Voice, heard: &[i16]) {
    let said = voice.samples();
    let (all, received) = (said.len(), heard.len());
    assert_eq!(received, all, "part of the {voice:?} voice is missing");
    let fidelity = fidelity(&said, heard);
    assert!(
        fidelity > CLEAR,
        "the {voice:?} voice is not recognisable: {fidelity:.1} dB"
    );
}

/// How close `heard` is to `said`, in decibels: energy of the voice compared
/// with the energy of the difference.
pub fn fidelity(said: &[i16], heard: &[i16]) -> f32 {
    let energy = |values: &mut dyn Iterator<Item = f32>| values.map(|v| v * v).sum::<f32>();
    let voice = energy(&mut said.iter().map(|s| f32::from(*s)));
    let pairs = said.iter().zip(heard);
    let difference = energy(&mut pairs.map(|(s, h)| f32::from(*s) - f32::from(*h)));
    10.0 * (voice / difference.max(1.0)).log10()
}

/// Write what was heard in a file that any player opens.
pub fn save(path: &Path, samples: &[i16]) -> std::io::Result<()> {
    let mut file = wav_header(samples.len() * 2);
    file.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
    std::fs::write(path, file)
}

/// Header of a mono file of 16 bits per sample, whose content takes `size`
/// bytes.
fn wav_header(size: usize) -> Vec<u8> {
    let size = size as u32;
    let mut header = Vec::with_capacity(WAV_HEADER);
    header.extend(b"RIFF");
    header.extend((size + 36).to_le_bytes());
    header.extend(b"WAVEfmt ");
    header.extend(16_u32.to_le_bytes());
    header.extend([1, 0, 1, 0]); // PCM, one channel
    header.extend(SAMPLE_RATE.to_le_bytes());
    header.extend((SAMPLE_RATE * 2).to_le_bytes());
    header.extend([2, 0, 16, 0]); // bytes per sample, bits per sample
    header.extend(b"data");
    header.extend(size.to_le_bytes());
    header
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_voice_is_told_from_another_and_from_a_damaged_one() {
        let (french, english) = (Voice::French.samples(), Voice::English.samples());
        assert!(french.len() > 5 * SAMPLE_RATE as usize);
        assert!(fidelity(&french, &french) > 100.0);
        assert!(fidelity(&french, &english) < 3.0);
        let late: Vec<i16> = french.iter().skip(1).copied().collect();
        assert!(fidelity(&french, &late) < CLEAR);
        let mut cut = french.clone();
        cut[20_000..20_000 + FRAME].fill(0);
        assert!(fidelity(&french, &cut) < fidelity(&french, &french));
    }
}
