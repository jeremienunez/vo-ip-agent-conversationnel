use std::collections::HashMap;

use thiserror::Error;

use super::keys::SessionKeys;
use super::replay::ReplayWindow;
use super::{KeyMaterial, Suite};
use crate::rtp::Header;

/// Streams followed at the same time for one key. A phone uses one or two.
const MAX_STREAMS: usize = 16;
/// The signature of the reports does not depend on the suite.
const REPORT_TAG: usize = 10;
/// What a report does not encrypt: its first header and the sender.
const REPORT_HEADER: usize = 8;
/// Set in the number of a report when it is encrypted.
const ENCRYPTED: u32 = 1 << 31;

/// Why a packet was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SrtpError {
    #[error("the packet is malformed")]
    Malformed,
    #[error("the signature is wrong")]
    Forged,
    #[error("the packet was already received")]
    Replayed,
    #[error("too many streams share this key")]
    TooManyStreams,
}

/// Packets already handled, by stream.
#[derive(Default)]
struct Streams(HashMap<u32, ReplayWindow>);

impl Streams {
    fn window(&self, ssrc: u32) -> Option<&ReplayWindow> {
        self.0.get(&ssrc)
    }

    fn check(&self, ssrc: u32, index: u64) -> Result<(), SrtpError> {
        match self.window(ssrc) {
            Some(window) if window.is_new(index) => Ok(()),
            Some(_) => Err(SrtpError::Replayed),
            None if self.0.len() < MAX_STREAMS => Ok(()),
            None => Err(SrtpError::TooManyStreams),
        }
    }

    fn accept(&mut self, ssrc: u32, index: u64) {
        self.0.entry(ssrc).or_default().accept(index);
    }

    /// Complete the 16-bit number of an audio packet with the number of times
    /// it went back to zero, which is never sent (RFC 3711 §3.3.1).
    fn index_of(&self, ssrc: u32, sequence: u16) -> u64 {
        const CYCLE: i64 = 1 << 16;
        let Some(highest) = self.window(ssrc).and_then(ReplayWindow::highest) else {
            return u64::from(sequence);
        };
        let ahead = sequence.wrapping_sub(highest as u16) as i16;
        let index = highest as i64 + i64::from(ahead);
        // Late packets of the first cycle have no previous cycle.
        let index = if index < 0 { index + CYCLE } else { index };
        index.unsigned_abs()
    }
}

/// Both kinds of keys, and the packets already handled with them.
struct Session {
    tag: usize,
    audio: SessionKeys,
    reports: SessionKeys,
    audio_streams: Streams,
    report_streams: Streams,
}

impl Session {
    fn new(suite: Suite, master: &KeyMaterial) -> Self {
        Self {
            tag: suite.tag(),
            audio: SessionKeys::for_audio(master),
            reports: SessionKeys::for_reports(master),
            audio_streams: Streams::default(),
            report_streams: Streams::default(),
        }
    }
}

/// Encrypts what is sent to a phone.
pub struct Protector {
    session: Session,
    next_report: u32,
}

impl Protector {
    pub fn new(suite: Suite, master: &KeyMaterial) -> Self {
        Self {
            session: Session::new(suite, master),
            next_report: 0,
        }
    }

    /// Encrypt and sign an audio packet. A number is only used once: two
    /// contents encrypted with the same number would reveal each other.
    pub fn protect(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        let session = &mut self.session;
        let (header, start) = Header::parse(packet).ok_or(SrtpError::Malformed)?;
        let index = session.audio_streams.index_of(header.ssrc, header.sequence);
        session.audio_streams.check(header.ssrc, index)?;
        session
            .audio
            .apply(header.ssrc, index, &mut packet[start..]);
        let signature = session.audio.sign([packet, &rollover(index)]);
        packet.extend_from_slice(&signature[..session.tag]);
        session.audio_streams.accept(header.ssrc, index);
        Ok(())
    }

    /// Encrypt and sign a report.
    pub fn protect_report(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        let ssrc = report_sender(packet)?;
        let index = self.next_report;
        self.next_report = (index + 1) & !ENCRYPTED;
        let keys = &self.session.reports;
        keys.apply(ssrc, u64::from(index), &mut packet[REPORT_HEADER..]);
        packet.extend_from_slice(&(index | ENCRYPTED).to_be_bytes());
        let signature = keys.sign([packet, &[]]);
        packet.extend_from_slice(&signature[..REPORT_TAG]);
        Ok(())
    }
}

/// Checks and decrypts what a phone sends.
pub struct Unprotector {
    session: Session,
}

impl Unprotector {
    pub fn new(suite: Suite, master: &KeyMaterial) -> Self {
        Self {
            session: Session::new(suite, master),
        }
    }

    /// Check and decrypt an audio packet.
    pub fn unprotect(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        let session = &mut self.session;
        let (header, start) = Header::parse(packet).ok_or(SrtpError::Malformed)?;
        let end = packet.len() - session.tag.min(packet.len());
        if end < start {
            return Err(SrtpError::Malformed);
        }
        let index = session.audio_streams.index_of(header.ssrc, header.sequence);
        session.audio_streams.check(header.ssrc, index)?;
        let (signed, signature) = packet.split_at(end);
        if !session.audio.verify([signed, &rollover(index)], signature) {
            return Err(SrtpError::Forged);
        }
        packet.truncate(end);
        session
            .audio
            .apply(header.ssrc, index, &mut packet[start..]);
        session.audio_streams.accept(header.ssrc, index);
        Ok(())
    }

    /// Check and decrypt a report.
    pub fn unprotect_report(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
        let session = &mut self.session;
        let ssrc = report_sender(packet)?;
        let signed = packet
            .len()
            .checked_sub(REPORT_TAG)
            .ok_or(SrtpError::Malformed)?;
        let end = signed.checked_sub(4).ok_or(SrtpError::Malformed)?;
        if end < REPORT_HEADER {
            return Err(SrtpError::Malformed);
        }
        let number = u32::from_be_bytes([
            packet[end],
            packet[end + 1],
            packet[end + 2],
            packet[end + 3],
        ]);
        let index = u64::from(number & !ENCRYPTED);
        session.report_streams.check(ssrc, index)?;
        let (content, signature) = packet.split_at(signed);
        if !session.reports.verify([content, &[]], signature) {
            return Err(SrtpError::Forged);
        }
        packet.truncate(end);
        if number & ENCRYPTED != 0 {
            session
                .reports
                .apply(ssrc, index, &mut packet[REPORT_HEADER..]);
        }
        session.report_streams.accept(ssrc, index);
        Ok(())
    }
}

/// Part of the number of an audio packet that is signed but not sent.
fn rollover(index: u64) -> [u8; 4] {
    ((index >> 16) as u32).to_be_bytes()
}

fn report_sender(packet: &[u8]) -> Result<u32, SrtpError> {
    match packet {
        [_, _, _, _, a, b, c, d, ..] => Ok(u32::from_be_bytes([*a, *b, *c, *d])),
        _ => Err(SrtpError::Malformed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn pair(suite: Suite) -> (Protector, Unprotector) {
        let key = KeyMaterial::random();
        (Protector::new(suite, &key), Unprotector::new(suite, &key))
    }

    fn packet(sequence: u16, payload: &[u8]) -> Vec<u8> {
        Header {
            payload_type: 0,
            marker: false,
            sequence,
            timestamp: 1,
            ssrc: 0xcafe,
        }
        .with_payload(payload)
    }

    #[test]
    fn what_is_protected_can_be_read_only_with_the_key() {
        for (suite, tag) in Suite::ALL.into_iter().zip([10, 4]) {
            let (mut protector, mut unprotector) = pair(suite);
            let clear = packet(1, b"the content of a call");
            let mut data = clear.clone();
            protector.protect(&mut data).unwrap();
            assert_eq!(data.len(), clear.len() + tag);
            assert_eq!(data[..12], clear[..12]);
            assert_ne!(data[12..clear.len()], clear[12..]);

            let mut stranger = pair(suite).1;
            assert_eq!(
                stranger.unprotect(&mut data.clone()),
                Err(SrtpError::Forged)
            );
            unprotector.unprotect(&mut data).unwrap();
            assert_eq!(data, clear);
        }
    }

    #[test]
    fn changed_or_repeated_packets_are_refused() {
        let (mut protector, mut unprotector) = pair(Suite::AesCm128HmacSha1_80);
        let mut data = packet(1, b"audio");
        protector.protect(&mut data).unwrap();
        for index in 0..data.len() {
            let mut changed = data.clone();
            changed[index] ^= 1;
            assert!(unprotector.unprotect(&mut changed).is_err(), "{index}");
        }
        unprotector.unprotect(&mut data.clone()).unwrap();
        assert_eq!(unprotector.unprotect(&mut data), Err(SrtpError::Replayed));
        let mut again = packet(1, b"other");
        assert_eq!(protector.protect(&mut again), Err(SrtpError::Replayed));
    }

    #[test]
    fn long_calls_and_disorder_are_followed() {
        let (mut protector, mut unprotector) = pair(Suite::AesCm128HmacSha1_32);
        let mut late = None;
        for number in 0..70_000_u32 {
            let clear = packet(number as u16, &number.to_be_bytes());
            let mut data = clear.clone();
            protector.protect(&mut data).unwrap();
            // One packet in a thousand arrives after the next one, including
            // when the numbers go back to zero.
            if number % 1000 == 535 {
                late = Some((data, clear));
                continue;
            }
            for (mut data, clear) in std::iter::once((data, clear)).chain(late.take()) {
                unprotector.unprotect(&mut data).unwrap();
                assert_eq!(data, clear);
            }
        }
    }

    #[test]
    fn reports_are_protected_too() {
        let (mut protector, mut unprotector) = pair(Suite::AesCm128HmacSha1_32);
        let clear = [&[0x80, 201, 0, 3][..], &[7; 12]].concat();
        for _ in 0..3 {
            let mut data = clear.clone();
            protector.protect_report(&mut data).unwrap();
            assert_eq!(data.len(), clear.len() + 14);
            assert_ne!(data[8..16], clear[8..16]);
            let mut copy = data.clone();
            unprotector.unprotect_report(&mut data).unwrap();
            assert_eq!(data, clear);
            assert_eq!(
                unprotector.unprotect_report(&mut copy),
                Err(SrtpError::Replayed)
            );
        }
    }

    proptest! {
        #[test]
        fn no_packet_makes_it_panic(data: Vec<u8>) {
            let (mut protector, mut unprotector) = pair(Suite::AesCm128HmacSha1_80);
            let _ = protector.protect(&mut data.clone());
            let _ = protector.protect_report(&mut data.clone());
            let _ = unprotector.unprotect(&mut data.clone());
            let _ = unprotector.unprotect_report(&mut data.clone());
        }
    }
}
