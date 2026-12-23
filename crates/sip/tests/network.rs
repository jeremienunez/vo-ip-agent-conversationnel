//! What happens when messages are lost, repeated or make no sense. The other
//! side is a bare socket, so that it can misbehave.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::net::Ipv4Addr;
use std::time::Duration;

use support::{phones, soon, Phone, ANSWER, OFFER};
use tokio::net::{TcpListener, UdpSocket};
use tokio::time::timeout;
use voip_sip::transport::{Transport, TransportConfig};
use voip_sip::{LegEvent, Message, NameAddr, Peer, Protocol, Response, StatusCode};

struct Raw(UdpSocket);

impl Raw {
    async fn connect(phone: &Phone) -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let address = phone.peer(Protocol::Udp).address;
        socket.connect(address).await.unwrap();
        Self(socket)
    }

    async fn send(&self, text: &str) {
        self.0.send(text.as_bytes()).await.unwrap();
    }

    async fn receive(&self) -> Message {
        let mut buffer = vec![0; 65_535];
        let length = soon(self.0.recv(&mut buffer)).await.unwrap();
        Message::parse(&buffer[..length]).unwrap()
    }

    async fn response(&self) -> Response {
        match self.receive().await {
            Message::Response(response) => response,
            Message::Request(request) => panic!("{request:?}"),
        }
    }

    async fn is_silent(&self) -> bool {
        let mut buffer = [0; 1];
        timeout(Duration::from_millis(150), self.0.recv(&mut buffer))
            .await
            .is_err()
    }
}

fn request(method: &str, extra: &str, body: &str) -> String {
    let content = if body.is_empty() {
        ""
    } else {
        "Content-Type: application/sdp\r\n"
    };
    format!(
        "{method} sip:bob@pbx.test SIP/2.0\r\n\
         Via: SIP/2.0/UDP 192.0.2.9:5060;branch=z9hG4bK-{method};rport\r\n\
         From: <sip:raw@pbx.test>;tag=raw\r\nTo: <sip:bob@pbx.test>\r\n\
         Contact: <sip:raw@192.0.2.9>\r\nCall-ID: raw-1\r\nCSeq: 1 {method}\r\n\
         {extra}{content}Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

#[tokio::test]
async fn a_repeated_invite_is_one_call() {
    let (_, mut bob) = phones().await;
    let raw = Raw::connect(&bob).await;
    raw.send(&request("INVITE", "", OFFER)).await;
    assert_eq!(raw.response().await.status, StatusCode::TRYING);
    let callee = bob.next_call().await;
    callee.leg.ring().await.unwrap();
    let ringing = raw.response().await;
    assert_eq!(ringing.status, StatusCode::RINGING);
    // The answer comes back through the router of the phone.
    let port = raw.0.local_addr().unwrap().port().to_string();
    assert_eq!(ringing.via().unwrap().params.get("rport"), Some(&*port));

    raw.send(&request("INVITE", "", OFFER)).await;
    assert_eq!(raw.response().await.status, StatusCode::RINGING);
    assert!(bob.incoming.try_recv().is_err());
}

#[tokio::test]
async fn an_answer_never_acknowledged_ends_the_call() {
    let (_, mut bob) = phones().await;
    let raw = Raw::connect(&bob).await;
    raw.send(&request("INVITE", "", OFFER)).await;
    assert_eq!(raw.response().await.status, StatusCode::TRYING);
    let mut callee = bob.next_call().await;
    callee.leg.accept(ANSWER).await.unwrap();
    let mut answers = 0;
    let bye = loop {
        match raw.receive().await {
            Message::Response(response) => {
                assert_eq!(response.status, StatusCode::OK);
                answers += 1;
            }
            Message::Request(request) => break request,
        }
    };
    assert!(answers > 3, "{answers}");
    assert_eq!(bye.method.as_str(), "BYE");
    assert!(matches!(
        callee.next().await,
        LegEvent::Ended { status: None, .. }
    ));
}

#[tokio::test]
async fn a_request_is_repeated_until_answered() {
    let (alice, _) = phones().await;
    let raw = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let peer = Peer {
        protocol: Protocol::Udp,
        address: raw.local_addr().unwrap(),
    };
    let to = NameAddr::parse("<sip:raw@pbx.test>").unwrap();
    let mut caller = alice.call_peer(to, peer, None);

    let mut buffer = vec![0; 65_535];
    let mut invites = Vec::new();
    for _ in 0..3 {
        let (length, _) = soon(raw.recv_from(&mut buffer)).await.unwrap();
        invites.push(buffer[..length].to_vec());
    }
    assert!(invites.iter().all(|invite| *invite == invites[0]));

    // The refusal is repeated too: each copy must be acknowledged.
    let Ok(Message::Request(invite)) = Message::parse(&invites[0]) else {
        panic!("not a request");
    };
    let busy = invite.response(StatusCode::BUSY_HERE).with_to_tag("x");
    for _ in 0..2 {
        raw.send_to(&busy.to_bytes(), alice.peer(Protocol::Udp).address)
            .await
            .unwrap();
        loop {
            let (length, _) = soon(raw.recv_from(&mut buffer)).await.unwrap();
            if buffer[..length].starts_with(b"ACK ") {
                break;
            }
        }
    }
    assert!(matches!(caller.next().await, LegEvent::Ended { .. }));
}

#[tokio::test]
async fn silence_ends_in_a_timeout() {
    let (alice, _) = phones().await;
    let silent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let peer = Peer {
        protocol: Protocol::Udp,
        address: silent.local_addr().unwrap(),
    };
    let to = NameAddr::parse("<sip:nobody@pbx.test>").unwrap();
    let mut caller = alice.call_peer(to.clone(), peer, None);
    assert!(matches!(
        caller.next().await,
        LegEvent::Ended {
            status: Some(StatusCode::REQUEST_TIMEOUT),
            ..
        }
    ));

    // Nobody listens there: a TCP connection says it at once.
    let closed = Peer {
        protocol: Protocol::Tcp,
        address: silent.local_addr().unwrap(),
    };
    let mut caller = alice.call_peer(to, closed, None);
    assert!(matches!(
        caller.next().await,
        LegEvent::Ended {
            status: Some(StatusCode::SERVICE_UNAVAILABLE),
            ..
        }
    ));
}

#[tokio::test]
async fn requests_that_need_no_decision_are_answered_alone() {
    let (_, mut bob) = phones().await;
    let raw = Raw::connect(&bob).await;
    for (message, expected) in [
        (request("OPTIONS", "", ""), StatusCode::OK),
        (request("BYE", "", ""), StatusCode::NO_SUCH_CALL),
        (request("CANCEL", "", ""), StatusCode::NO_SUCH_CALL),
        (request("PUBLISH", "", ""), StatusCode::METHOD_NOT_ALLOWED),
        (
            request("INVITE", "Require: 100rel\r\n", OFFER),
            StatusCode::BAD_EXTENSION,
        ),
        (
            request("OPTIONS", "", "").replace("CSeq: 1 OPTIONS", "CSeq: 1 BYE"),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        raw.send(&message).await;
        let response = raw.response().await;
        assert_eq!(response.status, expected, "{message}");
        if expected == StatusCode::BAD_EXTENSION {
            assert_eq!(response.headers.get("Unsupported"), Some("100rel"));
            raw.send(&request("INVITE", "", "").replace("INVITE", "ACK"))
                .await;
        }
    }
    assert!(bob.incoming.try_recv().is_err());
}

#[tokio::test]
async fn garbage_gets_no_answer() {
    let (_, bob) = phones().await;
    let raw = Raw::connect(&bob).await;
    for text in ["\r\n\r\n", "hello", "GET / HTTP/1.1\r\n\r\n", "\0\0"] {
        raw.send(text).await;
    }
    raw.send(&request("ACK", "", "")).await;
    raw.send("SIP/2.0 200 OK\r\nCSeq: 1 INVITE\r\n\r\n").await;
    assert!(raw.is_silent().await);
}

/// "Any port" means one that is free for UDP and for TCP.
#[tokio::test]
async fn any_port_avoids_those_of_other_programs() {
    let any_port = (Ipv4Addr::LOCALHOST, 0).into();
    let mut taken = Vec::new();
    for _ in 0..400 {
        taken.push(TcpListener::bind(any_port).await.unwrap());
    }
    for _ in 0..300 {
        let config = TransportConfig {
            bind: any_port,
            advertised_ip: Ipv4Addr::LOCALHOST.into(),
            tls: None,
            tls_client: None,
        };
        let (transport, _received) = Transport::bind(config).await.unwrap();
        transport.stop();
    }
}

#[tokio::test]
async fn a_chosen_port_must_be_free() {
    let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let config = TransportConfig {
        bind: taken.local_addr().unwrap(),
        advertised_ip: Ipv4Addr::LOCALHOST.into(),
        tls: None,
        tls_client: None,
    };
    let error = Transport::bind(config).await.err().unwrap();
    assert_eq!(error.kind(), std::io::ErrorKind::AddrInUse);
}
