//! Things that happen at the very same time. Whoever wins, every call must
//! end, its audio ports must be free again, and the service must go on.

use std::time::{Duration, Instant};

use rand::rngs::StdRng;
use rand::seq::SliceRandom;
use rand::{Rng, SeedableRng};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};
use tonic::Code;

use voip_common::proto::common::CallId;
use voip_common::proto::sip as pb;
use voip_testkit::damage::{assert_no_panic, campaign_duration, campaign_seed, count_panics};
use voip_testkit::{assert_they_talk, Phone, PhoneCall, PhoneSettings, Platform, DOMAIN};

/// Rounds of a race, each with another gap between the two.
const ROUNDS: u32 = 25;

/// Alice, Bob, and `count` people called `user0`, `user1`...
fn accounts(count: usize) -> String {
    let others = (0..count).map(|number| format!("user{number}"));
    let everyone = ["alice".into(), "bob".into()].into_iter().chain(others);
    let accounts: Vec<String> = everyone
        .map(|user: String| format!("{user}:{user}-pw"))
        .collect();
    accounts.join(",")
}

/// Something that happens a little later: from nothing to the time of a round
/// trip.
async fn after<T>(round: u32, action: impl std::future::Future<Output = T>) -> T {
    sleep(Duration::from_micros(80) * round).await;
    action.await
}

/// Nothing is left of the calls, and the next one works.
async fn assert_all_is_well(platform: &Platform, alice: &Phone, bob: &mut Phone) {
    platform.wait_for_silence().await;
    let (alice_call, bob_call) = platform.conversation(alice, bob).await;
    assert_they_talk(&alice_call, &bob_call).await;
    alice_call.hang_up().await;
    bob_call.ended().await;
    platform.wait_for_silence().await;
    assert_no_panic();
}

#[tokio::test(flavor = "multi_thread")]
async fn both_hang_up_at_once() {
    count_panics();
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    for round in 0..ROUNDS {
        let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
        tokio::join!(alice_call.hang_up(), after(round, bob_call.hang_up()));
    }
    assert_all_is_well(&platform, &alice, &mut bob).await;
}

/// The answer and the cancellation cross on the way.
#[tokio::test(flavor = "multi_thread")]
async fn the_caller_gives_up_as_the_callee_answers() {
    count_panics();
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    for round in 0..ROUNDS {
        let alice_call = alice.dial("bob").await;
        let bob_call = bob.ringing().await;
        tokio::join!(bob_call.try_to_accept(), after(round, alice_call.hang_up()));
        // Bob must not stay alone on the line.
        bob_call.ended().await;
    }
    assert_all_is_well(&platform, &alice, &mut bob).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn both_change_the_audio_at_once() {
    count_panics();
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
    for round in 0..3 {
        tokio::join!(alice_call.hold(), after(round, bob_call.hold()));
        tokio::join!(alice_call.resume(), after(round, bob_call.resume()));
    }
    assert_they_talk(&alice_call, &bob_call).await;
    alice_call.hang_up().await;
    bob_call.ended().await;
    assert_all_is_well(&platform, &alice, &mut bob).await;
}

/// Each one gives their place, to the same person.
#[tokio::test(flavor = "multi_thread")]
async fn both_leave_at_once() {
    count_panics();
    let platform = Platform::start_with(&[("SIP_RING_TIMEOUT_SECS", "1")]).await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let mut carol = platform.registered("carol").await;
    for round in 0..10 {
        let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
        let carol_uri = || voip_sip::SipUri::new(Some("carol"), DOMAIN, None);
        tokio::join!(
            alice_call.try_to_transfer(carol_uri()),
            after(round, bob_call.try_to_transfer(carol_uri())),
        );
        let carol_call = carol.ringing().await;
        carol_call.try_to_accept().await;
        // Someone talks with Carol, the other one left.
        sleep(Duration::from_millis(50)).await;
        carol_call.hang_up().await;
        tokio::join!(alice_call.hang_up(), bob_call.hang_up());
    }
    assert_all_is_well(&platform, &alice, &mut bob).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_is_ended_by_everyone_at_once() {
    count_panics();
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let grpc = platform.grpc().await;
    for round in 0..ROUNDS {
        let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
        let everything = pb::ListCallsRequest::default();
        let list = grpc.clone().list_calls(everything).await.unwrap();
        let calls = list.into_inner().calls;
        let [call] = calls.as_slice() else {
            panic!("{} calls", calls.len());
        };
        let id = call.call_id.clone().unwrap().id;
        let end = async || {
            let call_id = Some(CallId {
                id: id.clone(),
                ..Default::default()
            });
            let reason = "enough".to_string();
            let request = pb::ByeRequest { call_id, reason };
            match grpc.clone().bye(request).await {
                Ok(_) => {}
                Err(status) => assert_eq!(status.code(), Code::NotFound, "{status}"),
            }
        };
        tokio::join!(
            end(),
            after(round, end()),
            after(round, alice_call.hang_up()),
            bob_call.hang_up(),
        );
        platform.wait_for_silence().await;
    }
    assert_all_is_well(&platform, &alice, &mut bob).await;
}

/// More calls than audio ports, all at once: some are refused, none breaks the
/// others, and the ports serve again.
#[tokio::test(flavor = "multi_thread")]
async fn the_audio_ports_run_out() {
    const PLACES: usize = 4;
    count_panics();
    // Four ports per call, out of the way of the other tests.
    let platform =
        Platform::start_with(&[("RTP_PORT_MIN", "10400"), ("RTP_PORT_MAX", "10415")]).await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    for _ in 0..5 {
        let mut attempts = JoinSet::new();
        for _ in 0..3 * PLACES {
            let call = alice.dial("bob").await;
            attempts.spawn(async move { (call.answered().await, call) });
        }
        let mut answered = Vec::new();
        let mut accepted = 0;
        while let Ok(Some(call)) = timeout(Duration::from_millis(500), bob.next_call()).await {
            if call.try_to_accept().await {
                accepted += 1;
            }
            answered.push(call);
        }
        let outcomes = attempts.join_all().await;
        let talking: Vec<PhoneCall> = outcomes
            .into_iter()
            .filter_map(|(outcome, call)| match outcome {
                Ok(()) => Some(call),
                Err(status) => {
                    assert!((480..600).contains(&status), "{status}");
                    None
                }
            })
            .collect();
        assert!((1..=PLACES).contains(&talking.len()), "{}", talking.len());
        assert_eq!(talking.len(), accepted);
        for call in talking {
            call.hang_up().await;
        }
        platform.wait_for_silence().await;
    }
    assert_all_is_well(&platform, &alice, &mut bob).await;
}

/// The phones of a whole company start again after a power cut.
#[tokio::test(flavor = "multi_thread")]
async fn everyone_registers_at_once() {
    const PHONES: usize = 300;
    count_panics();
    let platform = Platform::start_with(&[("SIP_ACCOUNTS", &accounts(PHONES))]).await;
    let mut phones = JoinSet::new();
    for number in 0..PHONES {
        let settings = PhoneSettings::of(&format!("user{number}"));
        let phone = platform.phone(settings).await;
        phones.spawn(async move { phone.register().await });
    }
    let outcomes = phones.join_all().await;
    assert!(outcomes.iter().all(|status| *status == 200), "{outcomes:?}");
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    assert_all_is_well(&platform, &alice, &mut bob).await;
}

/// The same person, on many phones that come and go together.
#[tokio::test(flavor = "multi_thread")]
async fn one_subscriber_registers_many_phones_at_once() {
    count_panics();
    let platform = Platform::start().await;
    let mut phones = JoinSet::new();
    for _ in 0..30 {
        let phone = platform.phone(PhoneSettings::of("carol")).await;
        phones.spawn(async move {
            let mut accepted = 0;
            for _ in 0..5 {
                accepted += u32::from(phone.register().await == 200);
                assert_eq!(phone.unregister().await, 200);
            }
            accepted
        });
    }
    let accepted: u32 = phones.join_all().await.into_iter().sum();
    assert!(accepted > 0);
    let alice = platform.registered("alice").await;
    // Nothing is left of the phones of Carol.
    assert_eq!(alice.refused("carol").await, 480);
    let mut bob = platform.registered("bob").await;
    assert_all_is_well(&platform, &alice, &mut bob).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_service_stops_in_the_rush() {
    count_panics();
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let mut calls = Vec::new();
    for _ in 0..20 {
        calls.push(alice.dial("bob").await);
    }
    let picking_up = tokio::spawn(async move {
        while let Some(call) = bob.next_call().await {
            call.try_to_accept().await;
            calls.push(call);
        }
    });
    sleep(Duration::from_millis(20)).await;
    let stop = platform.service.shut_down();
    timeout(Duration::from_secs(10), stop).await.expect("stuck");
    picking_up.abort();
    assert_no_panic();
}

// ----- Anything, at any time -----

const CROWD: usize = 8;

/// Someone who does anything, at any time, with all their calls. Returns their
/// phone, and the number of calls it took.
async fn restless(mut phone: Phone, mut random: StdRng, end: Instant) -> (Phone, usize) {
    let mut calls: Vec<PhoneCall> = Vec::new();
    let mut conversations = 0;
    while Instant::now() < end {
        let someone = format!("user{}", random.gen_range(0..CROWD));
        if calls.len() < 4 && random.gen_bool(0.3) {
            calls.push(phone.dial(&someone).await);
        }
        let patience = Duration::from_millis(random.gen_range(0..10));
        if let Ok(Some(call)) = timeout(patience, phone.next_call()).await {
            match random.gen_range(0..10) {
                0 => call.leg().reject(voip_sip::StatusCode(486)).await,
                1 => {}
                _ => conversations += usize::from(call.try_to_accept().await),
            }
            calls.push(call);
        }
        let Some(call) = calls.choose(&mut random) else {
            continue;
        };
        let other = calls
            .choose(&mut random)
            .and_then(|o| o.find_replacement(&someone));
        let action = async {
            match random.gen_range(0..12) {
                0 | 1 => call.leg().hang_up().await,
                2 => drop(call.try_to_change("sendonly").await),
                3 => drop(call.try_to_change("sendrecv").await),
                4 => drop(call.leg().send_info("text/plain", b"hello".to_vec()).await),
                5 => {
                    let target = voip_sip::SipUri::new(Some(&someone), DOMAIN, None);
                    call.try_to_transfer(target).await;
                }
                6 => {
                    if let Some(target) = other {
                        call.try_to_transfer(target).await;
                    }
                }
                _ => {}
            }
        };
        // They do not always wait for the outcome.
        let _ = timeout(Duration::from_millis(200), action).await;
        if calls.len() >= 4 {
            let call = calls.swap_remove(random.gen_range(0..calls.len()));
            call.leg().hang_up().await;
        }
    }
    for call in calls {
        let _ = timeout(Duration::from_secs(1), call.leg().hang_up()).await;
    }
    (phone, conversations)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restless_crowd_leaves_nothing_behind() {
    count_panics();
    let platform = Platform::start_with(&[
        ("SIP_ACCOUNTS", &accounts(CROWD)),
        ("SIP_RING_TIMEOUT_SECS", "1"),
    ])
    .await;
    let mut crowd = JoinSet::new();
    let mut phones = Vec::new();
    for number in 0..CROWD {
        phones.push(platform.registered(&format!("user{number}")).await);
    }
    let end = Instant::now() + 2 * campaign_duration();
    for (phone, seed) in phones.into_iter().zip(campaign_seed()..) {
        crowd.spawn(restless(phone, StdRng::seed_from_u64(seed), end));
    }
    // They stay reachable: what the service does not end is its own fault.
    let (_phones, conversations): (Vec<_>, Vec<_>) = crowd.join_all().await.into_iter().unzip();
    let conversations: usize = conversations.into_iter().sum();
    println!("{conversations} conversations");
    assert!(conversations > 0);
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    assert_all_is_well(&platform, &alice, &mut bob).await;
}
