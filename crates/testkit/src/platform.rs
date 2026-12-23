use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use tonic::transport::Channel;

use voip_common::proto::sip::sip_service_client::SipServiceClient;
use voip_common::{init_service, Env, Metrics, ServiceConfig};
use voip_signalling::config::SipConfig;
use voip_signalling::SignallingService;
use voip_sip::{Peer, Protocol};

use crate::certificate::Certificate;
use crate::{Phone, PhoneSettings};

pub const DOMAIN: &str = "pbx.test";

/// The service, with the accounts `alice`, `bob` and `carol`. The password of
/// `alice` is `alice-pw`, and so on.
pub struct Platform {
    pub service: SignallingService,
    pub sip_addr: SocketAddr,
    pub metrics: Metrics,
    pub certificate: Certificate,
}

/// Value of `SIP_ACCOUNTS` for `alice`, `bob`, `carol` and `more` people called
/// `user0`, `user1`... The password of `user0` is `user0-pw`, and so on.
pub fn accounts(more: usize) -> String {
    let people = ["alice", "bob", "carol"].map(String::from).into_iter();
    let everyone = people.chain((0..more).map(|number| format!("user{number}")));
    let accounts: Vec<String> = everyone.map(|user| format!("{user}:{user}-pw")).collect();
    accounts.join(",")
}

/// Free UDP port, for a program about to start.
pub fn free_port() -> u16 {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.local_addr().unwrap().port()
}

impl Platform {
    pub async fn start() -> Self {
        Self::start_with(&[]).await
    }

    /// Start with extra or replaced environment variables.
    pub async fn start_with(overrides: &[(&str, &str)]) -> Self {
        let certificate = Certificate::self_signed();
        let subscribers = accounts(0);
        let defaults = [
            ("SIP_BIND_ADDR", "127.0.0.1:0"),
            ("SIP_TLS_BIND_ADDR", "127.0.0.1:0"),
            ("SIP_TLS_CERT_PATH", certificate.path().to_str().unwrap()),
            ("SIP_TLS_KEY_PATH", certificate.key().to_str().unwrap()),
            ("SIP_DOMAIN", DOMAIN),
            ("SIP_ACCOUNTS", &subscribers),
            ("GRPC_BIND_ADDR", "127.0.0.1:0"),
            ("ADMIN_BIND_ADDR", "127.0.0.1:0"),
        ]
        .map(|(name, value)| (name.to_string(), value.to_string()));
        let overrides = overrides
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()));
        let env = Env::from_pairs(defaults.into_iter().chain(overrides));

        let config = ServiceConfig::from_env(&env, "signalling-test");
        let context = init_service(&config).await.unwrap();
        let service = SignallingService::start(SipConfig::from_env(&env).unwrap(), &context)
            .await
            .unwrap();
        Self {
            sip_addr: service.sip_addr(Protocol::Udp),
            service,
            metrics: context.metrics,
            certificate,
        }
    }

    pub async fn grpc(&self) -> SipServiceClient<Channel> {
        SipServiceClient::connect(format!("http://{}", self.service.grpc_addr()))
            .await
            .unwrap()
    }

    /// Wait until the exported metrics contain `line`.
    pub async fn wait_for_metric(&self, line: &str) {
        self.wait_for_metric_within(line, Duration::from_secs(5))
            .await;
    }

    /// Wait until every call is over and its audio ports are free again. A
    /// phone that disappeared is given a few seconds, several times, but never
    /// the 32 seconds after which SIP gives up.
    pub async fn wait_for_silence(&self) {
        for line in ["voip_calls_active_total 0", "voip_media_sessions_active 0"] {
            self.wait_for_metric_within(line, Duration::from_secs(20))
                .await;
        }
    }

    async fn wait_for_metric_within(&self, line: &str, patience: Duration) {
        let deadline = Instant::now() + patience;
        while !self.metrics.export().lines().any(|found| found == line) {
            assert!(
                Instant::now() < deadline,
                "metric `{line}` not found in:\n{}",
                self.metrics
                    .export()
                    .lines()
                    .filter(|line| line.starts_with("voip_") && !line.contains("_bucket"))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// A softphone that is not registered.
    pub async fn phone(&self, settings: PhoneSettings) -> Phone {
        let server = Peer {
            protocol: settings.protocol,
            address: self.service.sip_addr(settings.protocol),
        };
        Phone::start(settings, server, &self.certificate.path()).await
    }

    /// A softphone ready to call and to be called.
    pub async fn registered(&self, user: &str) -> Phone {
        self.registered_with(PhoneSettings::of(user)).await
    }

    pub async fn registered_with(&self, settings: PhoneSettings) -> Phone {
        let phone = self.phone(settings).await;
        assert_eq!(phone.register().await, 200, "registration refused");
        phone
    }

    /// Two phones in conversation.
    pub async fn conversation(
        &self,
        caller: &Phone,
        callee: &mut Phone,
    ) -> (crate::PhoneCall, crate::PhoneCall) {
        conversation(caller, callee).await
    }
}

/// Two phones in conversation.
pub async fn conversation(
    caller: &Phone,
    callee: &mut Phone,
) -> (crate::PhoneCall, crate::PhoneCall) {
    let user = callee.user().to_string();
    let (called, answered) = tokio::join!(caller.call(&user), callee.answer());
    (called.expect("the call was refused"), answered)
}
