//! The REST API in front of a real signalling service and real softphones.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::{Duration, Instant};

use reqwest::{Client, Method, StatusCode};
use serde_json::{json, Value};
use voip_testkit::{PhoneSettings, Platform, DOMAIN};

use voip_api::auth::{JwtKeys, Role};
use voip_api::config::ApiConfig;
use voip_api::{serve, AppState};
use voip_common::{Env, Metrics, Storage};

const SECRET: &str = "test-secret-0123456789-0123456789";

struct Api {
    base: String,
    http: Client,
}

impl Api {
    async fn start(signalling: &str, storage: Option<Storage>) -> Self {
        Self::start_with(signalling, storage, &[]).await
    }

    /// Start with extra environment variables.
    async fn start_with(
        signalling: &str,
        storage: Option<Storage>,
        extra: &[(&str, &str)],
    ) -> Self {
        let mut vars = vec![
            ("JWT_SECRET", SECRET),
            ("SIGNALLING_GRPC_URL", signalling),
            ("SIP_DOMAIN", DOMAIN),
        ];
        vars.extend(extra);
        let env = Env::from_pairs(vars);
        let config = ApiConfig::from_env(&env).unwrap();
        let state = AppState::new(&config, storage, &Metrics::new()).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(serve(listener, state, std::future::pending()));
        // The address is local: never go through the proxy of the machine.
        let http = Client::builder().no_proxy().build().unwrap();
        Self { base, http }
    }

    async fn for_platform(platform: &Platform, storage: Option<Storage>) -> Self {
        Self::start(&format!("http://{}", platform.service.grpc_addr()), storage).await
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut request = self.http.request(method, format!("{}{path}", self.base));
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.unwrap();
        let status = response.status();
        let text = response.text().await.unwrap();
        (
            status,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    async fn get(&self, path: &str, token: &str) -> (StatusCode, Value) {
        self.send(Method::GET, path, Some(token), None).await
    }

    async fn post(&self, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
        self.send(Method::POST, path, Some(token), Some(body)).await
    }

    async fn delete(&self, path: &str, token: &str) -> (StatusCode, Value) {
        self.send(Method::DELETE, path, Some(token), None).await
    }
}

fn token(subject: &str, role: Role) -> String {
    JwtKeys::new(SECRET)
        .unwrap()
        .issue(subject, role, 60)
        .unwrap()
}

/// Poll a call until it reaches `state`.
async fn wait_for_state(api: &Api, id: &str, token: &str, state: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (status, call) = api.get(&format!("/api/v1/calls/{id}"), token).await;
        if status == StatusCode::OK && call["state"] == state {
            return call;
        }
        assert!(
            Instant::now() < deadline,
            "expected {state}, last: {status} {call}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_is_required_everywhere_but_on_the_probes() {
    // Nothing listens on this port: the API must answer nonetheless.
    let api = Api::start("http://127.0.0.1:9", None).await;
    let (status, health) = api.send(Method::GET, "/health", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(health["status"], "degraded");
    assert_eq!(health["checks"]["signalling"], "unhealthy");
    assert_eq!(health["checks"]["postgres"], "disabled");

    let id = "/api/v1/calls/00000000-0000-0000-0000-000000000000";
    let transfer = "/api/v1/calls/00000000-0000-0000-0000-000000000000/transfer";
    for (method, path) in [
        (Method::GET, "/api/v1/stats"),
        (Method::GET, "/api/v1/calls"),
        (Method::POST, "/api/v1/calls"),
        (Method::GET, id),
        (Method::DELETE, id),
        (Method::POST, transfer),
        (Method::GET, "/api/v1/history"),
        (Method::GET, "/api/v1/registrations"),
        (Method::GET, "/api/v1/users"),
        (Method::POST, "/api/v1/users"),
    ] {
        for token in [None, Some("not-a-token")] {
            let (status, body) = api.send(method.clone(), path, token, None).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}: {body}");
            assert_eq!(body["error"]["code"], "AUTH_FAILED");
        }
    }

    let agent = token("alice", Role::Agent);
    for path in ["/api/v1/history", "/api/v1/registrations", "/api/v1/users"] {
        assert_eq!(
            api.get(path, &agent).await.0,
            StatusCode::FORBIDDEN,
            "{path}"
        );
    }

    let admin = token("root", Role::Admin);
    let (status, body) = api.get("/api/v1/users", &admin).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    let (status, body) = api.get("/api/v1/stats", &admin).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert_eq!(api.get("/nope", &admin).await.0, StatusCode::NOT_FOUND);

    let (_, metrics) = api.send(Method::GET, "/metrics", None, None).await;
    let metrics = metrics.as_str().unwrap();
    let line = r#"voip_api_requests_total{method="GET",route="/api/v1/calls/:id",status="401"} 2"#;
    assert!(metrics.contains(line), "{metrics}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_signalling_service_only_obeys_who_knows_the_secret() {
    const RIGHT: &str = "service-secret-0123456789-0123456789";
    const WRONG: &str = "service-secret-0123456789-012345678X";
    const VARIABLE: &str = "INTERNAL_GRPC_TOKEN";

    let platform = Platform::start_with(&[(VARIABLE, RIGHT)]).await;
    let signalling = format!("http://{}", platform.service.grpc_addr());
    let admin = token("root", Role::Admin);

    let api = Api::start_with(&signalling, None, &[(VARIABLE, RIGHT)]).await;
    let (status, body) = api.get("/api/v1/stats", &admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The token of the client is valid: it must not be told to log in again.
    let without = Api::start(&signalling, None).await;
    let with_another = Api::start_with(&signalling, None, &[(VARIABLE, WRONG)]).await;
    for api in [without, with_another] {
        let (status, body) = api.get("/api/v1/stats", &admin).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
        assert_eq!(body["error"]["code"], "SIGNALLING_UNAVAILABLE");
    }
}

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

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TEST_DATABASE_URL"]
async fn a_new_subscriber_calls_and_the_call_is_journaled() {
    let url = std::env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL is not set");
    let storage = Storage::connect(&url).await.unwrap();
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
