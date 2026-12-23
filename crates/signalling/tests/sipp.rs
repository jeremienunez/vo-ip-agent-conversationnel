//! Interoperability with SIPp, a SIP implementation independent from ours.
//!
//! The scenarios are in `tests/integration/sipp`. The `sipp` program is needed
//! (package `sip-tester` on Debian and Ubuntu).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::{Child, Command};
use voip_testkit::{Platform, DOMAIN};

const TIMEOUT: Duration = Duration::from_secs(20);

/// Start a scenario played once by `user`, from a fixed local port. `peer` is
/// the subscriber to call, if any.
fn sipp(
    server: std::net::SocketAddr,
    scenario: &str,
    user: &str,
    port: u16,
    peer: Option<&str>,
) -> Child {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/integration/sipp");
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let credentials = directory.join(format!("{scenario}-{user}-{port}.csv"));
    let line = format!(
        "SEQUENTIAL\n{user};[authentication username={user} password={user}-pw];{DOMAIN};\n"
    );
    std::fs::write(&credentials, line).unwrap();
    let request_uri = peer.map_or(DOMAIN.to_string(), |peer| format!("{peer}@{DOMAIN}"));
    Command::new("sipp")
        .current_dir(&directory)
        .arg(server.to_string())
        .args([
            "-sf".as_ref(),
            root.join(format!("{scenario}.xml")).as_os_str(),
        ])
        .args(["-inf".as_ref(), credentials.as_os_str()])
        .args(["-s", peer.unwrap_or("nobody")])
        // The Digest covers the request URI, which SIPp cannot guess.
        .args(["-auth_uri", &request_uri])
        .args(["-i", "127.0.0.1", "-p", &port.to_string()])
        .args(["-min_rtp_port", &(port + 2).to_string()])
        .args(["-m", "1", "-timeout", "15s", "-timeout_error", "-nostdin"])
        .args(["-trace_err"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("sipp is not installed")
}

async fn succeed(name: &str, child: Child) {
    let output = tokio::time::timeout(TIMEOUT, child.wait_with_output())
        .await
        .unwrap_or_else(|_| panic!("{name} did not end"))
        .unwrap();
    assert!(
        output.status.success(),
        "{name}: {}\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs sipp"]
async fn sipp_phones_register_and_call_each_other() {
    let platform = Platform::start().await;
    let server = platform.sip_addr;
    let (alice, bob) = (voip_testkit::free_port(), voip_testkit::free_port());

    succeed("options", sipp(server, "options", "alice", alice, None)).await;
    succeed(
        "register alice",
        sipp(server, "register", "alice", alice, None),
    )
    .await;
    succeed("register bob", sipp(server, "register", "bob", bob, None)).await;

    let callee = sipp(server, "callee", "bob", bob, None);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let caller = sipp(server, "caller", "alice", alice, Some("bob"));
    tokio::join!(succeed("caller", caller), succeed("callee", callee));

    platform
        .wait_for_metric("voip_calls_total{outcome=\"completed\"} 1")
        .await;
    platform.wait_for_metric("voip_calls_active_total 0").await;
}
