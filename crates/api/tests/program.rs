//! The program itself: settings, access tokens, orderly stop.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::process::Output;

use voip_api::auth::JwtKeys;
use voip_testkit::{free_address, isolated, Program};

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
    let program = Program::start(PROGRAM, &variables, address).await;
    let info = program.get("/info").await;
    assert!(info.contains(voip_common::VERSION), "{info}");
    assert!(program.stop().await.success());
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
