//! Requests written by hand, for what a well-behaved phone never does.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use md5::{Digest, Md5};
use tokio::net::UdpSocket;
use uuid::Uuid;

use voip_common::digest::ha1;

use crate::DOMAIN;

/// A phone that sends one datagram at a time.
pub struct RawPhone {
    user: String,
    socket: UdpSocket,
}

impl RawPhone {
    pub async fn new(server: SocketAddr, user: &str) -> Self {
        Self::at(Ipv4Addr::LOCALHOST.into(), server, user).await
    }

    /// A phone at another address of this machine, such as 127.0.0.2.
    pub async fn at(ip: IpAddr, server: SocketAddr, user: &str) -> Self {
        let socket = UdpSocket::bind((ip, 0)).await.unwrap();
        socket.connect(server).await.unwrap();
        Self {
            user: user.to_string(),
            socket,
        }
    }

    /// Send a REGISTER and return the answer.
    pub async fn register(&self, authorization: Option<&str>) -> String {
        self.send(&self.request("REGISTER", "", authorization))
            .await;
        self.receive().await.expect("no answer to REGISTER")
    }

    /// A new request, to the server or to one of its subscribers.
    pub fn request(&self, method: &str, callee: &str, authorization: Option<&str>) -> String {
        let user = &self.user;
        let me = self.address();
        let (branch, tag, call_id) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let (uri, to) = if callee.is_empty() {
            (DOMAIN.to_string(), format!("{user}@{DOMAIN}"))
        } else {
            (format!("{callee}@{DOMAIN}"), format!("{callee}@{DOMAIN}"))
        };
        let authorization = authorization
            .map(|value| format!("Authorization: {value}\r\n"))
            .unwrap_or_default();
        format!(
            "{method} sip:{uri} SIP/2.0\r\n\
             Via: SIP/2.0/UDP {me};branch=z9hG4bK{branch}\r\n\
             Max-Forwards: 70\r\n\
             From: <sip:{user}@{DOMAIN}>;tag={tag}\r\n\
             To: <sip:{to}>\r\n\
             Call-ID: {call_id}\r\n\
             CSeq: 1 {method}\r\n\
             Contact: <sip:{user}@{me}>\r\n\
             Expires: 300\r\n\
             {authorization}Content-Length: 0\r\n\r\n"
        )
    }

    pub async fn send(&self, message: impl AsRef<[u8]>) {
        self.socket.send(message.as_ref()).await.unwrap();
    }

    pub fn address(&self) -> SocketAddr {
        self.socket.local_addr().unwrap()
    }

    /// Next message received. `None` when nothing comes.
    pub async fn receive(&self) -> Option<String> {
        self.receive_within(Duration::from_secs(5)).await
    }

    pub async fn receive_within(&self, delay: Duration) -> Option<String> {
        let mut buffer = vec![0; 65_535];
        let length = tokio::time::timeout(delay, self.socket.recv(&mut buffer))
            .await
            .ok()?
            .unwrap();
        // A body may contain anything.
        Some(String::from_utf8_lossy(&buffer[..length]).into_owned())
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

/// Answer of `user` to `challenge`, to register.
pub fn authorization(user: &str, password: &str, challenge: &str, count: &str) -> String {
    let target = ("REGISTER", format!("sip:{DOMAIN}"));
    proof(user, password, challenge, count, target)
}

/// Answer of `user` to `challenge` (RFC 2617 §3.2.2), for a method and an
/// address.
pub fn proof(
    user: &str,
    password: &str,
    challenge: &str,
    count: &str,
    (method, uri): (&str, String),
) -> String {
    let (nonce, opaque) = (
        parameter(challenge, "nonce"),
        parameter(challenge, "opaque"),
    );
    let response = md5_hex(&format!(
        "{}:{nonce}:{count}:cafe:auth:{}",
        ha1(user, DOMAIN, password),
        md5_hex(&format!("{method}:{uri}"))
    ));
    format!(
        "Digest username=\"{user}\", realm=\"{DOMAIN}\", nonce=\"{nonce}\", uri=\"{uri}\", \
         response=\"{response}\", cnonce=\"cafe\", nc={count}, qop=auth, algorithm=MD5, \
         opaque=\"{opaque}\""
    )
}
