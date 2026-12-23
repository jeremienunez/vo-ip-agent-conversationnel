//! Hostile clients: requests that are not finished, not valid, or written to
//! make the API do something else.

use std::time::{Duration, Instant};

use reqwest::{Method, StatusCode};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::support::{database, token, Api};
use voip_api::auth::Role;
use voip_testkit::damage::{
    assert_no_panic, campaign_duration, campaign_seed, count_panics, Damage,
};
use voip_testkit::Platform;

/// An API whose signalling service does not answer.
async fn alone() -> Api {
    let quick = [("API_REQUEST_TIMEOUT_SECS", "1")];
    Api::start_with("http://127.0.0.1:9", None, &quick).await
}

/// Texts that would mean something to a careless program.
const INJECTIONS: [&str; 14] = [
    "",
    " ",
    "bob@evil.example",
    "bob;transport=tcp",
    "bob?Replaces=1",
    "<sip:bob@evil.example>",
    "bob>\r\nX-Injected: yes",
    "bob\r\n\r\nINVITE sip:carol@pbx.test SIP/2.0",
    "bob\0",
    "%62ob",
    "../../users",
    "bob'; DROP TABLE users; --",
    "' OR '1'='1",
    "\u{202e}bob",
];

/// Every method would add its own series to the metrics, until the memory is
/// full.
#[tokio::test(flavor = "multi_thread")]
async fn invented_methods_are_not_remembered() {
    let api = alone().await;
    for number in 0..20 {
        let invented = Method::from_bytes(format!("INVENTED{number}").as_bytes()).unwrap();
        for path in ["/health", "/nowhere"] {
            api.send(invented.clone(), path, None, None).await;
        }
    }
    let (_, metrics) = api.send(Method::GET, "/metrics", None, None).await;
    let metrics = metrics.as_str().unwrap();
    assert!(!metrics.contains("INVENTED"), "{metrics}");
}

/// Whoever starts requests and never ends them would take every connection.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_does_not_end_is_abandoned() {
    let api = alone().await;
    let token = token("root", Role::Admin);
    let head = "POST /api/v1/calls HTTP/1.1\r\nHost: api\r\nContent-Type: application/json\r\n";
    let body = format!("{head}Authorization: Bearer {token}\r\nContent-Length: 50\r\n\r\n{{");
    let address = api.address;
    let abandoned = ["", "GET /health HT", head, &body].map(|start| async move {
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream.write_all(start.as_bytes()).await.unwrap();
        let mut answer = Vec::new();
        let end = timeout(Duration::from_secs(5), stream.read_to_end(&mut answer)).await;
        assert!(end.is_ok(), "{start:?}");
    });
    let [silent, line, headers, body] = abandoned;
    tokio::join!(silent, line, headers, body);
}

#[tokio::test(flavor = "multi_thread")]
async fn names_are_only_names() {
    let platform = Platform::start().await;
    let api = Api::for_platform(&platform, None).await;
    let _alice = platform.registered("alice").await;
    let _bob = platform.registered("bob").await;
    let admin = token("root", Role::Admin);
    let long = "b".repeat(60_000);
    for name in INJECTIONS.into_iter().chain([long.as_str()]) {
        for body in [
            json!({ "from": "alice", "to": name }),
            json!({ "from": name, "to": "alice" }),
        ] {
            let (status, answer) = api.post("/api/v1/calls", &admin, body).await;
            assert!(status.is_client_error(), "{name:?}: {status} {answer}");
        }
        // The name of an agent comes from their token, which we signed.
        let agent = token(name, Role::Agent);
        let (status, calls) = api.get("/api/v1/calls", &agent).await;
        let refused = status.is_client_error();
        assert!(refused || calls["items"] == json!([]), "{status} {calls}");
    }
    let (_, stats) = api.get("/api/v1/stats", &admin).await;
    assert_eq!(stats["active_calls"], 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn excessive_requests_are_refused() {
    let api = alone().await;
    let admin = token("root", Role::Admin);
    let calls = "/api/v1/calls";
    let huge = json!({ "from": "alice", "to": "b".repeat(100_000) });
    let (status, _) = api.post(calls, &admin, huge).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);

    let deep = format!("{}{}", "[".repeat(20_000), "]".repeat(20_000));
    let request = format!(
        "POST {calls} HTTP/1.1\r\nHost: api\r\nContent-Type: application/json\r\n\
         Authorization: Bearer {admin}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{deep}",
        deep.len()
    );
    let answer = exchange(&api, request.as_bytes(), Duration::from_secs(5)).await;
    assert!(answer.starts_with("HTTP/1.1 4"), "{answer}");

    let last = format!("{calls}?page={}&page_size=200", u32::MAX);
    let (status, _) = api.get(&last, &admin).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
}

/// Send bytes, and read until the API hangs up or `patience` ends.
async fn exchange(api: &Api, request: &[u8], patience: Duration) -> String {
    let mut stream = TcpStream::connect(api.address).await.unwrap();
    // The API may refuse, and close, before it has everything.
    let _ = stream.write_all(request).await;
    let mut answer = Vec::new();
    let _ = timeout(patience, stream.read_to_end(&mut answer)).await;
    String::from_utf8_lossy(&answer).into_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn damaged_requests_are_refused() {
    count_panics();
    let platform = Platform::start().await;
    let api = Api::for_platform(&platform, None).await;
    let admin = token("root", Role::Admin);
    let id = "00000000-0000-0000-0000-000000000000";
    let valid = [
        (
            "POST",
            "/api/v1/calls".to_string(),
            r#"{"from":"alice","to":"bob"}"#,
        ),
        (
            "POST",
            format!("/api/v1/calls/{id}/transfer"),
            r#"{"to":"bob","by":"alice"}"#,
        ),
        ("DELETE", format!("/api/v1/calls/{id}"), ""),
        ("GET", "/api/v1/calls?page=2&page_size=50".to_string(), ""),
    ]
    .map(|(method, path, body)| {
        let length = body.len();
        format!(
            "{method} {path} HTTP/1.1\r\nHost: api\r\nAuthorization: Bearer {admin}\r\n\
             Content-Type: application/json\r\nConnection: close\r\n\
             Content-Length: {length}\r\n\r\n{body}"
        )
        .into_bytes()
    });
    let mut damage = Damage::with_seed(campaign_seed());
    let end = Instant::now() + campaign_duration();
    while Instant::now() < end {
        let request = damage.copy_of(&valid);
        let answer = exchange(&api, &request, Duration::from_millis(50)).await;
        // Nothing, when it was not even HTTP.
        let failed = answer.starts_with("HTTP/1.1 5");
        assert!(!failed, "{:?}\n{answer}", String::from_utf8_lossy(&request));
    }
    assert_no_panic();
    assert_eq!(api.get("/api/v1/stats", &admin).await.0, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TEST_DATABASE_URL"]
async fn the_database_only_receives_values() {
    let (_, storage) = database().await;
    let api = Api::start("http://127.0.0.1:9", Some(storage)).await;
    let admin = token("root", Role::Admin);
    let long = "b".repeat(60_000);
    let texts: Vec<&str> = INJECTIONS.into_iter().chain([long.as_str()]).collect();

    let user = async |email: String, name: &str| {
        let user = json!({ "email": email, "display_name": name });
        api.post("/api/v1/users", &admin, user).await
    };
    let unique = uuid::Uuid::new_v4().simple().to_string();
    let (status, owner) = user(format!("{unique}@example.test"), "Owner").await;
    assert_eq!(status, StatusCode::CREATED, "{owner}");
    let owner = format!("/api/v1/users/{}", owner["id"].as_str().unwrap());
    let devices = format!("{owner}/devices");

    for text in texts {
        // Either refused, or kept exactly as it was written.
        let (status, created) = user(format!("{}@example.test", uuid::Uuid::new_v4()), text).await;
        if status == StatusCode::CREATED {
            assert_eq!(created["display_name"], text);
            let path = format!("/api/v1/users/{}", created["id"].as_str().unwrap());
            assert_eq!(api.delete(&path, &admin).await.0, StatusCode::NO_CONTENT);
        } else {
            assert!(status.is_client_error(), "{text:?}: {status} {created}");
        }
        for (path, body) in [
            (
                "/api/v1/users",
                json!({ "email": format!("{text}@example.test") }),
            ),
            (
                &devices,
                json!({ "username": text, "password": "a long password" }),
            ),
            (
                &devices,
                json!({ "username": format!("{unique}x"), "password": text }),
            ),
        ] {
            let (status, answer) = api.post(path, &admin, body).await;
            let refused = status.is_client_error();
            assert!(
                refused || status == StatusCode::CREATED,
                "{text:?}: {status} {answer}"
            );
            if path == "/api/v1/users" && !refused {
                let created = format!("{path}/{}", answer["id"].as_str().unwrap());
                api.delete(&created, &admin).await;
            } else if let Value::String(device) = &answer["id"] {
                api.delete(&format!("/api/v1/devices/{device}"), &admin)
                    .await;
            }
        }
    }
    assert_eq!(api.get(&owner, &admin).await.0, StatusCode::OK);
    assert_eq!(api.delete(&owner, &admin).await.0, StatusCode::NO_CONTENT);
}
