//! REGISTER requests written by hand, for what a well-behaved phone never does.

use std::time::Duration;

use md5::{Digest, Md5};
use tokio::net::UdpSocket;
use uuid::Uuid;

use voip_common::digest::ha1;

use crate::support::{Platform, DOMAIN};

/// A phone that only registers, one datagram at a time.
pub struct RawPhone {
    user: String,
    socket: UdpSocket,
}

impl RawPhone {
    pub async fn new(platform: &Platform, user: &str) -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        socket.connect(platform.sip_addr).await.unwrap();
        Self {
            user: user.to_string(),
            socket,
        }
    }

    /// Send a REGISTER and return the answer.
    pub async fn register(&self, authorization: Option<&str>) -> String {
        let user = &self.user;
        let contact = self.socket.local_addr().unwrap();
        let (branch, tag, call_id) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let authorization = authorization
            .map(|value| format!("Authorization: {value}\r\n"))
            .unwrap_or_default();
        let request = format!(
            "REGISTER sip:{DOMAIN} SIP/2.0\r\n\
             Via: SIP/2.0/UDP {contact};branch=z9hG4bK{branch}\r\n\
             Max-Forwards: 70\r\n\
             From: <sip:{user}@{DOMAIN}>;tag={tag}\r\n\
             To: <sip:{user}@{DOMAIN}>\r\n\
             Call-ID: {call_id}\r\n\
             CSeq: 1 REGISTER\r\n\
             Contact: <sip:{user}@{contact}>\r\n\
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

pub fn parameter<'a>(message: &'a str, name: &str) -> &'a str {
    let start = message.find(&format!("{name}=\"")).unwrap() + name.len() + 2;
    message[start..].split('"').next().unwrap()
}

fn md5_hex(text: &str) -> String {
    Md5::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Answer of `user` to `challenge` (RFC 2617 §3.2.2).
pub fn authorization(user: &str, password: &str, challenge: &str, count: &str) -> String {
    let (nonce, opaque) = (
        parameter(challenge, "nonce"),
        parameter(challenge, "opaque"),
    );
    let uri = format!("sip:{DOMAIN}");
    let response = md5_hex(&format!(
        "{}:{nonce}:{count}:cafe:auth:{}",
        ha1(user, DOMAIN, password),
        md5_hex(&format!("REGISTER:{uri}"))
    ));
    format!(
        "Digest username=\"{user}\", realm=\"{DOMAIN}\", nonce=\"{nonce}\", uri=\"{uri}\", \
         response=\"{response}\", cnonce=\"cafe\", nc={count}, qop=auth, algorithm=MD5, \
         opaque=\"{opaque}\""
    )
}
