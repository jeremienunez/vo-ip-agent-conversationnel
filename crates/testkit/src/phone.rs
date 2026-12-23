use std::net::Ipv4Addr;
use std::path::Path;

use tokio::sync::mpsc;

use voip_media::sdp::Codec;
use voip_sip::auth::Login;
use voip_sip::endpoint::OutgoingCall;
use voip_sip::message::headers;
use voip_sip::transaction::Timers;
use voip_sip::transport::{trusting_client_config, TransportConfig};
use voip_sip::{
    Endpoint, EndpointConfig, Incoming, Method, NameAddr, Peer, Protocol, SipUri, StatusCode,
};

use crate::audio::PhoneAudio;
use crate::{soon, PhoneCall, DOMAIN};

/// How a softphone is set up by its user.
#[derive(Clone)]
pub struct PhoneSettings {
    /// Who the phone says it is.
    pub user: String,
    /// Account it proves its identity with.
    pub login: String,
    pub password: String,
    pub protocol: Protocol,
    /// In order of preference.
    pub codecs: Vec<Codec>,
    /// Offer encrypted audio only.
    pub encrypted: bool,
}

impl PhoneSettings {
    /// Phone of a subscriber who made no mistake.
    pub fn of(user: &str) -> Self {
        Self {
            user: user.into(),
            login: user.into(),
            password: format!("{user}-pw"),
            protocol: Protocol::Udp,
            codecs: vec![Codec::pcmu(), Codec::pcma(), Codec::telephone_event(101)],
            encrypted: false,
        }
    }

    pub fn password(self, password: &str) -> Self {
        Self {
            password: password.into(),
            ..self
        }
    }

    pub fn login(self, login: &str) -> Self {
        Self {
            login: login.into(),
            ..self
        }
    }

    pub fn protocol(self, protocol: Protocol) -> Self {
        Self { protocol, ..self }
    }

    pub fn codecs(self, codecs: &[Codec]) -> Self {
        Self {
            codecs: codecs.to_vec(),
            ..self
        }
    }

    pub fn encrypted(self) -> Self {
        Self {
            encrypted: true,
            ..self
        }
    }
}

pub struct Phone {
    settings: PhoneSettings,
    server: Peer,
    endpoint: Endpoint,
    incoming: mpsc::Receiver<Incoming>,
}

impl Phone {
    /// Turn a phone on. It trusts the server whose certificate is `authority`.
    pub async fn start(settings: PhoneSettings, server: Peer, authority: &Path) -> Self {
        let (endpoint, incoming) = Endpoint::start(EndpointConfig {
            transport: TransportConfig {
                bind: (Ipv4Addr::LOCALHOST, 0).into(),
                advertised_ip: Ipv4Addr::LOCALHOST.into(),
                tls: None,
                tls_client: Some(trusting_client_config(authority).unwrap()),
            },
            user_agent: "testkit".into(),
            contact_user: Some(settings.user.clone()),
            timers: Timers::default(),
        })
        .await
        .unwrap();
        Self {
            settings,
            server,
            endpoint,
            incoming,
        }
    }

    pub fn user(&self) -> &str {
        &self.settings.user
    }

    /// Register, and return the status given by the server.
    pub async fn register(&self) -> u16 {
        self.send_register(300).await
    }

    pub async fn unregister(&self) -> u16 {
        self.send_register(0).await
    }

    async fn send_register(&self, expires: u32) -> u16 {
        let me = address_of(self.user());
        let domain = SipUri::new(None, DOMAIN, None);
        let mut request =
            self.endpoint
                .new_request(Method::Register, domain, &me, &me, self.server);
        request.headers.push(headers::EXPIRES, expires);
        let login = self.login();
        let response = self.endpoint.request(request, self.server, Some(&login));
        soon("registration", response).await.unwrap().status.0
    }

    /// Call a subscriber without waiting for the answer.
    pub async fn dial(&self, user: &str) -> PhoneCall {
        self.dial_uri(address_of(user).uri).await
    }

    /// Call an address, which can carry headers such as `Replaces`.
    pub async fn dial_uri(&self, uri: SipUri) -> PhoneCall {
        let audio = PhoneAudio::open(&self.settings).await;
        let (events_tx, events) = mpsc::unbounded_channel();
        let call = OutgoingCall {
            to: NameAddr::new(uri.clone()),
            uri,
            peer: self.server,
            from: address_of(self.user()),
            sdp: audio.offer("sendrecv"),
            login: Some(self.login()),
        };
        PhoneCall::new(self.endpoint.call(call, events_tx), events, audio)
    }

    /// Call a subscriber and wait for the answer. The error is the status of
    /// the refusal.
    pub async fn call(&self, user: &str) -> Result<PhoneCall, u16> {
        let call = self.dial(user).await;
        call.answered().await.map(|()| call)
    }

    /// Call a subscriber who cannot be reached, and return the status.
    pub async fn refused(&self, user: &str) -> u16 {
        match self.call(user).await {
            Ok(_) => panic!("the call should have been refused"),
            Err(status) => status,
        }
    }

    /// Wait until the phone rings.
    pub async fn ringing(&mut self) -> PhoneCall {
        let call = soon("the phone did not ring", self.next_call()).await;
        call.expect("a call was expected")
    }

    /// Next call received, once the phone rings. It may already be over.
    pub async fn next_call(&mut self) -> Option<PhoneCall> {
        let Some(Incoming::Call(leg)) = self.incoming.recv().await else {
            return None;
        };
        let audio = PhoneAudio::open(&self.settings).await;
        let (events_tx, events) = mpsc::unbounded_channel();
        leg.listen(events_tx);
        let _ = leg.ring().await;
        Some(PhoneCall::new(leg, events, audio))
    }

    /// Let the phone ring, then answer.
    pub async fn answer(&mut self) -> PhoneCall {
        let call = self.ringing().await;
        call.accept().await;
        call
    }

    /// Let the phone ring, then refuse the call.
    pub async fn refuse(&mut self, status: u16) {
        let call = self.ringing().await;
        call.leg().reject(StatusCode(status)).await;
    }

    fn login(&self) -> Login {
        Login {
            username: self.settings.login.clone(),
            password: self.settings.password.clone(),
        }
    }
}

impl Drop for Phone {
    fn drop(&mut self) {
        self.endpoint.stop();
    }
}

pub(crate) fn address_of(user: &str) -> NameAddr {
    NameAddr::new(SipUri::new(Some(user), DOMAIN, None))
}
