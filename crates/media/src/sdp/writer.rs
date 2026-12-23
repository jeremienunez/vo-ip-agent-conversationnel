use std::fmt::{self, Write};
use std::net::SocketAddr;

use super::{Codec, CryptoLine, Direction, Media, SessionDescription};

/// Who writes a description. The version grows each time it changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Origin {
    pub session: u64,
    pub version: u64,
    /// Where this side receives the audio.
    pub address: SocketAddr,
}

/// Description that starts a negotiation.
pub struct Offer<'a> {
    pub origin: Origin,
    pub codecs: &'a [Codec],
    pub direction: Direction,
    pub packet_time: Option<u16>,
    /// Encryption is offered when there is at least one line.
    pub crypto: &'a [CryptoLine],
}

/// Description that answers an offer: same sections, in the same order.
pub struct Answer<'a> {
    pub origin: Origin,
    pub offer: &'a SessionDescription,
    /// Position of the audio section that is accepted.
    pub accepted: usize,
    pub codecs: &'a [Codec],
    pub direction: Direction,
    pub packet_time: Option<u16>,
    pub crypto: Option<&'a CryptoLine>,
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ip = self.address.ip();
        let family = if ip.is_ipv4() { "IP4" } else { "IP6" };
        write!(
            f,
            "v=0\r\no=- {} {} IN {family} {ip}\r\ns=-\r\nc=IN {family} {ip}\r\nt=0 0\r\n",
            self.session, self.version
        )
    }
}

impl fmt::Display for Offer<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let protocol = if self.crypto.is_empty() {
            "RTP/AVP"
        } else {
            "RTP/SAVP"
        };
        write!(f, "{}", self.origin)?;
        write_audio(f, self.origin.address.port(), protocol, self.codecs)?;
        for line in self.crypto {
            write!(f, "a=crypto:{line}\r\n")?;
        }
        write_flow(f, self.direction, self.packet_time)
    }
}

impl fmt::Display for Answer<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.origin)?;
        for (index, media) in self.offer.media.iter().enumerate() {
            if index != self.accepted {
                write_refusal(f, media)?;
                continue;
            }
            let port = self.origin.address.port();
            write_audio(f, port, &media.protocol, self.codecs)?;
            if let Some(line) = self.crypto {
                write!(f, "a=crypto:{line}\r\n")?;
            }
            write_flow(f, self.direction, self.packet_time)?;
        }
        Ok(())
    }
}

fn write_audio(
    f: &mut fmt::Formatter<'_>,
    port: u16,
    protocol: &str,
    codecs: &[Codec],
) -> fmt::Result {
    write!(f, "m=audio {port} {protocol}")?;
    for codec in codecs {
        write!(f, " {}", codec.payload_type)?;
    }
    f.write_str("\r\n")?;
    for codec in codecs {
        let number = codec.payload_type;
        write!(f, "a=rtpmap:{number} {}/{}", codec.name, codec.clock_rate)?;
        if codec.channels != 1 {
            write!(f, "/{}", codec.channels)?;
        }
        f.write_str("\r\n")?;
        if let Some(parameters) = &codec.parameters {
            write!(f, "a=fmtp:{number} {parameters}\r\n")?;
        }
    }
    Ok(())
}

fn write_flow(
    f: &mut fmt::Formatter<'_>,
    direction: Direction,
    packet_time: Option<u16>,
) -> fmt::Result {
    if let Some(packet_time) = packet_time {
        write!(f, "a=ptime:{packet_time}\r\n")?;
    }
    write!(f, "a={}\r\n", direction.as_str())
}

/// A refused section has a null port, and still a format (RFC 3264 §6).
fn write_refusal(f: &mut fmt::Formatter<'_>, media: &Media) -> fmt::Result {
    write!(f, "m={} 0 {}", media.kind, media.protocol)?;
    for format in media.formats.iter().take(1) {
        f.write_char(' ')?;
        f.write_str(format)?;
    }
    f.write_str("\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdp::parse;

    fn origin() -> Origin {
        Origin {
            session: 7,
            version: 2,
            address: "192.0.2.5:20000".parse().unwrap(),
        }
    }

    #[test]
    fn an_offer_can_be_read_back() {
        let codecs = [
            Codec {
                channels: 2,
                ..Codec::new(96, "opus", 48000)
            },
            Codec::pcmu(),
            Codec::telephone_event(101),
        ];
        let offer = Offer {
            origin: origin(),
            codecs: &codecs,
            direction: Direction::new(true, false),
            packet_time: Some(30),
            crypto: &[],
        };
        let description = parse(&offer.to_string()).unwrap();
        let (_, audio) = description.audio().unwrap();
        assert_eq!(audio.codecs, codecs);
        assert_eq!(audio.direction, offer.direction);
        assert_eq!((audio.port, audio.packet_time), (20000, Some(30)));
        assert_eq!(audio.address, Some(offer.origin.address.ip()));
        assert!(!audio.is_encrypted());
    }

    #[test]
    fn an_answer_has_as_many_sections_as_the_offer() {
        let offer = parse(
            "v=0\nc=IN IP4 192.0.2.1\nm=video 4000 RTP/AVP 97 98\n\
             m=audio 4002 RTP/AVP 0\nm=audio 4004 RTP/AVP 8\n",
        )
        .unwrap();
        let text = Answer {
            origin: origin(),
            offer: &offer,
            accepted: 1,
            codecs: &[Codec::pcmu()],
            direction: Direction::BOTH,
            packet_time: None,
            crypto: None,
        }
        .to_string();
        let media: Vec<&str> = text.lines().filter(|l| l.starts_with("m=")).collect();
        assert_eq!(
            media,
            [
                "m=video 0 RTP/AVP 97",
                "m=audio 20000 RTP/AVP 0",
                "m=audio 0 RTP/AVP 8"
            ]
        );
    }
}
