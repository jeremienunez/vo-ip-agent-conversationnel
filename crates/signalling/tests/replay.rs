//! A REGISTER captured on the network must not let anyone else register: they
//! would receive the calls of the subscriber.

mod support;

use std::time::Duration;

use md5::{Digest, Md5};
use support::{Platform, DOMAIN};
use tokio::net::UdpSocket;
use uuid::Uuid;

use voip_common::digest::ha1;

struct RawPhone {
    socket: UdpSocket,
}

impl RawPhone {
    async fn new(platform: &Platform) -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        socket.connect(platform.sip_addr).await.unwrap();
        Self { socket }
    }

    /// Send a REGISTER for alice and return the answer.
    async fn register(&self, authorization: Option<&str>) -> String {
        let contact = self.socket.local_addr().unwrap();
        let (branch, tag, call_id) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let authorization = authorization
            .map(|value| format!("Authorization: {value}\r\n"))
            .unwrap_or_default();
        let request = format!(
            "REGISTER sip:{DOMAIN} SIP/2.0\r\n\
             Via: SIP/2.0/UDP {contact};branch=z9hG4bK{branch}\r\n\
             Max-Forwards: 70\r\n\
             From: <sip:alice@{DOMAIN}>;tag={tag}\r\n\
             To: <sip:alice@{DOMAIN}>\r\n\
             Call-ID: {call_id}\r\n\
             CSeq: 1 REGISTER\r\n\
             Contact: <sip:alice@{contact}>\r\n\
             Expires: 300\r\n\
             {authorization}Content-Length: 0\r\n\r\n"
        );
        self.socket.send(request.as_bytes()).await.unwrap();
        let mut buffer = vec![0; 4096];
        let length = tokio::time::timeout(Duration::from_secs(5), self.socket.recv(&mut buffer))
            .await
            .expect("no answer to REGISTER")
            .unwrap();
        String::from_utf8(buffer[..length].to_vec()).unwrap()
    }
}

fn parameter<'a>(message: &'a str, name: &str) -> &'a str {
    let start = message.find(&format!("{name}=\"")).unwrap() + name.len() + 2;
    message[start..].split('"').next().unwrap()
}

fn md5_hex(text: &str) -> String {
    Md5::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Correct answer of alice to `challenge` (RFC 2617 §3.2.2).
fn authorization(challenge: &str, count: &str) -> String {
    let (nonce, opaque) = (
        parameter(challenge, "nonce"),
        parameter(challenge, "opaque"),
    );
    let uri = format!("sip:{DOMAIN}");
    let response = md5_hex(&format!(
        "{}:{nonce}:{count}:cafe:auth:{}",
        ha1("alice", DOMAIN, "alice-pw"),
        md5_hex(&format!("REGISTER:{uri}"))
    ));
    format!(
        "Digest username=\"alice\", realm=\"{DOMAIN}\", nonce=\"{nonce}\", uri=\"{uri}\", \
         response=\"{response}\", cnonce=\"cafe\", nc={count}, qop=auth, algorithm=MD5, \
         opaque=\"{opaque}\""
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_captured_registration_cannot_be_replayed() {
    let platform = Platform::start().await;
    let alice = RawPhone::new(&platform).await;
    let thief = RawPhone::new(&platform).await;

    let challenge = alice.register(None).await;
    assert!(challenge.starts_with("SIP/2.0 401"), "{challenge}");
    let captured = authorization(&challenge, "00000001");
    let accepted = alice.register(Some(&captured)).await;
    assert!(accepted.starts_with("SIP/2.0 200"), "{accepted}");

    let replayed = thief.register(Some(&captured)).await;
    assert!(replayed.starts_with("SIP/2.0 401"), "{replayed}");

    // Alice can still refresh her registration with the same challenge.
    let refreshed = authorization(&challenge, "00000002");
    let accepted = alice.register(Some(&refreshed)).await;
    assert!(accepted.starts_with("SIP/2.0 200"), "{accepted}");

    // A nonce that this server never issued.
    let forged = challenge.replace(parameter(&challenge, "nonce"), &"0f".repeat(16));
    let forged = thief
        .register(Some(&authorization(&forged, "00000001")))
        .await;
    assert!(forged.starts_with("SIP/2.0 401"), "{forged}");
}
