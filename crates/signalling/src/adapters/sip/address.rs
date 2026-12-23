use std::net::{IpAddr, SocketAddr};

use voip_core::domain::{Address, PhoneContact, Transport};
use voip_core::ports::DialogName;
use voip_sip::message::{NameAddr, Params};
use voip_sip::{Peer, Protocol, SipUri};

const DEFAULT_PORT: u16 = 5060;

/// Subscriber named by a SIP address. `None` when it only names a host.
pub fn subscriber(uri: &SipUri) -> Option<Address> {
    Some(Address::new(uri.user.as_deref()?, &uri.host))
}

/// SIP form of the address of a subscriber.
pub fn name_addr(address: &Address) -> NameAddr {
    NameAddr::new(SipUri::new(Some(&address.user), &address.host, None))
}

/// Where a phone that registered `contact` from `peer` can be called.
///
/// The address it gives is used when it matches the one its request came from.
/// Otherwise the phone is behind a router, or gave a name that means nothing
/// here, and only the source can work. Calls are therefore never sent to a
/// machine other than the one that registered.
pub fn phone_contact(contact: &SipUri, peer: Peer, user_agent: Option<String>) -> PhoneContact {
    let source = peer.address;
    let same_host = contact
        .host
        .parse::<IpAddr>()
        .is_ok_and(|ip| ip == source.ip());
    let address = match peer.protocol {
        Protocol::Udp if same_host => {
            SocketAddr::new(source.ip(), contact.port.unwrap_or(DEFAULT_PORT))
        }
        // The connection that the phone opened is still there.
        _ => source,
    };
    PhoneContact {
        uri: contact.to_string(),
        address,
        transport: match peer.protocol {
            Protocol::Udp => Transport::Udp,
            Protocol::Tcp => Transport::Tcp,
            Protocol::Tls => Transport::Tls,
        },
        source,
        user_agent,
    }
}

/// Where to send the messages for a phone.
pub fn peer_of(contact: &PhoneContact) -> Peer {
    Peer {
        protocol: match contact.transport {
            Transport::Udp => Protocol::Udp,
            Transport::Tcp => Protocol::Tcp,
            Transport::Tls => Protocol::Tls,
        },
        address: contact.address,
    }
}

/// Call that the target of a transfer takes the place of (`Replaces`,
/// RFC 3891): `call-id;to-tag=ours;from-tag=theirs`.
pub fn replaced_dialog(target: &SipUri) -> Option<DialogName> {
    let replaces = target.header("Replaces")?;
    let (call_id, params) = replaces.split_once(';')?;
    let params = Params::parse(params);
    Some(DialogName {
        call_id: call_id.trim().to_string(),
        service_tag: params.get("to-tag")?.to_string(),
        phone_tag: params.get("from-tag")?.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contact(uri: &str, protocol: Protocol) -> PhoneContact {
        let peer = Peer {
            protocol,
            address: "203.0.113.7:40001".parse().unwrap(),
        };
        phone_contact(&SipUri::parse(uri).unwrap(), peer, None)
    }

    #[test]
    fn phones_behind_a_router_are_called_at_their_source_address() {
        for (uri, protocol, address) in [
            // The phone is where it says.
            ("sip:a@203.0.113.7:5062", Protocol::Udp, "203.0.113.7:5062"),
            ("sip:a@203.0.113.7", Protocol::Udp, "203.0.113.7:5060"),
            // Private address, or name that means nothing here.
            ("sip:a@192.168.1.5:5060", Protocol::Udp, "203.0.113.7:40001"),
            ("sip:a@phone.invalid", Protocol::Udp, "203.0.113.7:40001"),
            // The phone keeps its connection open.
            ("sip:a@203.0.113.7:5062", Protocol::Tls, "203.0.113.7:40001"),
        ] {
            let contact = contact(uri, protocol);
            assert_eq!(contact.address.to_string(), address, "{uri}");
            // What the phone calls itself is never changed.
            assert_eq!(contact.uri, uri);
            assert_eq!(peer_of(&contact).protocol, protocol);
        }
    }

    #[test]
    fn an_attended_transfer_names_the_other_call() {
        let target = "sip:carol@pbx?Replaces=abc%40phone%3Bto-tag%3Dours%3Bfrom-tag%3Dtheirs";
        let target = SipUri::parse(target).unwrap();
        assert_eq!(subscriber(&target), Some(Address::new("carol", "pbx")));
        let expected = DialogName {
            call_id: "abc@phone".into(),
            service_tag: "ours".into(),
            phone_tag: "theirs".into(),
        };
        assert_eq!(replaced_dialog(&target), Some(expected));
        let blind = SipUri::parse("sip:carol@pbx").unwrap();
        assert_eq!(replaced_dialog(&blind), None);
    }
}
