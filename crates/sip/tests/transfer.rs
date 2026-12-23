//! One party sends the other to someone else.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use support::{phones, talk};
use voip_sip::endpoint::LegError;
use voip_sip::{LegEvent, Protocol, SipUri, StatusCode};

#[tokio::test]
async fn the_party_that_asked_follows_the_transfer() {
    let (alice, mut bob) = phones().await;
    let (mut caller, mut callee) = talk(&alice, &mut bob, Protocol::Udp).await;
    let target = SipUri::parse("sip:carol@pbx.test?Replaces=c%3Bto-tag%3D1").unwrap();
    callee.leg.request_transfer(&target).await.unwrap();
    assert_eq!(
        caller.next().await,
        LegEvent::TransferRequested {
            target: target.clone()
        }
    );
    for (status, finished) in [
        (StatusCode::TRYING, false),
        (StatusCode::RINGING, false),
        (StatusCode::OK, true),
    ] {
        caller.leg.report_transfer(status).await.unwrap();
        assert_eq!(
            callee.next().await,
            LegEvent::TransferProgress { status, finished }
        );
    }
}

#[tokio::test]
async fn a_call_can_be_named_by_its_dialog() {
    let (alice, mut bob) = phones().await;
    let (caller, callee) = talk(&alice, &mut bob, Protocol::Udp).await;
    let (call_id, bob_tag, alice_tag) = callee.leg.dialog_identifiers().unwrap();
    let find = |local: &str, remote: &str| alice.endpoint.find_dialog(&call_id, local, remote);
    assert_eq!(find(&alice_tag, &bob_tag).as_ref(), Some(caller.leg.id()));
    assert_eq!(find(&bob_tag, &alice_tag), None);
    assert_eq!(find(&alice_tag, "other"), None);

    caller.leg.hang_up().await;
    assert_eq!(find(&alice_tag, &bob_tag), None);
    let target = SipUri::parse("sip:carol@pbx.test").unwrap();
    assert_eq!(
        caller.leg.request_transfer(&target).await,
        Err(LegError::WrongPhase)
    );
}
