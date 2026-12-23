//! What happens when messages are lost, repeated or make no sense. The other
//! side is a bare socket, so that it can misbehave.
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use crate::support::{answered, phones, soon, Phone, ANSWER, OFFER};
use tokio::net::{TcpListener, UdpSocket};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};
use voip_sip::endpoint::LegError;
use voip_sip::message::Method;
use voip_sip::transport::{Transport, TransportConfig};
use voip_sip::{LegEvent, Message, NameAddr, Peer, Protocol, Request, Response, StatusCode};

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

    /// Skip the messages until the one that `expected` recognizes.
    async fn find<T>(&self, expected: impl Fn(Message) -> Option<T>) -> T {
        loop {
            if let Some(found) = expected(self.receive().await) {
                return found;
            }
        }
    }

    async fn find_response(&self, status: StatusCode) -> Response {
        self.find(|message| match message {
            Message::Response(response) if response.status == status => Some(response),
            _ => None,
        })
        .await
    }

    async fn find_request(&self, method: &Method) -> Request {
        self.find(|message| match message {
            Message::Request(request) if request.method == *method => Some(request),
            _ => None,
        })
        .await
    }

    /// Send `text` until the message that `expected` recognizes arrives.
    async fn insist<T>(&self, text: &str, expected: impl Fn(Message) -> Option<T>) -> T {
        let conversation = async {
            loop {
                self.send(text).await;
                let answer = self.find(&expected);
                if let Ok(found) = timeout(Duration::from_millis(100), answer).await {
                    return found;
                }
            }
        };
        soon(conversation).await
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

/// Request of the caller, once the call was answered.
fn in_dialog(method: &str, number: u32, answer: &Response) -> String {
    let to = answer.headers.get("To").unwrap();
    request(method, "", "")
        .replace("To: <sip:bob@pbx.test>", &format!("To: {to}"))
        .replace("CSeq: 1 ", &format!("CSeq: {number} "))
        .replace(";rport", &format!("-{number};rport"))
}

/// Hang-up of someone who answered this call.
fn farewell_of_the_callee(invite: &Request) -> String {
    let header = |name| invite.headers.get(name).unwrap();
    format!(
        "BYE sip:alice@pbx.test SIP/2.0\r\n\
         Via: SIP/2.0/UDP 192.0.2.9:5060;branch=z9hG4bK-{};rport\r\n\
         From: {};tag=raw\r\nTo: {}\r\nCall-ID: {}\r\nCSeq: 1 BYE\r\n\
         Content-Length: 0\r\n\r\n",
        header("Call-ID"),
        header("To"),
        header("From"),
        header("Call-ID"),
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

/// Hanging up before the ACK is forbidden (RFC 3261 §15): the caller may not
/// know yet that the call was answered.
#[tokio::test]
async fn we_hang_up_only_once_our_answer_is_acknowledged() {
    let (_, mut bob) = phones().await;
    let raw = Raw::connect(&bob).await;
    raw.send(&request("INVITE", "", OFFER)).await;
    assert_eq!(raw.response().await.status, StatusCode::TRYING);
    let callee = bob.next_call().await;
    callee.leg.accept(ANSWER).await.unwrap();
    // Whoever hangs up may not wait for the end.
    let impatient = timeout(Duration::from_millis(50), callee.leg.hang_up());
    assert!(impatient.await.is_err());

    let mut answer = raw.response().await;
    for _ in 0..3 {
        assert_eq!(answer.status, StatusCode::OK);
        answer = raw.response().await;
    }
    raw.send(&in_dialog("ACK", 1, &answer)).await;
    raw.find_request(&Method::Bye).await;
}

#[tokio::test]
async fn a_caller_who_hangs_up_has_heard_our_answer() {
    let (_, mut bob) = phones().await;
    let raw = Raw::connect(&bob).await;
    raw.send(&request("INVITE", "", OFFER)).await;
    assert_eq!(raw.response().await.status, StatusCode::TRYING);
    let mut callee = bob.next_call().await;
    callee.leg.accept(ANSWER).await.unwrap();
    let answer = raw.response().await;
    raw.send(&in_dialog("BYE", 2, &answer)).await;
    while raw.response().await.cseq().unwrap().method.as_str() != "BYE" {}
    assert!(matches!(callee.next().await, LegEvent::Ended { .. }));
    // It is not repeated any more.
    assert!(raw.is_silent().await);
}

/// Both sides changed the media at once. Insisting would make the other party
/// wait for an answer that only comes once we give up.
#[tokio::test]
async fn we_let_the_other_party_change_the_media_first() {
    let (_, mut bob) = phones().await;
    let raw = Raw::connect(&bob).await;
    raw.send(&request("INVITE", "", OFFER)).await;
    let mut callee = bob.next_call().await;
    callee.leg.accept(ANSWER).await.unwrap();
    let answer = raw.find_response(StatusCode::OK).await;
    raw.send(&in_dialog("ACK", 1, &answer)).await;

    let leg = callee.leg.clone();
    let change = tokio::spawn(async move { leg.offer(OFFER).await });
    let change_received = raw.find_request(&Method::Invite).await;
    raw.send(&in_dialog("INVITE", 2, &answer)).await;
    // Both are in progress.
    raw.find_response(StatusCode::REQUEST_PENDING).await;
    let refusal = change_received.response(StatusCode::REQUEST_PENDING);
    raw.send(&String::from_utf8(refusal.to_bytes()).unwrap())
        .await;
    // They try again before us, who wait at least 100 ms.
    sleep(Duration::from_millis(30)).await;
    raw.send(&in_dialog("INVITE", 3, &answer)).await;
    assert_eq!(callee.next().await, LegEvent::Offer { sdp: None });

    let refused = Err(LegError::Refused(StatusCode::REQUEST_PENDING));
    assert_eq!(soon(change).await.unwrap(), refused);
    let number = |request: &Request| request.cseq().unwrap().number;
    let another = raw.find(|message| match message {
        Message::Request(request) => (number(&request) > number(&change_received)).then_some(()),
        Message::Response(_) => None,
    });
    let insisted = timeout(Duration::from_millis(150), another).await.is_ok();
    assert!(!insisted, "the change was sent again");
}

/// As soon as it is acknowledged, a phone may hang up. It is done many times,
/// for one of them to be faster than us.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_phone_that_hangs_up_at_once_is_understood() {
    let (alice, _) = phones().await;
    let alice = Arc::new(alice);
    let mut phones = JoinSet::new();
    for _ in 0..32 {
        let alice = Arc::clone(&alice);
        phones.spawn(async move {
            for _ in 0..50 {
                answer_and_hang_up(&alice).await;
            }
        });
    }
    while let Some(phone) = phones.join_next().await {
        phone.unwrap();
    }
}

async fn answer_and_hang_up(alice: &Phone) {
    let raw = Raw::connect(alice).await;
    let peer = Peer {
        protocol: Protocol::Udp,
        address: raw.0.local_addr().unwrap(),
    };
    let to = NameAddr::parse("<sip:raw@pbx.test>").unwrap();
    let mut caller = alice.call_peer(to, peer, None);
    let Message::Request(invite) = raw.receive().await else {
        panic!("a call was expected");
    };
    let answer = invite
        .response(StatusCode::OK)
        .with_to_tag("raw")
        .with_header("Contact", format!("<sip:raw@{}>", peer.address))
        .with_body("application/sdp", ANSWER);
    let answer = String::from_utf8(answer.to_bytes()).unwrap();
    let acknowledged = raw.insist(&answer, |message| match message {
        Message::Request(request) => (request.method == Method::Ack).then_some(()),
        Message::Response(_) => None,
    });
    acknowledged.await;
    let farewell = farewell_of_the_callee(&invite);
    let status = raw.insist(&farewell, |message| match message {
        Message::Response(response) => Some(response.status),
        Message::Request(_) => None,
    });
    assert_eq!(status.await, StatusCode::OK);
    assert_eq!(caller.next().await, answered());
    assert!(matches!(caller.next().await, LegEvent::Ended { .. }));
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
