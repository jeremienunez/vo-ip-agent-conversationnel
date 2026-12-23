//! The API in front of a signalling service, and a client to talk to it.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use reqwest::{Client, Method, StatusCode};
use serde_json::Value;
use voip_testkit::{Platform, DOMAIN};

use voip_api::auth::{JwtKeys, Role};
use voip_api::config::ApiConfig;
use voip_api::{serve, AppState};
use voip_common::{Env, Metrics, Storage};

const SECRET: &str = "test-secret-0123456789-0123456789";

pub struct Api {
    pub address: SocketAddr,
    http: Client,
}

impl Api {
    pub async fn start(signalling: &str, storage: Option<Storage>) -> Self {
        Self::start_with(signalling, storage, &[]).await
    }

    /// Start with extra environment variables.
    pub async fn start_with(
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
        let state = AppState::new(&config, storage, &Metrics::new().unwrap()).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(serve(listener, state, std::future::pending()));
        // The address is local: never go through the proxy of the machine.
        let http = Client::builder().no_proxy().build().unwrap();
        Self { address, http }
    }

    pub async fn for_platform(platform: &Platform, storage: Option<Storage>) -> Self {
        Self::start(&format!("http://{}", platform.service.grpc_addr()), storage).await
    }

    pub async fn send(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let url = format!("http://{}{path}", self.address);
        let mut request = self.http.request(method, url);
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

    pub async fn get(&self, path: &str, token: &str) -> (StatusCode, Value) {
        self.send(Method::GET, path, Some(token), None).await
    }

    pub async fn post(&self, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
        self.send(Method::POST, path, Some(token), Some(body)).await
    }

    pub async fn delete(&self, path: &str, token: &str) -> (StatusCode, Value) {
        self.send(Method::DELETE, path, Some(token), None).await
    }
}

pub fn token(subject: &str, role: Role) -> String {
    JwtKeys::new(SECRET)
        .unwrap()
        .issue(subject, role, 60)
        .unwrap()
}

/// A database for the test, and its address.
pub async fn database() -> (String, Storage) {
    let url = std::env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL is not set");
    let storage = Storage::connect(&url).await.unwrap();
    (url, storage)
}

/// Poll a call until it reaches `state`.
pub async fn wait_for_state(api: &Api, id: &str, token: &str, state: &str) -> Value {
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
