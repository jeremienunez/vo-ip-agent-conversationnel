//! Calls started, followed, transferred and ended through the API.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use reqwest::StatusCode;
use serde_json::json;

use support::{token, wait_for_state, Api};
use voip_api::auth::Role;
use voip_testkit::{Platform, DOMAIN};

#[tokio::test(flavor = "multi_thread")]
async fn invalid_requests_are_explained() {
    let platform = Platform::start().await;
    let api = Api::for_platform(&platform, None).await;
    let _alice = platform.registered("alice").await;
    let admin = token("root", Role::Admin);

    let calls = "/api/v1/calls";
    for (body, expected) in [
        (json!({ "from": "alice" }), StatusCode::UNPROCESSABLE_ENTITY),
        (
            json!({ "from": "alice", "to": "b ob" }),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({ "from": "alice", "to": "nobody" }),
            StatusCode::NOT_FOUND,
        ),
        // Bob exists but has no phone connected.
        (
            json!({ "from": "alice", "to": "bob" }),
            StatusCode::CONFLICT,
        ),
    ] {
        let (status, answer) = api.post(calls, &admin, body).await;
        assert_eq!(status, expected, "{answer}");
        assert!(!answer["error"]["message"].as_str().unwrap().is_empty());
    }
    assert_eq!(
        api.get("/api/v1/calls/42", &admin).await.0,
        StatusCode::BAD_REQUEST
    );
    let unknown = "/api/v1/calls/00000000-0000-0000-0000-000000000000";
    assert_eq!(api.get(unknown, &admin).await.0, StatusCode::NOT_FOUND);
    assert_eq!(api.delete(unknown, &admin).await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        api.get("/api/v1/calls?page_size=100000", &admin).await.0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_calls_from_their_own_phone_only() {
    let platform = Platform::start().await;
    let api = Api::for_platform(&platform, None).await;
    let mut alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let agent = token("alice", Role::Agent);

    let stolen = json!({ "from": "bob", "to": "alice" });
    let (status, _) = api.post("/api/v1/calls", &agent, stolen).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let call = json!({ "from": "alice", "to": "bob" });
    let (status, call) = api.post("/api/v1/calls", &agent, call).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{call}");
    let id = call["id"].as_str().unwrap();
    let alice_call = alice.answer().await;
    let bob_call = bob.answer().await;

    let call = wait_for_state(&api, id, &agent, "answered").await;
    assert_eq!(call["from"], format!("sip:alice@{DOMAIN}"));
    assert_eq!(call["to"], format!("sip:bob@{DOMAIN}"));
    assert_eq!(call["direction"], "outbound");

    // Another agent neither sees nor cuts the call.
    let carol = token("carol", Role::Agent);
    let path = format!("/api/v1/calls/{id}");
    assert_eq!(api.get(&path, &carol).await.0, StatusCode::FORBIDDEN);
    assert_eq!(api.delete(&path, &carol).await.0, StatusCode::FORBIDDEN);
    let (_, list) = api.get("/api/v1/calls", &carol).await;
    assert_eq!(list["items"], json!([]));
    let (_, list) = api.get("/api/v1/calls", &agent).await;
    assert_eq!(list["page"]["total_items"], 1);

    let (_, stats) = api.get("/api/v1/stats", &agent).await;
    assert_eq!(stats["active_calls"], 1);
    assert_eq!(stats["registrations"], 2);

    assert_eq!(api.delete(&path, &agent).await.0, StatusCode::NO_CONTENT);
    tokio::join!(alice_call.ended(), bob_call.ended());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_gives_their_place_to_someone_else() {
    let platform = Platform::start().await;
    let api = Api::for_platform(&platform, None).await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let mut carol = platform.registered("carol").await;
    let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
    let [as_alice, as_bob, as_carol] =
        ["alice", "bob", "carol"].map(|user| token(user, Role::Agent));
    let (_, live) = api.get("/api/v1/calls", &as_bob).await;
    let id = live["items"][0]["id"].as_str().unwrap().to_string();
    let path = format!("/api/v1/calls/{id}/transfer");

    for (token, body, expected) in [
        // Carol is not in the call, and nobody disposes of another's place.
        (&as_carol, json!({ "to": "carol" }), StatusCode::FORBIDDEN),
        (
            &as_bob,
            json!({ "to": "carol", "by": "alice" }),
            StatusCode::FORBIDDEN,
        ),
        (&as_bob, json!({ "to": "nobody" }), StatusCode::NOT_FOUND),
        (&as_bob, json!({}), StatusCode::UNPROCESSABLE_ENTITY),
    ] {
        let (status, answer) = api.post(&path, token, body).await;
        assert_eq!(status, expected, "{answer}");
    }

    let transfer = json!({ "to": "carol" });
    let (status, body) = api.post(&path, &as_bob, transfer).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let carol_call = carol.answer().await;
    bob_call.ended().await;

    let (_, call) = api.get(&format!("/api/v1/calls/{id}"), &as_alice).await;
    assert_eq!(call["to"], format!("sip:bob@{DOMAIN}"));
    assert_eq!(call["transferred_to"], format!("sip:carol@{DOMAIN}"));
    // Bob still sees the call, but it is not theirs to end any more.
    let path = format!("/api/v1/calls/{id}");
    assert_eq!(api.get(&path, &as_bob).await.0, StatusCode::OK);
    assert_eq!(api.delete(&path, &as_bob).await.0, StatusCode::FORBIDDEN);
    assert_eq!(api.delete(&path, &as_carol).await.0, StatusCode::NO_CONTENT);
    tokio::join!(alice_call.ended(), carol_call.ended());
}
