//! A complete signalling service and softphones, on the loopback interface.
//! Shared by the integration tests of the signalling service and of the API.

pub mod raw;

use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rvoip_sip::{
    Config, Endpoint, EndpointAudioFrame, EndpointCall, EndpointEvent, EndpointProfile,
    EndpointRegistrationStatus, SipAccount,
};
use tonic::transport::Channel;

use voip_common::proto::sip::sip_service_client::SipServiceClient;
use voip_common::types::ServiceConfig;
use voip_common::{init_service, Env, Metrics};
use voip_signalling::config::SipConfig;
use voip_signalling::SignallingService;

pub const DOMAIN: &str = "pbx.test";
pub const WAIT: Option<Duration> = Some(Duration::from_secs(10));

/// Free UDP port, for a SIP stack about to start.
pub fn free_port() -> u16 {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.local_addr().unwrap().port()
}

/// Range of RTP ports that no other stack of this test process uses.
fn rtp_ports(count: u16) -> (u16, u16) {
    static NEXT: AtomicU16 = AtomicU16::new(20_000);
    let first = NEXT.fetch_add(count, Ordering::SeqCst);
    (first, first + count - 1)
}

pub struct Platform {
    pub service: SignallingService,
    pub sip_addr: SocketAddr,
    pub metrics: Metrics,
}

impl Platform {
    pub async fn start() -> Self {
        Self::start_with(&[]).await
    }

    /// Start with extra or replaced environment variables.
    pub async fn start_with(overrides: &[(&str, &str)]) -> Self {
        let sip_addr = SocketAddr::from(([127, 0, 0, 1], free_port()));
        let (rtp_min, rtp_max) = rtp_ports(100);
        let mut vars = vec![
            ("SIP_BIND_ADDR".to_string(), sip_addr.to_string()),
            ("SIP_DOMAIN".to_string(), DOMAIN.to_string()),
            (
                "SIP_ACCOUNTS".to_string(),
                "alice:alice-pw,bob:bob-pw,carol:carol-pw".to_string(),
            ),
            ("GRPC_BIND_ADDR".to_string(), "127.0.0.1:0".to_string()),
            ("ADMIN_BIND_ADDR".to_string(), "127.0.0.1:0".to_string()),
            ("RTP_PORT_MIN".to_string(), rtp_min.to_string()),
            ("RTP_PORT_MAX".to_string(), rtp_max.to_string()),
        ];
        vars.extend(
            overrides
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string())),
        );
        let env = Env::from_pairs(vars);
        let context = init_service(&ServiceConfig::from_env(&env, "signalling-test"))
            .await
            .unwrap();
        let service = SignallingService::start(SipConfig::from_env(&env).unwrap(), &context)
            .await
            .unwrap();
        Self {
            service,
            sip_addr,
            metrics: context.metrics,
        }
    }

    pub async fn grpc(&self) -> SipServiceClient<Channel> {
        SipServiceClient::connect(format!("http://{}", self.service.grpc_addr()))
            .await
            .unwrap()
    }

    /// Wait until the exported metrics contain `line`.
    pub async fn wait_for_metric(&self, line: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.metrics.export().lines().any(|l| l == line) {
            assert!(
                Instant::now() < deadline,
                "metric `{line}` not found in:\n{}",
                self.metrics
                    .export()
                    .lines()
                    .filter(|l| l.starts_with("voip_") && !l.contains("_bucket"))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// A softphone that is not registered.
    pub async fn phone(&self, user: &str, password: &str) -> Phone {
        self.phone_with(user, password, |_| {}).await
    }

    pub async fn phone_with(
        &self,
        user: &str,
        password: &str,
        tune: impl FnOnce(&mut Config),
    ) -> Phone {
        self.phone_as(user, user, password, tune).await
    }

    /// A softphone that shows `user` but authenticates as `auth_user`.
    pub async fn phone_as(
        &self,
        user: &str,
        auth_user: &str,
        password: &str,
        tune: impl FnOnce(&mut Config),
    ) -> Phone {
        let mut config = Config::local(user, free_port());
        (config.media_port_start, config.media_port_end) = rtp_ports(20);
        tune(&mut config);
        let account = SipAccount::new(format!("sip:{}", self.sip_addr), user, password)
            .auth_username(auth_user)
            .from_uri(format!("sip:{user}@{DOMAIN}"))
            .expires(300);
        let endpoint = Endpoint::builder()
            .name(user)
            .profile(EndpointProfile::Custom(config))
            .sip_account(account)
            .build()
            .await
            .unwrap();
        Phone {
            endpoint,
            server: self.sip_addr,
        }
    }

    pub async fn registered(&self, user: &str) -> Phone {
        self.registered_with(user, |_| {}).await
    }

    pub async fn registered_with(&self, user: &str, tune: impl FnOnce(&mut Config)) -> Phone {
        let mut phone = self.phone_with(user, &format!("{user}-pw"), tune).await;
        assert!(phone.register().await, "{user} could not register");
        phone
    }
}

pub struct Phone {
    pub endpoint: Endpoint,
    server: SocketAddr,
}

impl Phone {
    pub async fn register(&mut self) -> bool {
        self.endpoint
            .register_and_wait(WAIT)
            .await
            .is_ok_and(|info| info.status == EndpointRegistrationStatus::Registered)
    }

    /// Call a subscriber and return the call once answered.
    pub async fn call(&self, user: &str) -> rvoip_sip::Result<EndpointCall> {
        self.endpoint
            .call_and_wait(&format!("sip:{user}@{}", self.server), WAIT)
            .await
    }

    /// Start a call without waiting for the answer.
    pub async fn dial(&self, user: &str) -> EndpointCall {
        let id = self
            .endpoint
            .invite(&format!("sip:{user}@{}", self.server))
            .unwrap()
            .send()
            .await
            .unwrap();
        self.endpoint.wrap_call(id)
    }

    /// Call a subscriber who cannot be reached, and return the SIP status.
    pub async fn refused(&self, user: &str) -> u16 {
        let mut events = self.endpoint.events().await.unwrap();
        let call = self.dial(user).await;
        let status = async {
            loop {
                match events.next().await.unwrap().expect("the phone stopped") {
                    EndpointEvent::CallFailed {
                        call_id,
                        status_code,
                        ..
                    } if call_id == call.id() => return status_code,
                    EndpointEvent::CallAnswered { .. } => {
                        panic!("the call should have been refused")
                    }
                    _ => {}
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(10), status)
            .await
            .expect("the call was not refused")
    }

    /// Let the phone ring, then answer.
    pub async fn answer(&mut self) -> EndpointCall {
        let incoming =
            tokio::time::timeout(Duration::from_secs(10), self.endpoint.wait_for_incoming())
                .await
                .expect("the phone did not ring")
                .unwrap();
        incoming.answer().await.unwrap()
    }
}

const SAMPLE_RATE: f32 = 8000.0;
const FRAME: usize = 160;

/// Send a tone for `duration` and return the audio received meanwhile.
pub async fn exchange_tone(call: &EndpointCall, hz: f32, duration: Duration) -> Vec<i16> {
    let (sender, mut receiver) = call.audio().await.unwrap().split();
    let received = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&received);
    let listener = tokio::spawn(async move {
        while let Some(frame) = receiver.recv().await {
            sink.lock().unwrap().extend_from_slice(&frame.samples);
        }
    });
    let mut ticker = tokio::time::interval(Duration::from_millis(20));
    for frame in 0..(duration.as_millis() as usize / 20) {
        ticker.tick().await;
        let samples = (0..FRAME)
            .map(|i| {
                let t = (frame * FRAME + i) as f32 / SAMPLE_RATE;
                ((t * hz * std::f32::consts::TAU).sin() * 10_000.0) as i16
            })
            .collect();
        let frame = EndpointAudioFrame::pcmu_sized_mono_8khz(samples, (frame * FRAME) as u32);
        // The other party may already have left at the end of the test.
        let _ = sender.send(frame).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    listener.abort();
    let samples = received.lock().unwrap();
    samples.clone()
}

/// Share of the energy of `samples` found at `hz` (Goertzel algorithm).
pub fn energy_at(samples: &[i16], hz: f32) -> f32 {
    let total: f32 = samples.iter().map(|s| f32::from(*s).powi(2)).sum();
    if total == 0.0 {
        return 0.0;
    }
    // Short windows: the clocks of the two parties drift, and lost or repeated
    // frames shift the phase.
    let found: f32 = samples
        .chunks_exact(FRAME)
        .map(|window| {
            let coefficient = 2.0 * (hz * std::f32::consts::TAU / SAMPLE_RATE).cos();
            let (mut previous, mut before) = (0.0_f32, 0.0_f32);
            for sample in window {
                let current = f32::from(*sample) + coefficient * previous - before;
                before = previous;
                previous = current;
            }
            let power = previous.powi(2) + before.powi(2) - coefficient * previous * before;
            2.0 * power / FRAME as f32
        })
        .sum();
    found / total
}
