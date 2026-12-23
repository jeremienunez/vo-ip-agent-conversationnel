use crate::codec::g711;
use crate::negotiation::Agreement;
use crate::rtp::set_payload_type;
use crate::sdp::Codec;

/// What to do with the packets of one codec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    /// The other phone does not expect it.
    Drop,
    /// Send it with this number.
    Forward(u8),
    /// Convert it, then send it with this number.
    UlawToAlaw(u8),
    AlawToUlaw(u8),
}

/// How the packets of one phone become those of the other. Computed once, then
/// applied to each packet by its number.
#[derive(Debug)]
pub(super) struct Route([Action; 128]);

impl Route {
    pub fn between(from: &Agreement, to: &Agreement) -> Self {
        let mut actions = [Action::Drop; 128];
        if from.direction.sends && to.direction.receives {
            for codec in &from.received {
                if let Some(action) = actions.get_mut(usize::from(codec.payload_type)) {
                    *action = action_for(codec, &to.sent);
                }
            }
        }
        Self(actions)
    }

    /// Whether everything that `from` may say can be sent to `to`, once both
    /// are off hold.
    pub fn carries_voice(from: &Agreement, to: &Agreement) -> bool {
        let mut voices = from.received.iter().filter(|codec| codec.is_voice());
        voices.all(|voice| action_for(voice, &to.sent) != Action::Drop)
    }

    /// Transform a packet whose content starts at `start`. Returns `false` when
    /// it must not be sent.
    pub fn apply(&self, packet: &mut [u8], payload_type: u8, start: usize) -> bool {
        let action = self.0.get(usize::from(payload_type));
        let number = match action.copied().unwrap_or(Action::Drop) {
            Action::Drop => return false,
            Action::Forward(number) => number,
            Action::UlawToAlaw(number) => {
                g711::ulaw_to_alaw(&mut packet[start..]);
                number
            }
            Action::AlawToUlaw(number) => {
                g711::alaw_to_ulaw(&mut packet[start..]);
                number
            }
        };
        set_payload_type(packet, number);
        true
    }
}

fn action_for(codec: &Codec, accepted: &[Codec]) -> Action {
    let number_of = |wanted: &Codec| {
        accepted
            .iter()
            .find(|codec| codec.is_same(wanted))
            .map(|codec| codec.payload_type)
    };
    if let Some(number) = number_of(codec) {
        return Action::Forward(number);
    }
    let converted = if codec.is_same(&Codec::pcmu()) {
        number_of(&Codec::pcma()).map(Action::UlawToAlaw)
    } else if codec.is_same(&Codec::pcma()) {
        number_of(&Codec::pcmu()).map(Action::AlawToUlaw)
    } else {
        None
    };
    converted.unwrap_or(Action::Drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::g711::{encode_alaw, encode_ulaw};
    use crate::rtp::Header;
    use crate::sdp::Direction;

    fn phone(codecs: &[Codec], direction: Direction) -> Agreement {
        let address = "192.0.2.1:4000".parse().unwrap();
        Agreement {
            received: codecs.to_vec(),
            sent: codecs.to_vec(),
            direction,
            packet_time: None,
            audio_address: address,
            report_address: address,
            encryption: None,
        }
    }

    fn apply(route: &Route, payload_type: u8, payload: &[u8]) -> Option<(u8, Vec<u8>)> {
        let header = Header {
            payload_type,
            marker: false,
            sequence: 1,
            timestamp: 2,
            ssrc: 3,
        };
        let mut packet = header.with_payload(payload);
        route.apply(&mut packet, payload_type, 12).then(|| {
            let (after, _) = Header::parse(&packet).unwrap();
            assert_eq!(
                Header {
                    payload_type,
                    ..after
                },
                header
            );
            (after.payload_type, packet[12..].to_vec())
        })
    }

    #[test]
    fn codecs_are_renumbered_converted_or_dropped() {
        let opus = |number| Codec::new(number, "opus", 48000);
        let alice = phone(
            &[opus(96), Codec::pcmu(), Codec::telephone_event(101)],
            Direction::BOTH,
        );
        let bob = phone(
            &[opus(111), Codec::pcma(), Codec::telephone_event(100)],
            Direction::BOTH,
        );
        let route = Route::between(&alice, &bob);
        assert_eq!(apply(&route, 96, b"opus"), Some((111, b"opus".to_vec())));
        assert_eq!(apply(&route, 101, b"key!"), Some((100, b"key!".to_vec())));
        let mut converted = [encode_ulaw(1000)];
        g711::ulaw_to_alaw(&mut converted);
        assert_eq!(
            apply(&route, 0, &[encode_ulaw(1000)]),
            Some((8, converted.to_vec()))
        );
        assert_eq!(apply(&route, 8, b"x"), None);
        assert_eq!(apply(&route, 77, b"x"), None);
        assert!(Route::carries_voice(&alice, &bob));
        let carol = phone(&[opus(96)], Direction::BOTH);
        assert!(!Route::carries_voice(&alice, &carol));
        assert!(Route::carries_voice(&carol, &alice));

        let back = Route::between(&bob, &alice);
        let mut converted = [encode_alaw(-5000)];
        g711::alaw_to_ulaw(&mut converted);
        assert_eq!(
            apply(&back, 8, &[encode_alaw(-5000)]),
            Some((0, converted.to_vec()))
        );
    }

    #[test]
    fn a_phone_on_hold_receives_nothing() {
        let codecs = [Codec::pcmu()];
        let talking = phone(&codecs, Direction::BOTH);
        let holding = phone(&codecs, Direction::new(true, false));
        assert!(apply(&Route::between(&talking, &holding), 0, b"x").is_none());
        assert!(apply(&Route::between(&holding, &talking), 0, b"x").is_some());
    }
}
