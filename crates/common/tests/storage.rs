//! Storage tests against a real PostgreSQL server.
//!
//! ```sh
//! TEST_DATABASE_URL=postgresql://… cargo test -p voip-common -- --include-ignored
//! ```
//!
//! They only add rows with unique names, so they can share a database and run
//! in parallel.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use time::OffsetDateTime;
use uuid::Uuid;

use voip_common::digest::ha1;
use voip_common::paging::PageRequest;
use voip_common::storage::{CallRecord, NewDevice, NewUser, Storage};
use voip_common::VoipError;

async fn storage() -> Storage {
    let url = std::env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL is not set");
    Storage::connect(&url).await.unwrap()
}

fn unique(prefix: &str) -> String {
    format!("{prefix}-{}", Uuid::new_v4().simple())
}

async fn new_user(storage: &Storage) -> Uuid {
    let user = NewUser {
        email: format!("{}@example.test", unique("user")),
        display_name: Some("Test".into()),
        role: None,
    };
    storage.create_user(user).await.unwrap().id
}

fn device(user_id: Uuid, username: &str) -> NewDevice {
    NewDevice {
        user_id,
        username: username.into(),
        realm: "pbx.test".into(),
        password: "correct horse".into(),
        kind: None,
    }
}

/// PostgreSQL keeps microseconds.
fn now() -> OffsetDateTime {
    let now = OffsetDateTime::now_utc();
    now.replace_nanosecond(now.nanosecond() / 1000 * 1000)
        .unwrap()
}

fn call(node: &str) -> CallRecord {
    CallRecord {
        id: Uuid::new_v4(),
        sip_call_id: unique("sip"),
        node: node.into(),
        caller: "sip:alice@pbx.test".into(),
        callee: "sip:bob@pbx.test".into(),
        direction: "inbound".into(),
        transferred_to: None,
        codec: None,
        started_at: now(),
        answered_at: None,
        ended_at: None,
        outcome: "in_progress".into(),
        sip_status: None,
        end_reason: None,
        packet_loss_percent: None,
        jitter_ms: None,
        mos: None,
    }
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn users_have_a_unique_email_whatever_its_case() {
    let storage = storage().await;
    let id = new_user(&storage).await;
    let user = storage.get_user(id).await.unwrap();
    assert_eq!(user.role, "agent");
    assert_eq!(user.status, "active");

    let same = NewUser {
        email: user.email.to_uppercase(),
        display_name: None,
        role: None,
    };
    let error = storage.create_user(same).await.unwrap_err();
    assert_eq!(error.to_http_status(), 409, "{error}");

    storage.delete_user(id).await.unwrap();
    assert!(matches!(
        storage.get_user(id).await,
        Err(VoipError::NotFound(_))
    ));
    assert!(storage.delete_user(id).await.is_err());
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn devices_give_the_digest_hash_of_their_password() {
    let storage = storage().await;
    let user = new_user(&storage).await;
    let username = unique("dev");
    let created = storage
        .create_device(device(user, &username))
        .await
        .unwrap();
    assert_eq!(created.kind, "softphone");

    let found = storage
        .find_device_ha1(&username, "pbx.test")
        .await
        .unwrap();
    assert_eq!(found, Some(ha1(&username, "pbx.test", "correct horse")));
    // The hash is only valid for its own realm.
    let other_realm = storage.find_device_ha1(&username, "other.test").await;
    assert_eq!(other_realm.unwrap(), None);

    let duplicate = storage.create_device(device(user, &username)).await;
    assert_eq!(duplicate.unwrap_err().to_http_status(), 409);
    let orphan = storage
        .create_device(device(Uuid::new_v4(), &unique("dev")))
        .await;
    assert_eq!(orphan.unwrap_err().to_http_status(), 404);

    // Deleting a user removes the access of their phones.
    storage.delete_user(user).await.unwrap();
    assert_eq!(
        storage
            .find_device_ha1(&username, "pbx.test")
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn call_records_are_updated_in_place() {
    let storage = storage().await;
    let mut record = call(&unique("node"));
    storage.save_call(&record).await.unwrap();

    record.answered_at = Some(record.started_at + Duration::from_secs(2));
    record.ended_at = Some(record.started_at + Duration::from_secs(62));
    record.outcome = "completed".into();
    record.codec = Some("PCMU".into());
    record.transferred_to = Some("sip:carol@pbx.test".into());
    record.packet_loss_percent = Some(0.5);
    storage.save_call(&record).await.unwrap();

    let stored = storage.get_call(record.id).await.unwrap();
    assert_eq!(stored.outcome, "completed");
    assert_eq!(stored.answered_at, record.answered_at);
    assert_eq!(stored.ended_at, record.ended_at);
    assert_eq!(stored.codec.as_deref(), Some("PCMU"));
    assert_eq!(stored.transferred_to, record.transferred_to);
    assert_eq!(stored.packet_loss_percent, Some(0.5));

    let page = PageRequest {
        page: 1,
        page_size: 200,
    };
    let (calls, total) = storage.list_calls(&page).await.unwrap();
    assert!(total >= 1);
    assert!(calls.windows(2).all(|c| c[0].started_at >= c[1].started_at));
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn calls_cut_by_a_crash_are_closed_on_restart() {
    let storage = storage().await;
    let (node, other_node) = (unique("node"), unique("node"));
    let (cut, elsewhere) = (call(&node), call(&other_node));
    storage.save_call(&cut).await.unwrap();
    storage.save_call(&elsewhere).await.unwrap();

    assert_eq!(storage.close_interrupted_calls(&node).await.unwrap(), 1);
    assert_eq!(storage.close_interrupted_calls(&node).await.unwrap(), 0);
    assert!(storage.get_call(cut.id).await.unwrap().ended_at.is_some());
    // Calls of the other instances are still running.
    let elsewhere = storage.get_call(elsewhere.id).await.unwrap();
    assert!(elsewhere.ended_at.is_none());
}
