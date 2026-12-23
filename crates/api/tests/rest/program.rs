//! The program itself: settings, access tokens, logs, orderly stop.

use std::process::Output;

use voip_api::auth::JwtKeys;
use voip_testkit::{free_address, isolated, Platform, Program};

const PROGRAM: &str = env!("CARGO_BIN_EXE_voip-api");
const SECRET: &str = "test-secret-0123456789-0123456789";

async fn run(arguments: &[&str], secret: &str) -> Output {
    isolated(PROGRAM)
        .args(arguments)
        .env("JWT_SECRET", secret)
        .output()
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn it_answers_until_it_is_asked_to_stop() {
    let address = free_address().await;
    let variables = [
        ("API_BIND_ADDR", &*address.to_string()),
        ("JWT_SECRET", SECRET),
        ("LOG_LEVEL", "warn"),
    ];
    let mut program = Program::start(PROGRAM, &variables, address).await;
    let info = program.get("/info").await;
    assert!(info.contains(voip_common::VERSION), "{info}");
    assert!(program.stop().await.success());
}

/// See the test of the same name of the signalling service.
#[tokio::test(flavor = "multi_thread")]
async fn the_logs_contain_no_secret() {
    const INTERNAL: &str = "service-secret-0123456789-0123456789";
    let platform = Platform::start_with(&[("INTERNAL_GRPC_TOKEN", INTERNAL)]).await;
    let signalling = format!("http://{}", platform.service.grpc_addr());
    let address = free_address().await;
    let variables = [
        ("API_BIND_ADDR", &*address.to_string()),
        ("JWT_SECRET", SECRET),
        ("SIGNALLING_GRPC_URL", &signalling),
        ("INTERNAL_GRPC_TOKEN", INTERNAL),
        ("LOG_LEVEL", "trace"),
    ];
    let program = Program::start_with_logs(PROGRAM, &variables, address).await;
    let output = run(&["token", "root", "admin"], SECRET).await;
    let token = String::from_utf8(output.stdout).unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let url = format!("http://{address}/api/v1/stats");
    let answer = client.get(url).bearer_auth(token.trim()).send().await;
    assert_eq!(answer.unwrap().status(), reqwest::StatusCode::OK);

    let said = program.stop_and_read_logs().await;
    assert!(said.contains("REST API ready"), "{said}");
    let (_, signature) = token.trim().rsplit_once('.').unwrap();
    for secret in [SECRET, INTERNAL, signature] {
        let line = said.lines().find(|line| line.contains(secret));
        assert!(line.is_none(), "{secret}: {line:?}");
    }
}

#[tokio::test]
async fn it_issues_access_tokens() {
    let output = run(&["token", "alice", "agent", "60"], SECRET).await;
    assert!(output.status.success());
    let token = String::from_utf8(output.stdout).unwrap();
    let claims = JwtKeys::new(SECRET).unwrap().verify(token.trim()).unwrap();
    assert_eq!(claims.sub, "alice");

    for mistake in [&["token", "alice", "king"][..], &["tokens"]] {
        assert!(!run(mistake, SECRET).await.status.success(), "{mistake:?}");
    }
    let output = run(&["token", "alice"], "short").await;
    let explanation = String::from_utf8_lossy(&output.stderr);
    assert!(explanation.contains("JWT_SECRET"), "{explanation}");
}
