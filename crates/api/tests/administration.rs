//! Users, SIP accounts, registered phones and call journal.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::json;

use support::{token, wait_for_state, Api};
use voip_api::auth::Role;
use voip_common::Storage;
use voip_testkit::{PhoneSettings, Platform, DOMAIN};

async fn database() -> (String, Storage) {
    let url = std::env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL is not set");
    let storage = Storage::connect(&url).await.unwrap();
    (url, storage)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_administrator_sees_the_registered_phones() {
    let platform = Platform::start().await;
    let api = Api::for_platform(&platform, None).await;
    let _phones = [
        platform.registered("alice").await,
        platform.registered("bob").await,
    ];
    let admin = token("root", Role::Admin);

    let (status, list) = api.get("/api/v1/registrations?page_size=1", &admin).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["page"]["total_items"], 2);
    assert_eq!(list["page"]["has_next"], true);
    let phones = list["items"].as_array().unwrap();
    assert_eq!(phones.len(), 1);
    assert_eq!(phones[0]["source_ip"], "127.0.0.1");
    assert_eq!(phones[0]["user_agent"], "testkit");
    assert!(phones[0]["contact"].as_str().unwrap().starts_with("sip:"));
    let [from, until] = ["registered_at", "expires_at"].map(|date| phones[0][date].as_str());
    assert!(from.unwrap() < until.unwrap(), "{list}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TEST_DATABASE_URL"]
async fn an_administrator_manages_the_users() {
    let (_, storage) = database().await;
    // The signalling service is not involved.
    let api = Api::start("http://127.0.0.1:9", Some(storage)).await;
    let admin = token("root", Role::Admin);
    let email = format!("{}@example.test", uuid::Uuid::new_v4().simple());

    let user = json!({ "email": email, "display_name": "Alice", "role": "admin" });
    let (status, created) = api.post("/api/v1/users", &admin, user.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["role"], "admin");
    assert!(created["created_at"].as_str().unwrap().ends_with('Z'));
    let (status, answer) = api.post("/api/v1/users", &admin, user).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    let nonsense = json!({ "email": "nobody" });
    let (status, answer) = api.post("/api/v1/users", &admin, nonsense).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");

    let path = format!("/api/v1/users/{}", created["id"].as_str().unwrap());
    assert_eq!(api.get(&path, &admin).await, (StatusCode::OK, created));
    let (status, list) = api.get("/api/v1/users?page_size=1", &admin).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["items"].as_array().unwrap().len(), 1);

    assert_eq!(api.delete(&path, &admin).await.0, StatusCode::NO_CONTENT);
    assert_eq!(api.get(&path, &admin).await.0, StatusCode::NOT_FOUND);
    assert_eq!(api.delete(&path, &admin).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TEST_DATABASE_URL"]
async fn a_new_subscriber_calls_and_the_call_is_journaled() {
    let (url, storage) = database().await;
    // The accounts only come from the database.
    let platform = Platform::start_with(&[("DATABASE_URL", &url), ("SIP_ACCOUNTS", "")]).await;
    let api = Api::for_platform(&platform, Some(storage)).await;
    let admin = token("root", Role::Admin);

    let unique = uuid::Uuid::new_v4().simple().to_string();
    let user = json!({ "email": format!("{unique}@example.test") });
    let (status, user) = api.post("/api/v1/users", &admin, user).await;
    assert_eq!(status, StatusCode::CREATED, "{user}");
    let devices = format!("/api/v1/users/{}/devices", user["id"].as_str().unwrap());
    let (caller, callee) = (format!("a{unique}"), format!("b{unique}"));
    for username in [&caller, &callee] {
        let device = json!({ "username": username, "password": "a long password" });
        let (status, device) = api.post(&devices, &admin, device).await;
        assert_eq!(status, StatusCode::CREATED, "{device}");
        assert!(!device.to_string().contains("ha1"), "{device}");
    }

    let settings = |user: &str| PhoneSettings::of(user).password("a long password");
    let alice = platform.registered_with(settings(&caller)).await;
    let mut bob = platform.registered_with(settings(&callee)).await;
    let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
    let (_, live) = api.get("/api/v1/calls", &token(&caller, Role::Agent)).await;
    let id = live["items"][0]["id"].as_str().unwrap().to_string();
    tokio::time::sleep(Duration::from_millis(500)).await;
    bob_call.hang_up().await;
    alice_call.ended().await;

    // Once finished, the call is served from the journal.
    let agent = token(&caller, Role::Agent);
    let call = wait_for_state(&api, &id, &agent, "completed").await;
    assert_eq!(call["to"], format!("sip:{callee}@{DOMAIN}"));
    assert!(call["duration_seconds"].as_f64().unwrap() >= 0.4, "{call}");
    assert_eq!(call["codec"], "PCMU");
    let (_, history) = api.get("/api/v1/history?page_size=200", &admin).await;
    let journaled = history["items"].as_array().unwrap();
    assert!(journaled.iter().any(|call| call["id"] == id.as_str()));

    // A deleted device cannot come back.
    let (_, list) = api.get(&devices, &admin).await;
    let device = list[0]["id"].as_str().unwrap();
    let path = format!("/api/v1/devices/{device}");
    assert_eq!(api.delete(&path, &admin).await.0, StatusCode::NO_CONTENT);
    let phone = platform.phone(settings(&caller)).await;
    assert_eq!(phone.register().await, 401);
    platform.service.shut_down().await;
}
