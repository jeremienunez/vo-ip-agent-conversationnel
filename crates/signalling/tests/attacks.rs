//! Attacks on the accounts, and attempts to shut the others out.

use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};
use tokio::task::JoinSet;
use tokio::time::{interval, sleep, timeout};

use voip_testkit::raw::{authorization, parameter, RawPhone};
use voip_testkit::{assert_they_talk, PhoneSettings, Platform, Protocol};

/// Someone else than the phones of the tests, who are all at 127.0.0.1.
const STRANGER: IpAddr = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));

/// Register once with `password` and return the answer.
async fn attempt(phone: &RawPhone, user: &str, password: &str) -> String {
    let challenge = phone.register(None).await;
    assert!(challenge.starts_with("SIP/2.0 401"), "{challenge}");
    let credentials = authorization(user, password, &challenge, "00000001");
    phone.register(Some(&credentials)).await
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_passwords_block_the_account_for_their_source() {
    let platform = Platform::start_with(&[("SIP_AUTH_MAX_FAILURES", "3")]).await;
    let guesser = RawPhone::new(platform.sip_addr, "alice").await;
    for guess in ["alice", "1234", "password"] {
        let refused = attempt(&guesser, "alice", guess).await;
        assert!(refused.starts_with("SIP/2.0 401"), "{refused}");
    }

    // Even the right password is not looked at any more.
    let blocked = attempt(&guesser, "alice", "alice-pw").await;
    assert!(blocked.starts_with("SIP/2.0 503"), "{blocked}");
    let wait: u32 = blocked
        .lines()
        .find_map(|line| line.strip_prefix("Retry-After:"))
        .expect("the phone is not told when to come back")
        .trim()
        .parse()
        .unwrap();
    assert!((1..=300).contains(&wait), "{wait}");
    platform
        .wait_for_metric("voip_registration_total{result=\"blocked\"} 1")
        .await;

    // The other phones behind the same address still register.
    let bob = RawPhone::new(platform.sip_addr, "bob").await;
    let accepted = attempt(&bob, "bob", "bob-pw").await;
    assert!(accepted.starts_with("SIP/2.0 200"), "{accepted}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_source_can_try_again_after_the_block() {
    let platform =
        Platform::start_with(&[("SIP_AUTH_MAX_FAILURES", "1"), ("SIP_AUTH_BLOCK_SECS", "1")]).await;
    let phone = RawPhone::new(platform.sip_addr, "alice").await;
    attempt(&phone, "alice", "typo").await;
    let blocked = attempt(&phone, "alice", "alice-pw").await;
    assert!(blocked.starts_with("SIP/2.0 503"), "{blocked}");

    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let accepted = attempt(&phone, "alice", "alice-pw").await;
    assert!(accepted.starts_with("SIP/2.0 200"), "{accepted}");
}

/// A REGISTER captured on the network must not let anyone else register: they
/// would receive the calls of the subscriber.
#[tokio::test(flavor = "multi_thread")]
async fn a_captured_registration_cannot_be_replayed() {
    let platform = Platform::start().await;
    let alice = RawPhone::new(platform.sip_addr, "alice").await;
    let thief = RawPhone::new(platform.sip_addr, "alice").await;

    let challenge = alice.register(None).await;
    assert!(challenge.starts_with("SIP/2.0 401"), "{challenge}");
    let captured = authorization("alice", "alice-pw", &challenge, "00000001");
    let accepted = alice.register(Some(&captured)).await;
    assert!(accepted.starts_with("SIP/2.0 200"), "{accepted}");

    let replayed = thief.register(Some(&captured)).await;
    assert!(replayed.starts_with("SIP/2.0 401"), "{replayed}");

    // Alice can still refresh her registration with the same challenge.
    let refreshed = authorization("alice", "alice-pw", &challenge, "00000002");
    let accepted = alice.register(Some(&refreshed)).await;
    assert!(accepted.starts_with("SIP/2.0 200"), "{accepted}");

    // A nonce that this server never issued.
    let forged = challenge.replace(parameter(&challenge, "nonce"), &"0f".repeat(16));
    let forged = thief
        .register(Some(&authorization(
            "alice", "alice-pw", &forged, "00000001",
        )))
        .await;
    assert!(forged.starts_with("SIP/2.0 401"), "{forged}");
}

/// Guesses sent all at once must not pass while the first ones are looked at.
#[tokio::test(flavor = "multi_thread")]
async fn guessing_in_parallel_gives_no_more_attempts() {
    const LIMIT: usize = 3;
    let platform = Platform::start_with(&[("SIP_AUTH_MAX_FAILURES", "3")]).await;
    let mut guesses = JoinSet::new();
    for guess in 0..200 {
        let phone = RawPhone::new(platform.sip_addr, "alice").await;
        let challenge = phone.register(None).await;
        let proof = authorization("alice", &format!("guess-{guess}"), &challenge, "00000001");
        guesses.spawn(async move { phone.register(Some(&proof)).await });
    }
    let answers = guesses.join_all().await;
    let looked_at = answers
        .iter()
        .filter(|answer| answer.starts_with("SIP/2.0 401"))
        .count();
    assert!(looked_at <= LIMIT, "{looked_at} passwords were tried");
}

/// The source of a datagram can be forged. Without the challenge that was sent
/// to that address, what it contains must not count against anyone.
#[tokio::test(flavor = "multi_thread")]
async fn a_stranger_cannot_lock_a_subscriber_out() {
    let platform = Platform::start_with(&[("SIP_AUTH_MAX_FAILURES", "3")]).await;
    let stranger = RawPhone::at(STRANGER, platform.sip_addr, "alice").await;
    // Sent with the address of Alice, but the answers go to her.
    let forged = RawPhone::new(platform.sip_addr, "alice").await;
    for _ in 0..40 {
        let challenge = stranger.register(None).await;
        let wrong = authorization("alice", "wrong", &challenge, "00000001");
        forged.register(Some(&wrong)).await;
        forged.register(Some("Digest nonsense")).await;
    }

    let alice = RawPhone::new(platform.sip_addr, "alice").await;
    let accepted = attempt(&alice, "alice", "alice-pw").await;
    assert!(accepted.starts_with("SIP/2.0 200"), "{accepted}");
}

/// A refusal repeated until it is acknowledged would let anyone drown a victim
/// in answers, by sending requests in their name (RFC 3261 §26.3.2.4).
#[tokio::test(flavor = "multi_thread")]
async fn a_call_without_a_proof_gets_a_single_answer() {
    let platform = Platform::start().await;
    let victim = RawPhone::new(platform.sip_addr, "alice").await;
    victim.send(&victim.request("INVITE", "bob", None)).await;
    let mut answers = Vec::new();
    while let Some(answer) = victim.receive_within(Duration::from_secs(2)).await {
        answers.push(answer.lines().next().unwrap().to_string());
    }
    assert_eq!(answers, ["SIP/2.0 401 Unauthorized"]);
}

/// What is remembered of the requests of strangers would fill the memory.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_remembered_of_strangers() {
    let platform = Platform::start().await;
    let stranger = RawPhone::at(STRANGER, platform.sip_addr, "alice").await;
    for (method, unique) in [
        ("REGISTER", "nonce=\""),
        ("INVITE", "nonce=\""),
        ("OPTIONS", "To: "),
    ] {
        let request = stranger.request(method, "bob", None);
        let mut answers = Vec::new();
        for _ in 0..2 {
            stranger.send(&request).await;
            let answer = stranger.receive().await.expect("no answer");
            let start = answer.find(unique).unwrap_or_else(|| panic!("{answer}"));
            answers.push(answer[start..].lines().next().unwrap().to_string());
        }
        // The copy of a remembered request is given the very same answer.
        assert_ne!(answers[0], answers[1], "{method}");
    }
}

/// Knowing that a call exists is not enough to act on it.
#[tokio::test(flavor = "multi_thread")]
async fn a_stranger_cannot_act_on_a_call() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
    let (call_id, ..) = alice_call.leg().dialog_identifiers().unwrap();

    let stranger = RawPhone::at(STRANGER, platform.sip_addr, "alice").await;
    for method in ["BYE", "INVITE", "UPDATE", "INFO", "REFER", "CANCEL"] {
        let request = stranger.request(method, "bob", None);
        let own_id = request
            .lines()
            .find_map(|line| line.strip_prefix("Call-ID: "));
        let request = request.replace(own_id.unwrap(), &call_id);
        for request in [
            request.clone(),
            request.replace("To: <sip:bob@pbx.test>", "To: <sip:bob@pbx.test>;tag=guess"),
        ] {
            stranger.send(&request).await;
            let answer = stranger.receive().await.expect("no answer");
            let refused = ["SIP/2.0 481", "SIP/2.0 401"];
            assert!(
                refused.iter().any(|status| answer.starts_with(status)),
                "{answer}"
            );
        }
    }
    assert_they_talk(&alice_call, &bob_call).await;
    alice_call.hang_up().await;
    bob_call.ended().await;
}

async fn connect(from: IpAddr, platform: &Platform) -> std::io::Result<TcpStream> {
    let socket = TcpSocket::new_v4()?;
    socket.bind((from, 0).into())?;
    socket
        .connect(platform.service.sip_addr(Protocol::Tcp))
        .await
}

/// Whether the server still holds this connection.
async fn is_open(stream: &mut TcpStream) -> bool {
    stream.write_all(b"\r\n\r\n").await.is_ok() && matches!(stream.read(&mut [0; 2]).await, Ok(2))
}

/// Connections cost memory: one address must not take them all.
#[tokio::test(flavor = "multi_thread")]
async fn a_stranger_cannot_take_every_connection() {
    let platform = Platform::start().await;
    let mut held = Vec::new();
    let refused = loop {
        let mut stream = connect(STRANGER, &platform).await.unwrap();
        if !is_open(&mut stream).await {
            break true;
        }
        held.push(stream);
        if held.len() > 5000 {
            break false;
        }
    };
    assert!(refused, "{} connections are held", held.len());

    let settings = PhoneSettings::of("alice").protocol(Protocol::Tcp);
    let alice = platform.registered_with(settings).await;
    drop(alice);

    // The place is free again when they leave.
    drop(held);
    timeout(Duration::from_secs(5), async {
        while !is_open(&mut connect(STRANGER, &platform).await.unwrap()).await {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the connections closed are still counted");
}

/// Whoever sends more than the service can read would keep everyone waiting.
#[tokio::test(flavor = "multi_thread")]
async fn a_flood_does_not_silence_the_subscribers() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    // Twenty thousand requests per second.
    let mut strangers = JoinSet::new();
    for _ in 0..4 {
        let phone = RawPhone::at(STRANGER, platform.sip_addr, "mallory").await;
        strangers.spawn(async move {
            let mut ticker = interval(Duration::from_millis(10));
            loop {
                ticker.tick().await;
                for _ in 0..50 {
                    phone.send(phone.request("INVITE", "alice", None)).await;
                }
            }
        });
    }
    sleep(Duration::from_millis(500)).await;
    for _ in 0..5 {
        let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
        assert_they_talk(&alice_call, &bob_call).await;
        alice_call.hang_up().await;
        bob_call.ended().await;
    }
    // Neither does it shut out those who arrive from somewhere else.
    let elsewhere = Ipv4Addr::new(127, 0, 0, 3).into();
    let carol = RawPhone::at(elsewhere, platform.sip_addr, "carol").await;
    let accepted = attempt(&carol, "carol", "carol-pw").await;
    assert!(accepted.starts_with("SIP/2.0 200"), "{accepted}");
    strangers.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_that_floods_is_closed() {
    let platform = Platform::start().await;
    let mut stream = connect(STRANGER, &platform).await.unwrap();
    let phone = RawPhone::at(STRANGER, platform.sip_addr, "mallory").await;
    let request = phone.request("OPTIONS", "", None).replace("/UDP", "/TCP");
    let flood = async {
        // Writing fails once the server has closed the connection.
        while stream.write_all(request.as_bytes()).await.is_ok() {}
    };
    timeout(Duration::from_secs(20), flood)
        .await
        .expect("the connection is still open");
    // Those who proved who they are do not notice.
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
    assert_they_talk(&alice_call, &bob_call).await;
}
