//! Challenges, on requests and on calls.
use std::net::{IpAddr, Ipv4Addr};

use crate::support::{answered, phones, soon, ANSWER};
use voip_sip::auth::{Credentials, DigestServer, Login, Verdict};
use voip_sip::message::{headers, Request};
use voip_sip::{LegEvent, Method, Protocol, SipUri, StatusCode};

/// Where the phones of these tests are.
const PHONE: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
/// MD5 of `alice:pbx.test:secret`.
const HA1: &str = "3806e6b4bb240a49ce58b1b2ede40a0c";

fn login(password: &str) -> Login {
    Login {
        username: "alice".into(),
        password: password.into(),
    }
}

fn verdict(server: &DigestServer, request: &Request, header: &str, ha1: &str) -> Option<Verdict> {
    let credentials = Credentials::parse(request.headers.get(header)?)?;
    Some(server.verify(&credentials, request, PHONE, Some(ha1)))
}

#[tokio::test]
async fn a_registration_answers_the_challenge() {
    let (alice, mut registrar) = phones().await;
    let server = DigestServer::new("pbx.test");
    let request = alice.endpoint.new_request(
        Method::Register,
        SipUri::new(None, "pbx.test", None),
        &alice.address(),
        &alice.address(),
        registrar.peer(Protocol::Udp),
    );
    let endpoint = alice.endpoint.clone();
    let peer = registrar.peer(Protocol::Udp);
    let status = tokio::spawn(async move {
        let login = login("secret");
        let response = endpoint.request(request, peer, Some(&login)).await;
        response.unwrap().status
    });

    let first = registrar.next_register().await;
    let refusal = first
        .request
        .response(StatusCode::UNAUTHORIZED)
        .with_header(headers::WWW_AUTHENTICATE, server.challenge(PHONE, false));
    first.respond(refusal).await;
    let second = registrar.next_register().await;
    assert_eq!(
        verdict(&server, &second.request, headers::AUTHORIZATION, HA1),
        Some(Verdict::Accepted)
    );
    assert_eq!(second.request.call_id(), first.request.call_id());
    second.reply(StatusCode::OK).await;
    assert_eq!(soon(status).await.unwrap(), StatusCode::OK);
}

#[tokio::test]
async fn a_call_answers_the_challenge_only_once() {
    let (alice, mut server_side) = phones().await;
    let server = DigestServer::new("pbx.test");
    let peer = server_side.peer(Protocol::Udp);
    for (password, expected) in [("secret", Verdict::Accepted), ("guess", Verdict::Wrong)] {
        let mut caller = alice.call_peer(server_side.address(), peer, Some(login(password)));
        let first = server_side.next_call().await;
        let challenge = Some((headers::PROXY_AUTHENTICATE, server.challenge(PHONE, false)));
        first
            .leg
            .dismiss(StatusCode::PROXY_AUTHENTICATION_REQUIRED, challenge.clone())
            .await;
        let second = server_side.next_call().await;
        let invite = second.leg.invite().unwrap();
        assert_eq!(
            verdict(&server, &invite, headers::PROXY_AUTHORIZATION, HA1),
            Some(expected)
        );
        if expected == Verdict::Accepted {
            second.leg.accept(ANSWER).await.unwrap();
            assert_eq!(caller.next().await, answered());
        } else {
            second
                .leg
                .dismiss(StatusCode::PROXY_AUTHENTICATION_REQUIRED, challenge)
                .await;
            assert!(matches!(
                caller.next().await,
                LegEvent::Ended {
                    status: Some(StatusCode::PROXY_AUTHENTICATION_REQUIRED),
                    ..
                }
            ));
        }
    }
}

#[tokio::test]
async fn a_call_can_be_given_up_after_the_challenge() {
    let (alice, mut server_side) = phones().await;
    let server = DigestServer::new("pbx.test");
    let peer = server_side.peer(Protocol::Udp);
    let mut caller = alice.call_peer(server_side.address(), peer, Some(login("secret")));
    let first = server_side.next_call().await;
    // The first request already gave a sign of life.
    first.leg.ring().await.unwrap();
    assert_eq!(caller.next().await, LegEvent::Ringing);
    let challenge = Some((headers::WWW_AUTHENTICATE, server.challenge(PHONE, false)));
    first.leg.dismiss(StatusCode::UNAUTHORIZED, challenge).await;
    let mut second = server_side.next_call().await;
    second.leg.ring().await.unwrap();
    assert_eq!(caller.next().await, LegEvent::Ringing);

    caller.leg.hang_up().await;
    assert!(matches!(second.next().await, LegEvent::Ended { .. }));
    assert!(matches!(caller.next().await, LegEvent::Ended { .. }));
}
