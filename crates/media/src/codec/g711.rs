//! G.711 (ITU-T): one byte per sample, 8000 samples per second. North America
//! and Japan use µ-law (PCMU), the rest of the world A-law (PCMA).

const ULAW_BIAS: i32 = 0x84;
const ULAW_MAX: i32 = 32_635;

/// µ-law byte to 16-bit sample.
pub const fn decode_ulaw(byte: u8) -> i16 {
    let byte = !byte;
    let magnitude = (((byte as i32 & 0x0f) << 3) + ULAW_BIAS) << ((byte & 0x70) >> 4);
    if byte & 0x80 != 0 {
        (ULAW_BIAS - magnitude) as i16
    } else {
        (magnitude - ULAW_BIAS) as i16
    }
}

/// 16-bit sample to µ-law byte.
pub const fn encode_ulaw(sample: i16) -> u8 {
    let (sign, magnitude) = if sample < 0 {
        (0x80, -(sample as i32))
    } else {
        (0, sample as i32)
    };
    let magnitude = if magnitude > ULAW_MAX {
        ULAW_MAX
    } else {
        magnitude
    } + ULAW_BIAS;
    // Position of the highest bit, from 7 to 14.
    let segment = 31 - magnitude.leading_zeros() as i32 - 7;
    let mantissa = (magnitude >> (segment + 3)) & 0x0f;
    !(sign | ((segment as u8) << 4) | mantissa as u8)
}

/// A-law byte to 16-bit sample.
pub const fn decode_alaw(byte: u8) -> i16 {
    let byte = byte ^ 0x55;
    let mantissa = ((byte & 0x0f) as i32) << 4;
    let segment = (byte & 0x70) >> 4;
    let magnitude = match segment {
        0 => mantissa + 0x08,
        _ => (mantissa + 0x108) << (segment - 1),
    };
    if byte & 0x80 != 0 {
        magnitude as i16
    } else {
        -magnitude as i16
    }
}

/// 16-bit sample to A-law byte.
pub const fn encode_alaw(sample: i16) -> u8 {
    let (mask, magnitude) = if sample < 0 {
        // One's complement: -1 and 0 are the two smallest steps.
        (0x55, !(sample as i32) >> 3)
    } else {
        (0xd5, sample as i32 >> 3)
    };
    let segment = if magnitude < 32 {
        0
    } else {
        31 - magnitude.leading_zeros() as i32 - 4
    };
    let shift = if segment < 2 { 1 } else { segment };
    let mantissa = (magnitude >> shift) & 0x0f;
    (((segment as u8) << 4) | mantissa as u8) ^ mask
}

/// Conversion of every byte from one law to the other, computed by the
/// compiler.
const fn table(from_ulaw: bool) -> [u8; 256] {
    let mut table = [0; 256];
    let mut byte = 0;
    while byte < 256 {
        table[byte] = if from_ulaw {
            encode_alaw(decode_ulaw(byte as u8))
        } else {
            encode_ulaw(decode_alaw(byte as u8))
        };
        byte += 1;
    }
    table
}

static ULAW_TO_ALAW: [u8; 256] = table(true);
static ALAW_TO_ULAW: [u8; 256] = table(false);

/// Convert µ-law audio into A-law.
pub fn ulaw_to_alaw(audio: &mut [u8]) {
    for byte in audio {
        *byte = ULAW_TO_ALAW[usize::from(*byte)];
    }
}

/// Convert A-law audio into µ-law.
pub fn alaw_to_ulaw(audio: &mut [u8]) {
    for byte in audio {
        *byte = ALAW_TO_ULAW[usize::from(*byte)];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_values() {
        // Silence and extremes, as in the tables of the recommendation.
        assert_eq!((encode_ulaw(0), decode_ulaw(0xff)), (0xff, 0));
        assert_eq!((decode_ulaw(0x00), decode_ulaw(0x80)), (-32124, 32124));
        assert_eq!((encode_alaw(0), decode_alaw(0xd5)), (0xd5, 8));
        assert_eq!((decode_alaw(0x2a), decode_alaw(0xaa)), (-32256, 32256));
        assert_eq!((encode_ulaw(i16::MIN), encode_ulaw(i16::MAX)), (0x00, 0x80));
        assert_eq!((encode_alaw(i16::MIN), encode_alaw(i16::MAX)), (0x2a, 0xaa));
    }

    #[test]
    fn every_byte_survives_a_round_trip() {
        for byte in 0..=u8::MAX {
            assert_eq!(encode_alaw(decode_alaw(byte)), byte, "A-law {byte:#x}");
            // µ-law has two zeros.
            let expected = if byte == 0x7f { 0xff } else { byte };
            assert_eq!(encode_ulaw(decode_ulaw(byte)), expected, "µ-law {byte:#x}");
        }
    }

    #[test]
    fn the_error_is_proportional_to_the_sample() {
        for sample in (i16::MIN..=i16::MAX).step_by(7) {
            let allowed = f64::from(sample).abs() / 16.0 + 16.0;
            for decoded in [
                decode_ulaw(encode_ulaw(sample)),
                decode_alaw(encode_alaw(sample)),
            ] {
                let error = (f64::from(decoded) - f64::from(sample)).abs();
                // The loudest samples are clipped.
                assert!(
                    error
                        <= allowed.max(650.0 * f64::from(u8::from(sample.unsigned_abs() > 32_000))),
                    "{sample} {decoded}"
                );
            }
        }
    }

    #[test]
    fn converting_between_laws_keeps_the_sound() {
        let samples: Vec<i16> = (0..160_i16).map(|i| (i - 80) * 300).collect();
        let mut audio: Vec<u8> = samples.iter().map(|s| encode_ulaw(*s)).collect();
        ulaw_to_alaw(&mut audio);
        for (byte, sample) in audio.iter().zip(&samples) {
            let error = (i32::from(decode_alaw(*byte)) - i32::from(*sample)).abs();
            assert!(error <= i32::from(*sample).abs() / 8 + 16, "{sample}");
        }
        alaw_to_ulaw(&mut audio);
        for (byte, sample) in audio.iter().zip(&samples) {
            let error = (i32::from(decode_ulaw(*byte)) - i32::from(*sample)).abs();
            assert!(error <= i32::from(*sample).abs() / 6 + 24, "{sample}");
        }
    }
}
