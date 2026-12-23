use std::net::SocketAddr;

use crate::platform::{accounts, DOMAIN};
use crate::{free_address, Certificate, Peer, Phone, PhoneSettings, Program, Protocol};

/// The signalling service on its own, as in production, and its phones. Unlike
/// a [`crate::Platform`], what it consumes can be measured apart from them.
pub struct Server {
    pub program: Program,
    pub sip_addr: SocketAddr,
    certificate: Certificate,
}

impl Server {
    /// Start the program at `path`, with extra or replaced environment
    /// variables.
    pub async fn start(path: &str, overrides: &[(&str, &str)]) -> Self {
        let (sip_addr, admin) = (free_address().await, free_address().await);
        let (sip, probes) = (sip_addr.to_string(), admin.to_string());
        let subscribers = accounts(0);
        let mut variables = vec![
            ("SIP_BIND_ADDR", &*sip),
            ("SIP_DOMAIN", DOMAIN),
            ("SIP_ACCOUNTS", &*subscribers),
            ("GRPC_BIND_ADDR", "127.0.0.1:0"),
            ("ADMIN_BIND_ADDR", &*probes),
        ];
        variables.extend(overrides);
        Self {
            program: Program::start_with_logs(path, &variables, admin).await,
            sip_addr,
            certificate: Certificate::self_signed(),
        }
    }

    /// A softphone ready to call and to be called.
    pub async fn registered(&self, user: &str) -> Phone {
        let phone = self.phone(user).await;
        assert_eq!(phone.register().await, 200, "registration refused");
        phone
    }

    /// A softphone that is not registered.
    pub async fn phone(&self, user: &str) -> Phone {
        let server = Peer {
            protocol: Protocol::Udp,
            address: self.sip_addr,
        };
        Phone::start(PhoneSettings::of(user), server, &self.certificate.path()).await
    }

    /// Value of an exported metric, given with its labels.
    pub async fn metric(&self, name: &str) -> f64 {
        let metrics = self.program.get("/metrics").await;
        let value = metrics
            .lines()
            .find_map(|line| line.strip_prefix(name)?.trim().parse().ok());
        value.unwrap_or_else(|| panic!("metric `{name}` not found in:\n{metrics}"))
    }
}
