use std::net::IpAddr;

use super::Address;

/// The domain whose subscribers this service connects, and its other names.
#[derive(Debug, Clone)]
pub struct HomeDomain {
    name: String,
    aliases: Vec<String>,
    /// Addresses of this server, that phones may use as a domain.
    ips: Vec<IpAddr>,
}

impl HomeDomain {
    pub fn new(name: &str, aliases: &[String], ips: &[IpAddr]) -> Self {
        Self {
            name: name.to_ascii_lowercase(),
            aliases: aliases.to_vec(),
            ips: ips.to_vec(),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether `host` designates this service.
    pub fn owns(&self, host: &str) -> bool {
        host.eq_ignore_ascii_case(&self.name)
            || self
                .aliases
                .iter()
                .any(|alias| host.eq_ignore_ascii_case(alias))
            || host
                .parse::<IpAddr>()
                .is_ok_and(|ip| self.ips.contains(&ip))
    }

    /// Address under which a subscriber appears to the others.
    pub fn address_of(&self, user: &str) -> Address {
        Address::new(user, &self.name)
    }

    /// Replace the other names of this service by the official one.
    pub fn canonical(&self, address: Address) -> Address {
        if self.owns(&address.host) {
            self.address_of(&address.user)
        } else {
            address
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_of_the_service_is_home() {
        let ip = "192.0.2.10".parse().unwrap();
        let home = HomeDomain::new("PBX.example", &["sip.example".into()], &[ip]);
        for host in ["pbx.example", "Sip.Example", "192.0.2.10"] {
            assert!(home.owns(host), "{host}");
            let address = home.canonical(Address::new("bob", host));
            assert_eq!(address.to_string(), "sip:bob@pbx.example");
        }
        assert!(!home.owns("elsewhere.example"));
        let foreign = Address::new("bob", "elsewhere.example");
        assert_eq!(home.canonical(foreign.clone()), foreign);
    }
}
