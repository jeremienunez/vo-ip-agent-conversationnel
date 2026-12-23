//! Two phones that hear each other through the relay, over real sockets.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use tokio::net::UdpSocket;
use tokio::time::{sleep, timeout};
use voip_media::rtp::Header;
use voip_media::sdp::{parse, CryptoLine, Media};
use voip_media::srtp::{KeyMaterial, Protector, Suite, Unprotector};
use voip_media::{Encryption, MediaLeg, MediaRelay, RelayConfig};

const LOCALHOST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const PCMU: u8 = 0;
const PCMA: u8 = 8;

/// The phone at the other end of a leg.
struct Phone {
    audio: UdpSocket,
    reports: UdpSocket,
    /// Where the relay listens.
    relay: SocketAddr,
    sequence: u16,
}

impl Phone {
    async fn new() -> Self {
        Self {
            audio: UdpSocket::bind((LOCALHOST, 0)).await.unwrap(),
            reports: UdpSocket::bind((LOCALHOST, 0)).await.unwrap(),
            relay: (LOCALHOST, 0).into(),
            sequence: 0,
        }
    }

    fn sdp(&self, codec: u8, extra: &str) -> String {
        let audio = self.audio.local_addr().unwrap().port();
        let reports = self.reports.local_addr().unwrap().port();
        let protocol = if extra.contains("crypto") {
            "RTP/SAVP"
        } else {
            "RTP/AVP"
        };
        format!(
            "v=0\r\nc=IN IP4 127.0.0.1\r\nm=audio {audio} {protocol} {codec}\r\n\
             a=rtcp:{reports}\r\n{extra}"
        )
    }

    fn packet(&mut self, codec: u8, payload: &[u8]) -> Vec<u8> {
        self.sequence += 1;
        Header {
            payload_type: codec,
            marker: false,
            sequence: self.sequence,
            timestamp: u32::from(self.sequence) * 160,
            ssrc: 1234,
        }
        .with_payload(payload)
    }

    async fn say(&mut self, codec: u8, payload: &[u8]) {
        let packet = self.packet(codec, payload);
        self.audio.send_to(&packet, self.relay).await.unwrap();
    }

    /// Codec and content of the next packet. `None` after a silence.
    async fn hear(&self) -> Option<(u8, Vec<u8>)> {
        let packet = receive(&self.audio).await?;
        let (header, start) = Header::parse(&packet).unwrap();
        Some((header.payload_type, packet[start..].to_vec()))
    }
}

async fn receive(socket: &UdpSocket) -> Option<Vec<u8>> {
    let mut buffer = vec![0; 2048];
    let wait = Duration::from_millis(200);
    let (length, _) = timeout(wait, socket.recv_from(&mut buffer))
        .await
        .ok()?
        .unwrap();
    buffer.truncate(length);
    Some(buffer)
}

fn relay() -> MediaRelay {
    MediaRelay::new(RelayConfig {
        bind_ip: LOCALHOST,
        advertised_ip: LOCALHOST,
        ports: 42_000..=42_999,
    })
}

fn audio(sdp: &str) -> Media {
    parse(sdp).unwrap().audio().unwrap().1.clone()
}

fn crypto(key: &KeyMaterial) -> String {
    let line = CryptoLine {
        tag: 1,
        suite: Suite::AesCm128HmacSha1_80,
        key: key.clone(),
    };
    format!("a=crypto:{line}\r\n")
}

/// Alice calls Bob, each with a codec and more lines of description. Returns
/// also what the relay said to each of them.
async fn call(
    (codec_a, extra_a): (u8, &str),
    (codec_b, extra_b): (u8, &str),
    encryption: Encryption,
) -> ((Phone, MediaLeg, Media), (Phone, MediaLeg, Media)) {
    let relay = relay();
    let (mut alice, mut bob) = (Phone::new().await, Phone::new().await);
    let leg_a = relay.open(LOCALHOST, Encryption::OnRequest).await.unwrap();
    let leg_b = relay.open(LOCALHOST, encryption).await.unwrap();
    let wanted = leg_a.receive_offer(&alice.sdp(codec_a, extra_a)).unwrap();
    let offer = audio(&leg_b.offer(&wanted));
    leg_b.receive_answer(&bob.sdp(codec_b, extra_b)).unwrap();
    let answer = audio(&leg_a.answer(&leg_b).unwrap());
    MediaLeg::connect(&leg_a, &leg_b);
    alice.relay = (answer.address.unwrap(), answer.port).into();
    bob.relay = (offer.address.unwrap(), offer.port).into();
    ((alice, leg_a, answer), (bob, leg_b, offer))
}

#[tokio::test]
async fn audio_and_reports_cross_the_relay() {
    let ((mut alice, leg_a, _), (mut bob, leg_b, _)) =
        call((PCMU, ""), (PCMU, ""), Encryption::OnRequest).await;
    alice.say(PCMU, b"hello").await;
    assert_eq!(bob.hear().await, Some((PCMU, b"hello".to_vec())));
    bob.say(PCMU, b"hi").await;
    assert_eq!(alice.hear().await, Some((PCMU, b"hi".to_vec())));

    let report = [0x80, 201, 0, 1, 0, 0, 0, 9];
    let destination = SocketAddr::new(alice.relay.ip(), alice.relay.port() + 1);
    alice.reports.send_to(&report, destination).await.unwrap();
    assert_eq!(receive(&bob.reports).await, Some(report.to_vec()));

    let (from_alice, from_bob) = (leg_a.report(), leg_b.report());
    assert_eq!(from_alice.received.packets_received, 1);
    assert_eq!((from_alice.packets_sent, from_bob.packets_sent), (1, 1));
    assert!(leg_a.idle_for() < Duration::from_secs(1));
}

#[tokio::test]
async fn g711_variants_are_converted() {
    use voip_media::codec::g711::{decode_ulaw, encode_alaw};
    let ((mut alice, _leg_a, _), (bob, _leg_b, _)) =
        call((PCMA, ""), (PCMU, ""), Encryption::OnRequest).await;
    alice.say(PCMA, &[encode_alaw(8000); 160]).await;
    let (codec, heard) = bob.hear().await.unwrap();
    assert_eq!((codec, heard.len()), (PCMU, 160));
    assert!((decode_ulaw(heard[0]) - 8000).abs() < 400);
}

#[tokio::test]
async fn a_phone_behind_a_router_is_followed_but_strangers_are_not() {
    let ((mut alice, _leg_a, _), (bob, _leg_b, _)) =
        call((PCMU, ""), (PCMU, ""), Encryption::OnRequest).await;
    alice.say(PCMU, b"1").await;
    assert!(bob.hear().await.is_some());

    // Someone else on the same machine: Alice is talking, they are ignored.
    let intruder = UdpSocket::bind((LOCALHOST, 0)).await.unwrap();
    let packet = alice.packet(PCMU, b"intruder");
    intruder.send_to(&packet, alice.relay).await.unwrap();
    assert_eq!(bob.hear().await, None);

    // The router gave another port to Alice, who stopped using the first.
    sleep(Duration::from_millis(400)).await;
    intruder.send_to(&packet, alice.relay).await.unwrap();
    assert!(bob.hear().await.is_some());

    // From another address, never.
    let stranger = UdpSocket::bind("127.0.0.2:0").await.unwrap();
    sleep(Duration::from_millis(600)).await;
    stranger.send_to(&packet, alice.relay).await.unwrap();
    assert_eq!(bob.hear().await, None);
}

#[tokio::test]
async fn an_encrypted_phone_talks_with_one_that_is_not() {
    let key = KeyMaterial::random();
    let ((mut alice, _leg_a, _), (mut bob, leg_b, offer)) =
        call((PCMU, ""), (PCMU, &crypto(&key)), Encryption::Offered).await;
    let suite = Suite::AesCm128HmacSha1_80;
    let theirs = &offer.crypto.iter().find(|c| c.suite == suite).unwrap().key;

    alice.say(PCMU, b"in clear").await;
    let mut packet = receive(&bob.audio).await.unwrap();
    assert!(!packet.windows(8).any(|part| part == b"in clear"));
    Unprotector::new(suite, theirs)
        .unprotect(&mut packet)
        .unwrap();
    assert!(packet.ends_with(b"in clear"));

    // What is not encrypted with the right key is not relayed.
    bob.say(PCMU, b"forged").await;
    assert_eq!(alice.hear().await, None);
    let mut packet = bob.packet(PCMU, b"secret");
    Protector::new(suite, &key).protect(&mut packet).unwrap();
    bob.audio.send_to(&packet, bob.relay).await.unwrap();
    assert_eq!(alice.hear().await, Some((PCMU, b"secret".to_vec())));
    assert_eq!(leg_b.report().received.packets_received, 1);
}

#[tokio::test]
async fn a_leg_that_is_closed_gives_its_ports_back() {
    let relay = MediaRelay::new(RelayConfig {
        bind_ip: LOCALHOST,
        advertised_ip: LOCALHOST,
        ports: 43_000..=43_001,
    });
    let leg = relay.open(LOCALHOST, Encryption::OnRequest).await.unwrap();
    assert!(relay.open(LOCALHOST, Encryption::OnRequest).await.is_err());
    drop(leg);
    for _ in 0..50 {
        if relay.open(LOCALHOST, Encryption::OnRequest).await.is_ok() {
            return;
        }
        sleep(Duration::from_millis(10)).await;
    }
    panic!("the ports were not released");
}
