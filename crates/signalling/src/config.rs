//! Settings of the signalling service.

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use voip_common::storage::validate_sip_username;
use voip_common::{Env, Result, ServiceToken, VoipError};
use voip_core::domain::HomeDomain;

/// When the audio is encrypted (SRTP). Phones that ask for it always get it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MediaEncryption {
    /// Offered to the phones connected over TLS.
    #[default]
    Auto,
    /// Only for the phones that ask for it.
    OnRequest,
    /// Calls that cannot be encrypted are refused.
    Required,
}

impl FromStr for MediaEncryption {
    type Err = &'static str;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value {
            "auto" => Ok(Self::Auto),
            "on_request" => Ok(Self::OnRequest),
            "required" => Ok(Self::Required),
            _ => Err("expected auto, on_request or required"),
        }
    }
}

/// Listener for the phones that encrypt their SIP messages.
#[derive(Debug, Clone)]
pub struct TlsSettings {
    pub bind_addr: SocketAddr,
    /// PEM files.
    pub certificate: PathBuf,
    pub key: PathBuf,
}

/// SIP, RTP and administration settings. `Debug` is not derived: the static
/// accounts carry passwords.
#[derive(Clone)]
pub struct SipConfig {
    /// UDP and TCP address the phones talk to.
    pub bind_addr: SocketAddr,
    /// Present when phones can use TLS.
    pub tls: Option<TlsSettings>,
    /// Address written in SIP and SDP, reachable by the phones.
    pub advertised_ip: IpAddr,
    /// Domain of the subscribers, also used as Digest realm.
    pub domain: String,
    /// Other names under which phones may address this server.
    pub domain_aliases: Vec<String>,
    /// UDP ports used for RTP, bounds included.
    pub rtp_port_min: u16,
    pub rtp_port_max: u16,
    pub media_encryption: MediaEncryption,
    /// How long phones ring before the call is given up.
    pub ring_timeout: Duration,
    /// Calls are cut after this duration.
    pub max_call_duration: Duration,
    /// Calls without any RTP for this long are cut. Zero disables the check.
    pub media_idle_timeout: Duration,
    /// Longest registration granted to a phone.
    pub max_expires: u32,
    /// Wrong passwords a phone may send before it has to wait. Zero disables
    /// the limit.
    pub auth_max_failures: u32,
    /// How long a phone waits after too many wrong passwords.
    pub auth_block: Duration,
    /// Accounts declared in the configuration, `(username, password)`.
    pub accounts: Vec<(String, String)>,
    /// gRPC control interface.
    pub grpc_addr: SocketAddr,
    /// Secret the other services send to use the control interface.
    pub grpc_token: Option<ServiceToken>,
    /// `/health` and `/metrics`.
    pub admin_addr: SocketAddr,
}

impl SipConfig {
    /// Shortest registration accepted, to protect against refresh storms.
    pub const MIN_EXPIRES: u32 = 60;

    /// Read the settings from environment variables.
    pub fn from_env(env: &Env) -> Result<Self> {
        let bind_addr = env.parse_or("SIP_BIND_ADDR", SocketAddr::from(([127, 0, 0, 1], 5060)))?;
        let advertised_ip =
            match env.parse::<IpAddr>("SIP_ADVERTISED_IP")? {
                Some(ip) => ip,
                None if bind_addr.ip().is_unspecified() => return Err(VoipError::Config(
                    "SIP_ADVERTISED_IP is required when SIP_BIND_ADDR listens on every interface: \
                     phones need an address they can reach"
                        .into(),
                )),
                None => bind_addr.ip(),
            };
        let accounts = env
            .list("SIP_ACCOUNTS")
            .iter()
            .enumerate()
            .map(|(index, entry)| parse_account(index, entry))
            .collect::<Result<Vec<_>>>()?;

        let config = Self {
            bind_addr,
            tls: tls_settings(env)?,
            advertised_ip,
            domain: env
                .get("SIP_DOMAIN")
                .map(|domain| domain.to_ascii_lowercase())
                .unwrap_or_else(|| advertised_ip.to_string()),
            domain_aliases: env
                .list("SIP_DOMAIN_ALIASES")
                .into_iter()
                .map(|alias| alias.to_ascii_lowercase())
                .collect(),
            rtp_port_min: env.parse_or("RTP_PORT_MIN", 16384)?,
            rtp_port_max: env.parse_or("RTP_PORT_MAX", 32767)?,
            media_encryption: env.parse_or("MEDIA_ENCRYPTION", MediaEncryption::Auto)?,
            ring_timeout: seconds(env, "SIP_RING_TIMEOUT_SECS", 30)?,
            max_call_duration: seconds(env, "SIP_MAX_CALL_SECS", 4 * 3600)?,
            media_idle_timeout: seconds(env, "SIP_MEDIA_IDLE_TIMEOUT_SECS", 60)?,
            max_expires: env.parse_or("SIP_MAX_EXPIRES_SECS", 3600)?,
            auth_max_failures: env.parse_or("SIP_AUTH_MAX_FAILURES", 10)?,
            auth_block: seconds(env, "SIP_AUTH_BLOCK_SECS", 300)?,
            accounts,
            grpc_addr: env.parse_or("GRPC_BIND_ADDR", SocketAddr::from(([127, 0, 0, 1], 50051)))?,
            grpc_token: ServiceToken::from_env(env)?,
            admin_addr: env
                .parse_or("ADMIN_BIND_ADDR", SocketAddr::from(([127, 0, 0, 1], 8081)))?,
        };
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        if !self.grpc_addr.ip().is_loopback() && self.grpc_token.is_none() {
            return Err(VoipError::Config(
                "INTERNAL_GRPC_TOKEN is required when GRPC_BIND_ADDR is reachable from other \
                 machines: this interface places and ends calls"
                    .into(),
            ));
        }
        // Two legs per call, each with an RTP and an RTCP port.
        if self.rtp_port_max < self.rtp_port_min.saturating_add(3) {
            return Err(VoipError::Config(
                "RTP_PORT_MAX must be at least RTP_PORT_MIN + 3".into(),
            ));
        }
        if self.ring_timeout.is_zero() || self.max_call_duration.is_zero() {
            return Err(VoipError::Config(
                "SIP_RING_TIMEOUT_SECS and SIP_MAX_CALL_SECS must be positive".into(),
            ));
        }
        if self.max_expires < Self::MIN_EXPIRES {
            return Err(VoipError::Config(format!(
                "SIP_MAX_EXPIRES_SECS must be at least {}",
                Self::MIN_EXPIRES
            )));
        }
        Ok(())
    }

    /// Names under which phones call this server.
    pub fn home(&self) -> HomeDomain {
        let ips = [self.advertised_ip, self.bind_addr.ip()];
        HomeDomain::new(&self.domain, &self.domain_aliases, &ips)
    }
}

fn tls_settings(env: &Env) -> Result<Option<TlsSettings>> {
    let Some(bind_addr) = env.parse("SIP_TLS_BIND_ADDR")? else {
        return Ok(None);
    };
    let file = |name: &str| {
        env.get(name)
            .map(PathBuf::from)
            .ok_or_else(|| VoipError::Config(format!("{name} is required with SIP_TLS_BIND_ADDR")))
    };
    Ok(Some(TlsSettings {
        bind_addr,
        certificate: file("SIP_TLS_CERT_PATH")?,
        key: file("SIP_TLS_KEY_PATH")?,
    }))
}

fn seconds(env: &Env, name: &str, default: u64) -> Result<Duration> {
    env.parse_or(name, default).map(Duration::from_secs)
}

/// The error names the position of the entry, never its content.
fn parse_account(index: usize, entry: &str) -> Result<(String, String)> {
    let invalid = |reason: &str| {
        VoipError::Config(format!(
            "SIP_ACCOUNTS: entry {} is invalid, {reason}",
            index + 1
        ))
    };
    let (username, password) = entry
        .split_once(':')
        .ok_or_else(|| invalid("expected username:password"))?;
    validate_sip_username(username).map_err(|_| invalid("the username is not allowed"))?;
    if password.is_empty() {
        return Err(invalid("the password is empty"));
    }
    Ok((username.to_string(), password.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(pairs: &[(&str, &str)]) -> Result<SipConfig> {
        SipConfig::from_env(&Env::from_pairs(pairs.iter().copied()))
    }

    fn error(pairs: &[(&str, &str)]) -> String {
        config(pairs).err().expect("must be refused").to_string()
    }

    #[test]
    fn defaults_listen_on_loopback_only() {
        let config = config(&[]).unwrap();
        for addr in [config.bind_addr, config.grpc_addr, config.admin_addr] {
            assert!(addr.ip().is_loopback());
        }
        assert_eq!(config.domain, "127.0.0.1");
    }

    #[test]
    fn wildcard_bind_needs_an_advertised_ip() {
        assert!(error(&[("SIP_BIND_ADDR", "0.0.0.0:5060")]).contains("SIP_ADVERTISED_IP"));

        let config = config(&[
            ("SIP_BIND_ADDR", "0.0.0.0:5070"),
            ("SIP_ADVERTISED_IP", "192.0.2.10"),
        ])
        .unwrap();
        assert_eq!(config.advertised_ip.to_string(), "192.0.2.10");
    }

    #[test]
    fn a_reachable_control_interface_needs_a_token() {
        let open = ("GRPC_BIND_ADDR", "0.0.0.0:50051");
        assert!(error(&[open]).contains("INTERNAL_GRPC_TOKEN"));

        let token = ("INTERNAL_GRPC_TOKEN", "0123456789abcdef0123456789abcdef");
        assert!(config(&[open, token]).unwrap().grpc_token.is_some());
    }

    #[test]
    fn local_hosts_are_the_domain_its_aliases_and_the_ip() {
        let home = config(&[
            ("SIP_DOMAIN", "PBX.example"),
            ("SIP_DOMAIN_ALIASES", "sip.example"),
            ("SIP_ADVERTISED_IP", "192.0.2.10"),
        ])
        .unwrap()
        .home();
        for host in ["pbx.example", "Sip.Example", "192.0.2.10", "127.0.0.1"] {
            assert!(home.owns(host), "{host}");
        }
        assert!(!home.owns("elsewhere.example"));
    }

    #[test]
    fn accounts_are_parsed_and_errors_do_not_leak_them() {
        let parsed = config(&[("SIP_ACCOUNTS", "alice:pa:ss, bob:secret")]).unwrap();
        assert_eq!(parsed.accounts[0], ("alice".into(), "pa:ss".into()));
        assert_eq!(parsed.accounts[1], ("bob".into(), "secret".into()));

        let message = error(&[("SIP_ACCOUNTS", "alice:ok,hunter2")]);
        assert!(message.contains("entry 2"), "{message}");
        assert!(!message.contains("hunter2"), "{message}");
    }

    #[test]
    fn tls_needs_a_certificate_and_its_key() {
        let bind = ("SIP_TLS_BIND_ADDR", "127.0.0.1:5061");
        let certificate = ("SIP_TLS_CERT_PATH", "/tls/cert.pem");
        let key = ("SIP_TLS_KEY_PATH", "/tls/key.pem");
        assert!(error(&[bind, key]).contains("SIP_TLS_CERT_PATH"));
        assert!(error(&[bind, certificate]).contains("SIP_TLS_KEY_PATH"));
        assert!(config(&[bind, certificate, key]).unwrap().tls.is_some());
        assert!(config(&[]).unwrap().tls.is_none());
    }

    #[test]
    fn the_encryption_policy_is_one_of_three() {
        let policy = |value| config(&[("MEDIA_ENCRYPTION", value)]);
        assert_eq!(
            policy("required").unwrap().media_encryption,
            MediaEncryption::Required
        );
        assert!(error(&[("MEDIA_ENCRYPTION", "yes")]).contains("MEDIA_ENCRYPTION"));
    }

    #[test]
    fn inconsistent_limits_are_refused() {
        assert!(
            error(&[("RTP_PORT_MIN", "20000"), ("RTP_PORT_MAX", "20001")]).contains("RTP_PORT_MAX")
        );
        assert!(error(&[("SIP_RING_TIMEOUT_SECS", "0")]).contains("SIP_RING_TIMEOUT_SECS"));
        assert!(error(&[("SIP_MAX_EXPIRES_SECS", "10")]).contains("SIP_MAX_EXPIRES_SECS"));
    }
}
