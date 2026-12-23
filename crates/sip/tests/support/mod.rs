//! Two phones that talk to each other on this machine.
#![allow(dead_code)]

use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::timeout;
use voip_sip::auth::Login;
use voip_sip::endpoint::OutgoingCall;
use voip_sip::transaction::{ServerTransaction, Timers};
use voip_sip::transport::{server_config, trusting_client_config, TlsListener, TransportConfig};
use voip_sip::{
    CallLeg, Endpoint, EndpointConfig, Incoming, LegEvent, LegId, NameAddr, Peer, Protocol, SipUri,
};

/// Fast retransmissions, to test the losses without waiting.
pub const TIMERS: Timers = Timers {
    t1: Duration::from_millis(20),
    t2: Duration::from_millis(100),
    t4: Duration::from_millis(100),
};

pub const OFFER: &str = "v=0\r\no=- 1 1 IN IP4 127.0.0.1\r\ns=offer\r\n";
pub const ANSWER: &str = "v=0\r\no=- 2 1 IN IP4 127.0.0.1\r\ns=answer\r\n";

pub struct Phone {
    pub endpoint: Endpoint,
    pub incoming: mpsc::Receiver<Incoming>,
    name: String,
}

pub struct Leg {
    pub leg: CallLeg,
    events: mpsc::UnboundedReceiver<(LegId, LegEvent)>,
}

/// Two phones that share a certificate, and so trust each other.
pub async fn phones() -> (Phone, Phone) {
    let directory = tempfile::tempdir().unwrap();
    let certificate = directory.path().join("cert.pem");
    let key = directory.path().join("key.pem");
    let certified = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    std::fs::write(&certificate, certified.cert.pem()).unwrap();
    std::fs::write(&key, certified.signing_key.serialize_pem()).unwrap();
    let any_port = (Ipv4Addr::LOCALHOST, 0).into();
    let transport = TransportConfig {
        bind: any_port,
        advertised_ip: Ipv4Addr::LOCALHOST.into(),
        tls: Some(TlsListener {
            bind: any_port,
            server: server_config(&certificate, &key).unwrap(),
        }),
        tls_client: Some(trusting_client_config(&certificate).unwrap()),
    };
    (
        phone("alice", transport.clone()).await,
        phone("bob", transport).await,
    )
}

async fn phone(name: &str, transport: TransportConfig) -> Phone {
    let (endpoint, incoming) = Endpoint::start(EndpointConfig {
        transport,
        user_agent: "test".into(),
        contact_user: Some(name.into()),
        timers: TIMERS,
    })
    .await
    .unwrap();
    Phone {
        endpoint,
        incoming,
        name: name.into(),
    }
}

impl Phone {
    pub fn address(&self) -> NameAddr {
        NameAddr::new(SipUri::new(Some(&self.name), "pbx.test", None))
    }

    pub fn peer(&self, protocol: Protocol) -> Peer {
        Peer {
            protocol,
            address: self.endpoint.transport().advertised(protocol),
        }
    }

    pub fn call(&self, callee: &Phone, protocol: Protocol) -> Leg {
        self.call_peer(callee.address(), callee.peer(protocol), None)
    }

    pub fn call_peer(&self, to: NameAddr, peer: Peer, login: Option<Login>) -> Leg {
        let (events_tx, events) = mpsc::unbounded_channel();
        let call = OutgoingCall {
            uri: to.uri.clone(),
            peer,
            from: self.address(),
            to,
            sdp: OFFER.into(),
            login,
        };
        let leg = self.endpoint.call(call, events_tx);
        Leg { leg, events }
    }

    pub async fn next_call(&mut self) -> Leg {
        match soon(self.incoming.recv()).await.expect("endpoint stopped") {
            Incoming::Call(leg) => {
                let (events_tx, events) = mpsc::unbounded_channel();
                leg.listen(events_tx);
                Leg { leg, events }
            }
            Incoming::Register(_) => panic!("a call was expected"),
        }
    }

    pub async fn next_register(&mut self) -> Arc<ServerTransaction> {
        match soon(self.incoming.recv()).await.expect("endpoint stopped") {
            Incoming::Register(transaction) => transaction,
            Incoming::Call(_) => panic!("a registration was expected"),
        }
    }
}

impl Leg {
    pub async fn next(&mut self) -> LegEvent {
        soon(self.events.recv()).await.expect("no more events").1
    }
}

/// Establish a call from `alice` to `bob`.
pub async fn talk(alice: &Phone, bob: &mut Phone, protocol: Protocol) -> (Leg, Leg) {
    let mut caller = alice.call(bob, protocol);
    let callee = bob.next_call().await;
    callee.leg.accept(ANSWER).await.unwrap();
    assert_eq!(caller.next().await, answered());
    (caller, callee)
}

pub fn answered() -> LegEvent {
    LegEvent::Answered {
        sdp: Some(ANSWER.into()),
    }
}

/// Wait for something that must happen quickly.
pub async fn soon<F: std::future::Future>(future: F) -> F::Output {
    timeout(Duration::from_secs(5), future)
        .await
        .expect("nothing happened in time")
}
