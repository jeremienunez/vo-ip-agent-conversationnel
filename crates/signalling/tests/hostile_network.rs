//! A running service receives damaged messages from strangers, from a
//! subscriber and from the phone that they call. It must go on, forget them
//! all, and still carry the calls of the others.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use tokio::io::AsyncWriteExt;
use tokio::net::{TcpStream, UdpSocket};
use uuid::Uuid;

use voip_testkit::damage::{
    assert_no_panic, campaign_duration, campaign_seed, count_panics, Damage,
};
use voip_testkit::raw::{authorization, proof, RawPhone};
use voip_testkit::{assert_they_talk, Platform, Protocol, DOMAIN};

/// A datagram cannot be longer.
const LONGEST: usize = 65_000;
const SDP: &str = "v=0\r\no=- 1 2 IN IP4 @IP@\r\ns=-\r\nc=IN IP4 @IP@\r\nt=0 0\r\n\
    m=audio 4000 RTP/AVP 0 8 96 101\r\na=rtpmap:96 opus/48000/2\r\na=fmtp:96 useinbandfec=1\r\n\
    a=rtpmap:101 telephone-event/8000\r\na=rtcp:4001\r\na=sendrecv\r\n";

/// Fill what must stay valid for a message to go far, once it is damaged.
/// Nothing is sent to an address that comes from the damage.
fn fill(message: &[u8], values: &[(&str, &str)]) -> Vec<u8> {
    let mut filled = Vec::with_capacity(message.len());
    let mut rest = message;
    while let Some(at) = rest.iter().position(|byte| *byte == b'@') {
        filled.extend(&rest[..at]);
        rest = &rest[at..];
        let known = values
            .iter()
            .find(|(name, _)| rest.starts_with(name.as_bytes()));
        let (name, value) = known.unwrap_or(&("@", "@"));
        filled.extend(value.bytes());
        rest = &rest[name.len()..];
    }
    filled.extend(rest);
    filled.truncate(LONGEST);
    filled
}

fn request(method: &str, target: &str, headers: &str, body: &str) -> Vec<u8> {
    let length = body.len();
    format!(
        "{method} {target} SIP/2.0\r\nAuthorization: @PROOF@\r\n\
         Via: SIP/2.0/UDP @ME@;branch=z9hG4bK@NEW@;rport\r\nMax-Forwards: 70\r\n\
         Contact: <sip:mallory@@ME@>\r\nContent-Type: application/sdp\r\n{headers}\
         Content-Length: {length}\r\n\r\n{body}"
    )
    .into_bytes()
}

/// Value of a header in a message of the service.
fn header<'a>(message: &'a str, name: &str) -> &'a str {
    let mut lines = message.lines();
    let value = lines.find_map(|line| line.strip_prefix(name)?.strip_prefix(": "));
    value.unwrap_or_else(|| panic!("no {name} in {message}"))
}

/// Strangers send anything, on every protocol.
async fn strangers(server: SocketAddr, tcp: SocketAddr, tls: SocketAddr, end: Instant) {
    let mut damage = Damage::with_seed(campaign_seed());
    let to_trudy = format!("sip:trudy@{DOMAIN}");
    let parties = format!(
        "From: <sip:alice@{DOMAIN}>;tag=1\r\nTo: <{to_trudy}>\r\nCall-ID: @NEW@\r\nCSeq: 1 "
    );
    let valid = ["INVITE", "REGISTER", "OPTIONS", "BYE", "ACK", "CANCEL"].map(|method| {
        let headers = format!("{parties}{method}\r\n");
        request(method, &to_trudy, &headers, SDP)
    });
    let phone = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let me = phone.local_addr().unwrap().to_string();
    while Instant::now() < end {
        let mut stream = TcpStream::connect(tcp).await.unwrap();
        let mut secure = TcpStream::connect(tls).await.unwrap();
        for _ in 0..20 {
            let new = Uuid::new_v4().to_string();
            let values = [("@IP@", "127.0.0.1"), ("@ME@", &me), ("@NEW@", &new)];
            let message = fill(&damage.copy_of(&valid), &values);
            phone.send_to(&message, server).await.unwrap();
            // The service hangs up on whoever does not make sense.
            let _ = stream.write_all(&message).await;
            let _ = secure.write_all(&message).await;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// A subscriber calls Trudy with damaged messages, then damages the calls that
/// Trudy accepts.
async fn mallory(server: SocketAddr, end: Instant) -> u32 {
    let mut damage = Damage::with_seed(campaign_seed() + 1);
    let phone = RawPhone::new(server, "mallory").await;
    let me = phone.address().to_string();
    let to_trudy = format!("sip:trudy@{DOMAIN}");
    let headers = format!(
        "From: <sip:mallory@{DOMAIN}>;tag=@NEW@\r\nTo: <{to_trudy}>\r\nCall-ID: @NEW@\r\n\
         CSeq: 1 INVITE\r\n"
    );
    let audio = [[&[0x80, 0, 0, 1][..], &[7; 168]].concat()];
    let (mut challenge, mut count, mut accepted) = (String::new(), 0, 0);
    let mut only_description = false;
    let too_late = end + Duration::from_secs(60);
    let mut authorize = async |method: &str| {
        if count % 1000 == 0 {
            let answer = phone.register(None).await;
            if answer.contains("nonce=") {
                (challenge, count) = (answer, 0);
            }
        }
        count += 1;
        let count = format!("{count:08x}");
        let target = (method, to_trudy.clone());
        proof("mallory", "mallory-pw", &challenge, &count, target)
    };
    // A slow machine is given the time to accept some.
    while Instant::now() < end || (accepted < 3 && Instant::now() < too_late) {
        let new = Uuid::new_v4().to_string();
        let proof = authorize("INVITE").await;
        let values = [
            ("@PROOF@", proof.as_str()),
            ("@IP@", "127.0.0.1"),
            ("@ME@", &me),
            ("@NEW@", &new),
        ];
        // Half of the time, only the description is damaged.
        only_description = !only_description;
        let message = if only_description {
            let sdp = damage.copy_of(&[SDP.as_bytes().to_vec()]);
            request(
                "INVITE",
                &to_trudy,
                &headers,
                &String::from_utf8_lossy(&sdp),
            )
        } else {
            damage.copy_of(&[request("INVITE", &to_trudy, &headers, SDP)])
        };
        phone.send(fill(&message, &values)).await;

        while let Some(received) = phone.receive_within(Duration::from_millis(3)).await {
            if !received.starts_with("SIP/2.0 200") {
                if !received.starts_with("SIP/2.0 ") && !received.starts_with("ACK ") {
                    phone.send(answer(&received, "200 OK", "")).await;
                }
                continue;
            }
            if !header(&received, "CSeq").ends_with("INVITE") {
                continue;
            }
            accepted += 1;
            let (from, to) = (header(&received, "From"), header(&received, "To"));
            let call_id = header(&received, "Call-ID");
            let parties = format!("From: {from}\r\nTo: {to}\r\nCall-ID: {call_id}\r\n");
            let contact = header(&received, "Contact");
            let target = contact.trim_start_matches('<').split('>').next().unwrap();
            let in_dialog = |method: &str, number: u32| {
                let refer = format!("Refer-To: <sip:alice@{DOMAIN}?Replaces=a%3Bto-tag%3Db>\r\n");
                let headers = format!("{parties}CSeq: {number} {method}\r\n{refer}");
                request(method, target, &headers, SDP)
            };
            phone.send(fill(&in_dialog("ACK", 1), &values)).await;
            for (number, method) in (2..).zip(["INVITE", "UPDATE", "INFO", "REFER", "BYE"]) {
                let new = Uuid::new_v4().to_string();
                let message = damage.copy_of(&[in_dialog(method, number)]);
                let values = [("@IP@", "127.0.0.1"), ("@ME@", &me), ("@NEW@", &new)];
                phone.send(fill(&message, &values)).await;
            }
            if let Some(port) = audio_port(&received) {
                let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
                for _ in 0..20 {
                    let mut packet = damage.copy_of(&audio);
                    packet.truncate(LONGEST);
                    for port in [port, port + 1] {
                        let _ = socket.send_to(&packet, ("127.0.0.1", port)).await;
                    }
                }
            }
        }
    }
    accepted
}

fn audio_port(message: &str) -> Option<u16> {
    let line = message.split("m=audio ").nth(1)?;
    line.split(' ').next()?.parse().ok()
}

/// Answer of a phone to a request of the service.
fn answer(request: &str, status: &str, body: &str) -> Vec<u8> {
    let copied: String = ["Via", "From", "To", "Call-ID", "CSeq"]
        .iter()
        .map(|name| {
            let tag = if *name == "To" && !header(request, name).contains("tag=") {
                ";tag=trudy"
            } else {
                ""
            };
            format!("{name}: {}{tag}\r\n", header(request, name))
        })
        .collect();
    let length = body.len();
    format!(
        "SIP/2.0 {status}\r\n{copied}Contact: <sip:trudy@@ME@>\r\n\
         Content-Type: application/sdp\r\nContent-Length: {length}\r\n\r\n{body}"
    )
    .into_bytes()
}

/// A phone that answers the calls with damaged messages, then with valid ones,
/// until it is unplugged.
async fn trudy(phone: RawPhone) {
    let mut damage = Damage::with_seed(campaign_seed() + 2);
    let me = phone.address().to_string();
    let values = [("@IP@", "127.0.0.1"), ("@ME@", me.as_str())];
    loop {
        let Some(received) = phone.receive().await else {
            continue;
        };
        if received.starts_with("SIP/2.0 ") || received.starts_with("ACK ") {
            continue;
        }
        if received.starts_with("INVITE ") {
            let answers = ["180 Ringing", "183 Session Progress", "200 OK", "486 Busy"]
                .map(|status| answer(&received, status, SDP));
            for _ in 0..3 {
                phone.send(fill(&damage.copy_of(&answers), &values)).await;
            }
        }
        phone
            .send(fill(&answer(&received, "200 OK", SDP), &values))
            .await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_service_survives_damaged_messages() {
    count_panics();
    let platform = Platform::start_with(&[
        (
            "SIP_ACCOUNTS",
            "alice:alice-pw,bob:bob-pw,mallory:mallory-pw,trudy:trudy-pw",
        ),
        ("SIP_RING_TIMEOUT_SECS", "1"),
        ("SIP_MAX_CALL_SECS", "2"),
        ("SIP_AUTH_MAX_FAILURES", "1000000"),
    ])
    .await;
    let trudys = RawPhone::new(platform.sip_addr, "trudy").await;
    let challenge = trudys.register(None).await;
    let proof = authorization("trudy", "trudy-pw", &challenge, "00000001");
    let registered = trudys.register(Some(&proof)).await;
    assert!(registered.starts_with("SIP/2.0 200"), "{registered}");

    let end = Instant::now() + campaign_duration();
    let [tcp, tls] = [Protocol::Tcp, Protocol::Tls].map(|p| platform.service.sip_addr(p));
    let strangers = tokio::spawn(strangers(platform.sip_addr, tcp, tls, end));
    let trudy = tokio::spawn(trudy(trudys));
    let accepted = tokio::spawn(mallory(platform.sip_addr, end)).await.unwrap();
    strangers.await.unwrap();
    trudy.abort();
    assert!(accepted > 0, "no damaged call was accepted");
    assert_no_panic();

    platform.wait_for_silence().await;
    let alice = platform.registered("alice").await;
    let mut bob = platform.registered("bob").await;
    let (alice_call, bob_call) = platform.conversation(&alice, &mut bob).await;
    assert_they_talk(&alice_call, &bob_call).await;
    println!("{accepted} damaged calls accepted");
}
