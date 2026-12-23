//! Who may use the API, and which API the signalling service obeys.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use reqwest::{Method, StatusCode};

use support::{token, Api};
use voip_api::auth::Role;
use voip_testkit::Platform;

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
