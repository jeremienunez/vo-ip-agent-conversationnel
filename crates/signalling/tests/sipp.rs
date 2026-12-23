//! Interoperability with SIPp, a SIP implementation independent from ours.
//!
//! The scenarios are in the folder `sipp`. The `sipp` program is needed
//! (package `sip-tester` on Debian and Ubuntu).

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::{Child, Command};
use tokio::time::{sleep, timeout};

use voip_testkit::DOMAIN;
use voip_testkit::{
    assert_clear, exchange_with_echo, free_port, Certificate, Platform, Protocol, Voice,
};

const TIMEOUT: Duration = Duration::from_secs(60);

/// A phone played by SIPp.
struct SippPhone<'a> {
    certificate: &'a Certificate,
    server: SocketAddr,
    protocol: Protocol,
    user: &'static str,
    port: u16,
}

/// How many times a scenario is played.
#[derive(Clone, Copy)]
struct Load {
    calls: u32,
    per_second: u32,
}

const ONCE: Load = Load {
    calls: 1,
    per_second: 1,
};

impl<'a> SippPhone<'a> {
    fn new(platform: &'a Platform, protocol: Protocol, user: &'static str) -> Self {
        Self {
            certificate: &platform.certificate,
            server: platform.service.sip_addr(protocol),
            protocol,
            user,
            port: free_port(),
        }
    }

    /// Start a scenario. `callee` is the subscriber to call, if any.
    fn start(&self, scenario: &str, callee: Option<&str>, load: Load) -> Child {
        let scenarios = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sipp");
        let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let (user, port) = (self.user, self.port);
        let credentials = directory.join(format!("{scenario}-{user}-{port}.csv"));
        let authentication = format!("[authentication username={user} password={user}-pw]");
        let line = format!("SEQUENTIAL\n{user};{authentication};{DOMAIN};\n");
        std::fs::write(&credentials, line).unwrap();
        let uri = callee.map_or(DOMAIN.to_string(), |callee| format!("{callee}@{DOMAIN}"));
        let transport = match self.protocol {
            Protocol::Udp => "u1",
            Protocol::Tcp => "t1",
            Protocol::Tls => "l1",
        };
        let scenario = scenarios.join(format!("{scenario}.xml"));
        Command::new("sipp")
            .current_dir(&directory)
            .arg(self.server.to_string())
            .args(["-sf".as_ref(), scenario.as_os_str()])
            .args(["-inf".as_ref(), credentials.as_os_str()])
            .args(["-t", transport])
            // Read over TLS only. SIPp has to present one: any will do.
            .args(["-tls_cert".as_ref(), self.certificate.path().as_os_str()])
            .args(["-tls_key".as_ref(), self.certificate.key().as_os_str()])
            .args(["-s", callee.unwrap_or("nobody")])
            // The Digest covers the request URI, which SIPp cannot guess.
            .args(["-auth_uri", &uri])
            .args(["-i", "127.0.0.1", "-p", &port.to_string()])
            .args(["-min_rtp_port", &(port + 2).to_string()])
            // Send back whatever is heard.
            .arg("-rtp_echo")
            .args(["-m", &load.calls.to_string()])
            .args(["-r", &load.per_second.to_string()])
            .args(["-l", &load.calls.to_string()])
            .args(["-timeout", "50s", "-timeout_error", "-nostdin"])
            .args(["-trace_err"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("sipp is not installed")
    }

    async fn play(&self, scenario: &str) {
        succeed(scenario, self.start(scenario, None, ONCE)).await;
    }
}

async fn succeed(name: &str, child: Child) {
    let output = timeout(TIMEOUT, child.wait_with_output())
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

/// Alice calls Bob, `load.calls` times.
async fn alice_calls_bob([alice, bob]: [Protocol; 2], load: Load) {
    let platform = &Platform::start().await;
    let alice = SippPhone::new(platform, alice, "alice");
    let bob = SippPhone::new(platform, bob, "bob");
    alice.play("options").await;
    alice.play("register").await;
    bob.play("register").await;

    let callee = bob.start("callee", None, load);
    sleep(Duration::from_millis(300)).await;
    let caller = alice.start("caller", Some("bob"), load);
    tokio::join!(succeed("caller", caller), succeed("callee", callee));

    let completed = format!("voip_calls_total{{outcome=\"completed\"}} {}", load.calls);
    platform.wait_for_metric(&completed).await;
    platform.wait_for_metric("voip_calls_active_total 0").await;
    platform
        .wait_for_metric("voip_media_sessions_active 0")
        .await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs sipp"]
async fn sipp_phones_call_each_other_over_udp() {
    alice_calls_bob([Protocol::Udp; 2], ONCE).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs sipp"]
async fn sipp_phones_call_each_other_over_tcp() {
    alice_calls_bob([Protocol::Tcp; 2], ONCE).await;
}

/// SIPp opens a connection per scenario, and the server never opens a TLS
/// connection to a phone: Bob, who waits for calls, uses UDP.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs sipp"]
async fn a_sipp_phone_calls_over_tls() {
    alice_calls_bob([Protocol::Tls, Protocol::Udp], ONCE).await;
}

/// SIPp sends back what it receives: the voice crosses the server twice, once
/// in each direction, with a program that is not ours at the other end.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs sipp"]
async fn a_voice_goes_to_sipp_and_comes_back() {
    let platform = Platform::start().await;
    let alice = platform.registered("alice").await;
    let bob = SippPhone::new(&platform, Protocol::Udp, "bob");
    bob.play("register").await;
    let callee = bob.start("callee", None, ONCE);
    sleep(Duration::from_millis(300)).await;

    let call = alice.call("bob").await.expect("the call was refused");
    let heard = exchange_with_echo(&call, Voice::French).await;
    assert_clear(Voice::French, &heard);
    call.hang_up().await;
    succeed("callee", callee).await;
}

/// 1000 calls, up to a hundred new ones per second.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs sipp"]
async fn many_calls_at_the_same_time() {
    let load = Load {
        calls: 1000,
        per_second: 100,
    };
    alice_calls_bob([Protocol::Udp; 2], load).await;
}
