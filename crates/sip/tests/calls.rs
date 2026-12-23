//! Life of a call between two endpoints, over each transport.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use support::{answered, phones, talk, ANSWER, OFFER};
use voip_sip::endpoint::LegError;
use voip_sip::{LegEvent, Protocol, StatusCode};

async fn whole_call(protocol: Protocol) {
    let (alice, mut bob) = phones().await;
    let mut caller = alice.call(&bob, protocol);
    let mut callee = bob.next_call().await;
    let invite = callee.leg.invite().unwrap();
    assert_eq!(invite.sdp().as_deref(), Some(OFFER));
    assert_eq!(invite.from().unwrap().uri, alice.address().uri);
    assert_eq!(callee.leg.peer().protocol, protocol);

    callee.leg.ring().await.unwrap();
    assert_eq!(caller.next().await, LegEvent::Ringing);
    callee.leg.accept(ANSWER).await.unwrap();
    assert_eq!(caller.next().await, answered());

    caller.leg.hang_up().await;
    assert!(matches!(
        callee.next().await,
        LegEvent::Ended { status: None, .. }
    ));
    assert!(alice.endpoint.leg(caller.leg.id()).is_none());
    assert!(bob.endpoint.leg(callee.leg.id()).is_none());
}

#[tokio::test]
async fn a_call_works_over_udp() {
    whole_call(Protocol::Udp).await;
}

#[tokio::test]
async fn a_call_works_over_tcp() {
    whole_call(Protocol::Tcp).await;
}

#[tokio::test]
async fn a_call_works_over_tls() {
    whole_call(Protocol::Tls).await;
}

#[tokio::test]
async fn the_callee_can_hang_up() {
    let (alice, mut bob) = phones().await;
    let (mut caller, callee) = talk(&alice, &mut bob, Protocol::Udp).await;
    callee.leg.hang_up().await;
    assert!(matches!(caller.next().await, LegEvent::Ended { .. }));
}

#[tokio::test]
async fn a_refusal_gives_its_status() {
    let (alice, mut bob) = phones().await;
    let mut caller = alice.call(&bob, Protocol::Udp);
    let callee = bob.next_call().await;
    callee.leg.reject(StatusCode::BUSY_HERE).await;
    assert_eq!(
        caller.next().await,
        LegEvent::Ended {
            status: Some(StatusCode::BUSY_HERE),
            reason: "Busy Here".into(),
        }
    );
    assert_eq!(callee.leg.accept(ANSWER).await, Err(LegError::WrongPhase));
}

#[tokio::test]
async fn the_caller_can_give_up_while_it_rings() {
    let (alice, mut bob) = phones().await;
    let mut caller = alice.call(&bob, Protocol::Udp);
    let mut callee = bob.next_call().await;
    callee.leg.ring().await.unwrap();
    assert_eq!(caller.next().await, LegEvent::Ringing);

    caller.leg.hang_up().await;
    let ended = |event| match event {
        LegEvent::Ended { status, .. } => status,
        other => panic!("{other:?}"),
    };
    let terminated = Some(StatusCode::REQUEST_TERMINATED);
    assert_eq!(ended(callee.next().await), terminated);
    assert_eq!(ended(caller.next().await), terminated);
}

#[tokio::test]
async fn a_call_given_up_at_once_never_stays_open() {
    let (alice, mut bob) = phones().await;
    let caller = alice.call(&bob, Protocol::Udp);
    // Before any sign of life: the CANCEL must wait for it.
    caller.leg.hang_up().await;
    let mut callee = bob.next_call().await;
    let _ = callee.leg.accept(ANSWER).await;
    assert!(matches!(callee.next().await, LegEvent::Ended { .. }));
}

#[tokio::test]
async fn both_parties_can_change_the_media() {
    let (alice, mut bob) = phones().await;
    let (mut caller, mut callee) = talk(&alice, &mut bob, Protocol::Udp).await;

    let (asker, answerer) = (caller.leg.clone(), callee.leg.clone());
    let answer = tokio::spawn(async move { asker.offer("v=0\r\ns=hold\r\n").await });
    assert_eq!(
        callee.next().await,
        LegEvent::Offer {
            sdp: Some("v=0\r\ns=hold\r\n".into())
        }
    );
    answerer.answer_offer(Ok("v=0\r\ns=held\r\n".into())).await;
    assert_eq!(answer.await.unwrap(), Ok(Some("v=0\r\ns=held\r\n".into())));

    let asker = callee.leg.clone();
    let answer = tokio::spawn(async move { asker.offer(OFFER).await });
    assert!(matches!(caller.next().await, LegEvent::Offer { .. }));
    caller
        .leg
        .answer_offer(Err(StatusCode::NOT_ACCEPTABLE_HERE))
        .await;
    let refusal = LegError::Refused(StatusCode::NOT_ACCEPTABLE_HERE);
    assert_eq!(answer.await.unwrap(), Err(refusal));

    // The refusal leaves the call as it was.
    caller.leg.hang_up().await;
    assert!(matches!(callee.next().await, LegEvent::Ended { .. }));
}

#[tokio::test]
async fn simultaneous_changes_end_up_accepted() {
    let (alice, mut bob) = phones().await;
    let (mut caller, mut callee) = talk(&alice, &mut bob, Protocol::Udp).await;
    let first = tokio::spawn({
        let leg = caller.leg.clone();
        async move { leg.offer(OFFER).await }
    });
    let second = tokio::spawn({
        let leg = callee.leg.clone();
        async move { leg.offer(OFFER).await }
    });
    let answers = async {
        loop {
            let leg = tokio::select! {
                event = caller.next() => { assert!(matches!(event, LegEvent::Offer { .. })); &caller.leg }
                event = callee.next() => { assert!(matches!(event, LegEvent::Offer { .. })); &callee.leg }
            };
            leg.answer_offer(Ok(ANSWER.into())).await;
        }
    };
    let results = async { (first.await.unwrap(), second.await.unwrap()) };
    tokio::select! {
        () = answers => {}
        (first, second) = results => {
            assert_eq!(first, Ok(Some(ANSWER.into())));
            assert_eq!(second, Ok(Some(ANSWER.into())));
        }
    }
}

#[tokio::test]
async fn messages_can_be_exchanged_during_the_call() {
    let (alice, mut bob) = phones().await;
    let (caller, mut callee) = talk(&alice, &mut bob, Protocol::Tcp).await;
    let key = b"Signal=5\r\nDuration=160\r\n".to_vec();
    caller
        .leg
        .send_info("application/dtmf-relay", key.clone())
        .await
        .unwrap();
    assert_eq!(
        callee.next().await,
        LegEvent::Info {
            content_type: "application/dtmf-relay".into(),
            body: key,
        }
    );
}

/// A request that arrives after a later one is refused: they must leave in
/// the order of their numbers.
#[tokio::test(flavor = "multi_thread")]
async fn simultaneous_messages_are_all_accepted() {
    let (alice, mut bob) = phones().await;
    let (caller, _callee) = talk(&alice, &mut bob, Protocol::Udp).await;
    for _ in 0..30 {
        let mut messages = tokio::task::JoinSet::new();
        for number in 0..100 {
            let leg = caller.leg.clone();
            let body = format!("{number}").into_bytes();
            messages.spawn(async move { leg.send_info("text/plain", body).await });
        }
        let results = messages.join_all().await;
        assert!(results.iter().all(Result::is_ok), "{results:?}");
    }
}
