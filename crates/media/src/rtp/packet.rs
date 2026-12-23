/// Size of the header, without its optional parts.
const FIXED_HEADER: usize = 12;

/// Header of an RTP packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub payload_type: u8,
    /// First packet after a silence.
    pub marker: bool,
    pub sequence: u16,
    /// In samples of the codec.
    pub timestamp: u32,
    /// Random identifier of the stream.
    pub ssrc: u32,
}

impl Header {
    /// Read the header of `packet`, and find where its content starts. `None`
    /// if it is not RTP.
    pub fn parse(packet: &[u8]) -> Option<(Self, usize)> {
        let fixed = packet.first_chunk::<FIXED_HEADER>()?;
        if fixed[0] >> 6 != 2 {
            return None;
        }
        let mut length = FIXED_HEADER + 4 * usize::from(fixed[0] & 0x0f);
        if fixed[0] & 0x10 != 0 {
            let words = packet.get(length + 2..length + 4)?;
            length += 4 + 4 * usize::from(u16::from_be_bytes([words[0], words[1]]));
        }
        if packet.len() < length {
            return None;
        }
        let header = Self {
            payload_type: fixed[1] & 0x7f,
            marker: fixed[1] & 0x80 != 0,
            sequence: u16::from_be_bytes([fixed[2], fixed[3]]),
            timestamp: u32::from_be_bytes([fixed[4], fixed[5], fixed[6], fixed[7]]),
            ssrc: u32::from_be_bytes([fixed[8], fixed[9], fixed[10], fixed[11]]),
        };
        Some((header, length))
    }

    /// Build a packet.
    pub fn with_payload(self, payload: &[u8]) -> Vec<u8> {
        let mut packet = Vec::with_capacity(FIXED_HEADER + payload.len());
        packet.push(0x80);
        packet.push(self.payload_type & 0x7f | if self.marker { 0x80 } else { 0 });
        packet.extend(self.sequence.to_be_bytes());
        packet.extend(self.timestamp.to_be_bytes());
        packet.extend(self.ssrc.to_be_bytes());
        packet.extend(payload);
        packet
    }
}

/// Change the number of the codec, and nothing else.
pub fn set_payload_type(packet: &mut [u8], payload_type: u8) {
    if let Some(byte) = packet.get_mut(1) {
        *byte = *byte & 0x80 | payload_type & 0x7f;
    }
}

/// Tell the RTCP reports from the audio (RFC 5761 §4).
pub fn is_rtcp(packet: &[u8]) -> bool {
    matches!(packet, [first, 192..=223, ..] if first >> 6 == 2 && packet.len() >= 8)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: Header = Header {
        payload_type: 8,
        marker: true,
        sequence: 65_535,
        timestamp: 0xdead_beef,
        ssrc: 7,
    };

    #[test]
    fn a_packet_can_be_read_back() {
        let mut packet = HEADER.with_payload(b"audio");
        assert_eq!(Header::parse(&packet), Some((HEADER, 12)));
        set_payload_type(&mut packet, 0);
        let (header, start) = Header::parse(&packet).unwrap();
        assert_eq!((header.payload_type, header.marker), (0, true));
        assert_eq!(&packet[start..], b"audio");
    }

    #[test]
    fn optional_parts_are_skipped() {
        let mut packet = HEADER.with_payload(&[]);
        packet[0] |= 0x10 | 2; // extension, two contributing sources
        packet.extend([0; 8]);
        packet.extend([0xbe, 0xde, 0, 1, 1, 2, 3, 4]);
        packet.extend(b"x");
        assert_eq!(Header::parse(&packet).unwrap().1, packet.len() - 1);
        packet.truncate(packet.len() - 3);
        assert_eq!(Header::parse(&packet), None);
    }

    #[test]
    fn other_datagrams_are_recognized() {
        assert_eq!(Header::parse(b"short"), None);
        assert_eq!(Header::parse(&[0; 20]), None);
        assert!(is_rtcp(&[0x80, 200, 0, 1, 0, 0, 0, 1]));
        assert!(!is_rtcp(&HEADER.with_payload(b"audio")));
        assert!(!is_rtcp(&[0x80, 200]));
    }
}
