//! Many clients at once. In production, two operators may do the same thing at
//! the same time.

use std::sync::Arc;

use reqwest::{Method, StatusCode};
use serde_json::{json, Value};
use tokio::task::JoinSet;

use crate::support::{database, token, Api};
use voip_api::auth::Role;

const CROWD: usize = 40;

/// Send requests at once, and return what they created or deleted. The others
/// must be refused with this status.
async fn at_once(
    api: &Arc<Api>,
    requests: impl IntoIterator<Item = (Method, String, Option<Value>)>,
    refusal: StatusCode,
) -> Vec<Value> {
    let mut answers = JoinSet::new();
    for (method, path, body) in requests {
        let api = Arc::clone(api);
        answers.spawn(async move {
            let admin = token("root", Role::Admin);
            api.send(method, &path, Some(&admin), body).await
        });
    }
    let mut done = Vec::new();
    for (status, answer) in answers.join_all().await {
        if status.is_success() {
            done.push(answer);
        } else {
            assert_eq!(status, refusal, "{answer}");
        }
    }
    done
}

fn id(created: &Value) -> &str {
    created["id"].as_str().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TEST_DATABASE_URL"]
async fn an_address_and_a_phone_belong_to_one_user() {
    let (_, storage) = database().await;
    let api = Arc::new(Api::start("http://127.0.0.1:9", Some(storage)).await);
    let name = uuid::Uuid::new_v4().simple().to_string();

    let users = (0..CROWD).map(|number| {
        // The case does not make another address.
        let name = match number % 2 {
            0 => name.clone(),
            _ => name.to_uppercase(),
        };
        let user = json!({ "email": format!("{name}@example.test") });
        (Method::POST, "/api/v1/users".to_string(), Some(user))
    });
    let users = at_once(&api, users, StatusCode::CONFLICT).await;
    assert_eq!(users.len(), 1, "{users:?}");
    let user = format!("/api/v1/users/{}", id(&users[0]));

    let phone = json!({ "username": name, "password": "a long password" });
    let phones = vec![(Method::POST, format!("{user}/devices"), Some(phone)); CROWD];
    let phones = at_once(&api, phones, StatusCode::CONFLICT).await;
    assert_eq!(phones.len(), 1, "{phones:?}");

    let deletions = vec![(Method::DELETE, user, None); CROWD];
    let deletions = at_once(&api, deletions, StatusCode::NOT_FOUND).await;
    assert_eq!(deletions.len(), 1);
}

/// Someone gives phones to a user whom someone else deletes.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TEST_DATABASE_URL"]
async fn no_phone_survives_its_user() {
    let (_, storage) = database().await;
    let api = Arc::new(Api::start("http://127.0.0.1:9", Some(storage)).await);
    let admin = token("root", Role::Admin);
    for _ in 0..10 {
        let name = uuid::Uuid::new_v4().simple().to_string();
        let user = json!({ "email": format!("{name}@example.test") });
        let (status, user) = api.post("/api/v1/users", &admin, user).await;
        assert_eq!(status, StatusCode::CREATED, "{user}");
        let user = format!("/api/v1/users/{}", id(&user));
        let phones = (0..CROWD).map(|number| {
            let username = format!("{name}{number}");
            let phone = json!({ "username": username, "password": "a long password" });
            (Method::POST, format!("{user}/devices"), Some(phone))
        });
        let ((status, answer), created) = tokio::join!(
            api.delete(&user, &admin),
            at_once(&api, phones, StatusCode::NOT_FOUND),
        );
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        for phone in created {
            let phone = format!("/api/v1/devices/{}", id(&phone));
            let (status, answer) = api.delete(&phone, &admin).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
        }
    }
}
