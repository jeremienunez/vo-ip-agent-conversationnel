use std::collections::HashMap;
use std::net::IpAddr;

use thiserror::Error;

use super::{Codec, CryptoLine, Direction, Media, SessionDescription};

/// Beyond, the description is not one of a phone.
const MAX_SECTIONS: usize = 16;
/// There are 128 payload types in RTP.
const MAX_FORMATS: usize = 128;

/// Why a description cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("invalid session description: {0}")]
pub struct SdpError(&'static str);

/// What a level (the session, or one media) says.
#[derive(Default)]
struct Attributes {
    address: Option<IpAddr>,
    direction: Option<Direction>,
    packet_time: Option<u16>,
    rtcp_port: Option<u16>,
    rtpmap: HashMap<u8, Codec>,
    parameters: HashMap<u8, String>,
    crypto: Vec<CryptoLine>,
}

struct Section {
    kind: String,
    port: u16,
    protocol: String,
    formats: Vec<String>,
    attributes: Attributes,
}

/// Read a description. Unknown lines are ignored, as the standard asks.
pub fn parse(text: &str) -> Result<SessionDescription, SdpError> {
    // What is read here is partly written again, for the other phone: no
    // character may mean something else to it.
    let is_line_end = |character| matches!(character, '\r' | '\n');
    if text.contains(|c: char| c.is_control() && c != '\t' && !is_line_end(c)) {
        return Err(SdpError("it contains a control character"));
    }
    let mut lines = text
        .split(is_line_end)
        .map(str::trim_end)
        .filter(|line| !line.is_empty());
    if lines.next() != Some("v=0") {
        return Err(SdpError("it does not start with v=0"));
    }
    let mut session = Attributes::default();
    let mut sections: Vec<Section> = Vec::new();
    for line in lines {
        let (kind, value) = line
            .split_once('=')
            .ok_or(SdpError("a line is not of the form x=value"))?;
        if kind == "m" {
            if sections.len() == MAX_SECTIONS {
                return Err(SdpError("too many media"));
            }
            sections.push(section(value)?);
            continue;
        }
        let level = sections
            .last_mut()
            .map_or(&mut session, |section| &mut section.attributes);
        match kind {
            "c" => level.address = connection(value),
            "a" => level.read(value),
            _ => {}
        }
    }
    let media = sections
        .into_iter()
        .map(|section| section.into_media(&session))
        .collect();
    Ok(SessionDescription { media })
}

/// Read `audio 49170 RTP/AVP 0 8 101`.
fn section(value: &str) -> Result<Section, SdpError> {
    const INVALID: SdpError = SdpError("a media line is not valid");
    let mut words = value.split_ascii_whitespace();
    let kind = words.next().ok_or(INVALID)?.to_string();
    let port = words.next().ok_or(INVALID)?;
    // `port/count`: only the first of a series of ports is used.
    let port = port.split('/').next().unwrap_or_default();
    let protocol = words.next().ok_or(INVALID)?.to_string();
    let formats: Vec<_> = words.map(str::to_string).collect();
    if formats.len() > MAX_FORMATS {
        return Err(SdpError("too many formats"));
    }
    Ok(Section {
        kind,
        port: port.parse().map_err(|_| INVALID)?,
        protocol,
        formats,
        attributes: Attributes::default(),
    })
}

/// Read `IN IP4 192.0.2.1`. Host names are not resolved.
fn connection(value: &str) -> Option<IpAddr> {
    let address = value.split_ascii_whitespace().nth(2)?;
    address.split('/').next()?.parse().ok()
}

impl Attributes {
    fn read(&mut self, attribute: &str) {
        let (name, value) = attribute.split_once(':').unwrap_or((attribute, ""));
        match name {
            "rtpmap" => {
                if let Some(codec) = rtpmap(value) {
                    self.rtpmap.insert(codec.payload_type, codec);
                }
            }
            "fmtp" => {
                if let Some((number, parameters)) = value.trim().split_once(' ') {
                    if let Ok(number) = number.parse() {
                        self.parameters
                            .insert(number, parameters.trim().to_string());
                    }
                }
            }
            "ptime" => self.packet_time = value.trim().parse().ok(),
            "rtcp" => {
                let port = value.split_ascii_whitespace().next();
                self.rtcp_port = port.and_then(|port| port.parse().ok());
            }
            "crypto" => self.crypto.extend(CryptoLine::parse(value)),
            _ => {
                if let Some(direction) = Direction::parse(name) {
                    self.direction = Some(direction);
                }
            }
        }
    }
}

/// Read `96 opus/48000/2`.
fn rtpmap(value: &str) -> Option<Codec> {
    let (payload_type, encoding) = value.trim().split_once(' ')?;
    let payload_type = payload_type.parse().ok().filter(|number| *number < 128)?;
    let mut parts = encoding.trim().split('/');
    let name = parts.next().filter(|name| !name.is_empty())?;
    let clock_rate = parts.next()?.parse().ok().filter(|rate| *rate > 0)?;
    let channels = match parts.next() {
        Some(channels) => channels.parse().ok()?,
        None => 1,
    };
    Some(Codec {
        channels,
        ..Codec::new(payload_type, name, clock_rate)
    })
}

impl Section {
    fn into_media(self, session: &Attributes) -> Media {
        let own = self.attributes;
        let address = own.address.or(session.address);
        let mut direction = own
            .direction
            .or(session.direction)
            .unwrap_or(Direction::BOTH);
        if address.is_some_and(|address| address.is_unspecified()) {
            // Former way of putting on hold: "send me nothing".
            direction.receives = false;
        }
        let codecs = self
            .formats
            .iter()
            .filter_map(|format| format.parse::<u8>().ok())
            .filter_map(|number| {
                let mut codec = own
                    .rtpmap
                    .get(&number)
                    .cloned()
                    .or_else(|| Codec::well_known(number))?;
                codec.parameters = own.parameters.get(&number).cloned();
                Some(codec)
            })
            .collect();
        Media {
            kind: self.kind,
            port: self.port,
            protocol: self.protocol,
            formats: self.formats,
            address,
            rtcp_port: own.rtcp_port,
            direction,
            packet_time: own.packet_time.or(session.packet_time),
            codecs,
            crypto: own.crypto,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const PHONE: &str = "v=0\r\n\
        o=alice 2890844526 2890844526 IN IP4 host.example\r\n\
        s=call\r\nc=IN IP4 192.0.2.1\r\nt=0 0\r\n\
        m=audio 49170 RTP/AVP 96 0 101 77\r\n\
        a=rtpmap:96 opus/48000/2\r\na=fmtp:96 useinbandfec=1\r\n\
        a=rtpmap:101 telephone-event/8000\r\na=fmtp:101 0-15\r\n\
        a=ptime:20\r\na=sendonly\r\na=rtcp:50000 IN IP4 192.0.2.9\r\n\
        m=video 0 RTP/AVP 31\r\nc=IN IP6 2001:db8::1\r\n";

    #[test]
    fn a_usual_description_is_read() {
        let description = parse(PHONE).unwrap();
        let (index, audio) = description.audio().unwrap();
        assert_eq!(
            (index, audio.port, audio.rtcp_port),
            (0, 49170, Some(50000))
        );
        assert_eq!(audio.address, Some("192.0.2.1".parse().unwrap()));
        assert_eq!(audio.direction.as_str(), "sendonly");
        assert_eq!(audio.packet_time, Some(20));
        assert_eq!(audio.formats.len(), 4);
        // 77 has no description: nobody knows what it is.
        let names: Vec<_> = audio.codecs.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["opus", "PCMU", "telephone-event"]);
        assert_eq!(audio.codecs[0].channels, 2);
        assert_eq!(
            audio.codecs[0].parameters.as_deref(),
            Some("useinbandfec=1")
        );
        let video = &description.media[1];
        assert_eq!(video.address, Some("2001:db8::1".parse().unwrap()));
        assert!(!video.is_usable_audio());
    }

    #[test]
    fn a_null_address_means_hold() {
        let held = PHONE
            .replace("192.0.2.1", "0.0.0.0")
            .replace("a=sendonly\r\n", "");
        let description = parse(&held).unwrap();
        assert_eq!(description.media[0].direction.as_str(), "sendonly");
    }

    #[test]
    fn encryption_lines_that_cannot_be_honoured_are_skipped() {
        let key = "WVNfX19zZW1jdGwgKCkgewkyMjA7fQp9CnVubGVz";
        let sdp = format!(
            "v=0\nm=audio 1 RTP/SAVP 0\n\
             a=crypto:1 AES_256_CM_HMAC_SHA1_80 inline:{key}\n\
             a=crypto:2 AES_CM_128_HMAC_SHA1_80 inline:{key}|2^20|1:4\n\
             a=crypto:3 AES_CM_128_HMAC_SHA1_80 inline:{key} UNENCRYPTED_SRTP\n\
             a=crypto:4 AES_CM_128_HMAC_SHA1_80 inline:short\n\
             a=crypto:5 AES_CM_128_HMAC_SHA1_32 inline:{key}|2^20\n"
        );
        let crypto = &parse(&sdp).unwrap().media[0].crypto;
        assert_eq!(crypto.iter().map(|line| line.tag).collect::<Vec<_>>(), [5]);
        assert_eq!(
            crypto[0].to_string(),
            format!("5 AES_CM_128_HMAC_SHA1_32 inline:{key}")
        );
        assert!(!format!("{crypto:?}").contains(key));
    }

    #[test]
    fn a_lone_carriage_return_ends_a_line() {
        // Otherwise it would reach the other phone, which may read a new line.
        let text = "v=0\nm=audio 1 RTP/AVP 0\na=fmtp:0 x=1\ra=inactive\n";
        let media = parse(text).unwrap().media.remove(0);
        assert_eq!(media.codecs[0].parameters.as_deref(), Some("x=1"));
        assert_eq!(media.direction.as_str(), "inactive");
    }

    #[test]
    fn broken_descriptions_are_refused() {
        for text in [
            "",
            "hello",
            "v=0\nm=audio",
            "v=0\nm=audio x RTP/AVP 0",
            "v=0\nzz",
            "v=0\nm=audio 1 RTP/AVP 0\na=fmtp:0 a\0b",
            &format!("v=0\nm=audio 1 RTP/AVP{}", " 0".repeat(129)),
        ] {
            assert!(parse(text).is_err(), "{text}");
        }
    }

    proptest! {
        #[test]
        fn nothing_makes_the_parser_panic(text in "(?s).{0,200}") {
            let _ = parse(&format!("v=0\nm=audio 1 RTP/AVP 0\n{text}"));
            let _ = parse(&format!("v=0\na=rtpmap:{text}\na=fmtp:{text}\na=crypto:{text}"));
        }
    }
}
