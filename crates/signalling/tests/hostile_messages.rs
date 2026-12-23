//! No message, however damaged, stops or slows down the code that reads it.
//! In production, a single panic would cut every call.

use std::net::{IpAddr, Ipv4Addr};
use std::time::Instant;

use voip_media::negotiation::{Negotiation, Proposal};
use voip_media::rtp::{is_rtcp, set_payload_type, Header, QualityMeter};
use voip_media::sdp;
use voip_media::srtp::{KeyMaterial, Protector, Suite, Unprotector};
use voip_media::Encryption;
use voip_sip::auth::{answer_challenge, Credentials, DigestServer, Login};
use voip_sip::dialog::Dialog;
use voip_sip::message::headers;
use voip_sip::{Message, Method, NameAddr, Request, SipUri, StatusCode};
use voip_testkit::damage::read_damaged;

const PHONE: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));

const INVITE: &str = "INVITE sip:bob@pbx.test;transport=tcp?Replaces=a%40b%3Bto-tag%3Dx SIP/2.0\r\n\
    Via: SIP/2.0/UDP 192.0.2.1:5060;branch=z9hG4bK1;rport, SIP/2.0/TLS [2001:db8::1]:5061;branch=z9hG4bK2\r\n\
    v: SIP/2.0/TCP phone.example;received=192.0.2.9\r\n\
    Max-Forwards: 70\r\nRecord-Route: <sip:proxy.example;lr>, <sip:other.example;lr>\r\n\
    From: \"Alice \\\"A\\\" <1>\" <sip:alice@pbx.test>;tag=a1\r\n\
    To: Bob <sip:bob@pbx.test:5060>\r\nCall-ID: 1@192.0.2.1\r\nCSeq: 314159 INVITE\r\n\
    Contact: <sip:alice@192.0.2.1:5060;ob>;expires=60\r\nExpires: 300\r\n\
    Subject: a long\r\n  folded value\r\nContent-Type: application/sdp\r\n\
    Authorization: Digest username=\"alice\", realm=\"pbx.test\", nonce=\"n\", uri=\"sip:bob@pbx.test\", \
    response=\"0123456789abcdef0123456789abcdef\", cnonce=\"c\", nc=00000001, qop=auth, algorithm=MD5\r\n\
    Content-Length: 5\r\n\r\nv=0\r\n";
const RINGING: &str = "SIP/2.0 180 Ringing\r\nVia: SIP/2.0/UDP 192.0.2.1;branch=z9hG4bK1\r\n\
    From: <sip:alice@pbx.test>;tag=a1\r\nTo: <sip:bob@pbx.test>;tag=b1\r\nCall-ID: 1\r\n\
    CSeq: 1 INVITE\r\nContact: <sip:bob@192.0.2.2>\r\nContent-Length: 0\r\n\r\n";
const CHALLENGE: &str =
    "SIP/2.0 401 Unauthorized\r\nVia: SIP/2.0/UDP 192.0.2.1;branch=z9hG4bK1\r\n\
    From: <sip:alice@pbx.test>;tag=a1\r\nTo: <sip:alice@pbx.test>;tag=b1\r\nCall-ID: 1\r\n\
    CSeq: 1 REGISTER\r\nWWW-Authenticate: Digest realm=\"pbx.test\", nonce=\"abc\", opaque=\"d\", \
    algorithm=MD5, qop=\"auth,auth-int\", stale=true\r\nContent-Length: 0\r\n\r\n";
const REFER: &str = "REFER sip:192.0.2.9 SIP/2.0\r\nVia: SIP/2.0/TCP 192.0.2.1;branch=z9hG4bK3\r\n\
    From: <sip:alice@pbx.test>;tag=a1\r\nTo: <sip:bob@pbx.test>;tag=b1\r\nCall-ID: 1\r\n\
    CSeq: 2 REFER\r\nRefer-To: <sip:carol@pbx.test?Replaces=1%3Bto-tag%3Da%3Bfrom-tag%3Db>\r\n\
    Contact: *\r\nl: 0\r\n\r\n";

const OFFER: &str = "v=0\r\no=- 1 2 IN IP4 192.0.2.1\r\ns=-\r\nc=IN IP4 192.0.2.1\r\nt=0 0\r\n\
    m=audio 4000 RTP/AVP 0 8 96 101\r\na=rtpmap:0 PCMU/8000\r\na=rtpmap:96 opus/48000/2\r\n\
    a=fmtp:96 useinbandfec=1\r\na=rtpmap:101 telephone-event/8000\r\na=fmtp:101 0-16\r\n\
    a=rtcp:4001 IN IP4 192.0.2.1\r\na=ptime:20\r\na=sendrecv\r\n\
    m=video 4002 RTP/AVP 97\r\na=rtpmap:97 H264/90000\r\n";
const SECURE_OFFER: &str = "v=0\r\no=- 1 2 IN IP6 2001:db8::1\r\ns=-\r\nc=IN IP6 2001:db8::1\r\n\
    t=0 0\r\nm=audio 4000 RTP/SAVP 8 0\r\n\
    a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:WVNfX19zZW1jdGwgKCkgewkyMjA7fQp9CnVubGVz|2^20|1:32\r\n\
    a=crypto:2 AES_CM_128_HMAC_SHA1_32 inline:NzB4d1BINUAvLEw6UzF3WSJ+PSdFcGdUJShpX1Zj\r\n\
    a=sendonly\r\n";

/// Read everything that the server reads in a request.
fn read_request(request: &Request) {
    let _ = (request.via(), request.from(), request.to());
    let _ = (request.cseq(), request.contact(), request.sdp());
    for name in [headers::VIA, headers::REQUIRE, headers::RECORD_ROUTE] {
        let _ = request.headers.list(name).count();
    }
    if let Some(mut dialog) = Dialog::from_received(request, "ours") {
        let _ = (dialog.owns(request), dialog.accept(request));
        let mut bye = dialog.request(Method::Bye);
        bye.headers
            .push_first(headers::VIA, "SIP/2.0/UDP pbx.test;branch=z9hG4bK9");
        Message::parse(&bye.to_bytes()).expect("our own BYE cannot be read");
        let _ = dialog.ack(1);
    }
    if let Some(proof) = request.headers.get(headers::AUTHORIZATION) {
        if let Some(credentials) = Credentials::parse(proof) {
            DigestServer::new("pbx.test").verify(&credentials, request, PHONE, Some("ha1"));
        }
    }
    if let Some(target) = request.headers.get("Refer-To") {
        let _ = NameAddr::parse(target).map(|target| target.uri.header("Replaces"));
    }

    // Nothing that they write may become a header of ours.
    let response = request.response(StatusCode::RINGING);
    let Ok(Message::Response(sent)) = Message::parse(&response.to_bytes()) else {
        panic!("our own response cannot be read");
    };
    // Content-Length is added when the response is written.
    assert_eq!(sent.headers.len(), response.headers.len() + 1);
}

#[test]
fn damaged_sip_messages() {
    let valid = [INVITE, RINGING, CHALLENGE, REFER].map(|text| text.as_bytes().to_vec());
    let login = Login {
        username: "alice".into(),
        password: "secret".into(),
    };
    let uri = SipUri::parse("sip:pbx.test").unwrap();
    let count = read_damaged(&valid, |data| match Message::parse(data) {
        Ok(Message::Request(request)) => read_request(&request),
        Ok(Message::Response(response)) => {
            let _ = (response.via(), response.to(), response.cseq());
            let _ = (response.contact(), response.sdp(), response.to_bytes());
            for challenge in response.headers.lines(headers::WWW_AUTHENTICATE) {
                let _ = answer_challenge(challenge, &login, &Method::Register, &uri);
            }
        }
        Err(error) => drop(error.reply.map(|reply| reply.to_bytes())),
    });
    assert!(count > 100, "only {count} messages");
}

#[test]
fn damaged_session_descriptions() {
    let valid = [OFFER, SECURE_OFFER].map(|text| text.as_bytes().to_vec());
    let count = read_damaged(&valid, |data| {
        let text = String::from_utf8_lossy(data);
        for encryption in [Encryption::Offered, Encryption::Required] {
            let leg = || Negotiation::new((PHONE, 4000).into(), encryption);
            // Someone calls with it.
            let (mut caller, mut callee) = (leg(), leg());
            if let Ok(wanted) = caller.receive_offer(&text) {
                let ours = callee.offer(&wanted);
                sdp::parse(&ours).expect("our own offer cannot be read");
                let of_a_line = |c: char| c == '\t' || !c.is_control();
                assert!(ours.split("\r\n").all(|line| line.chars().all(of_a_line)));
                if let Ok(agreement) = callee.receive_answer(OFFER) {
                    let agreement = agreement.clone();
                    if let Ok(answer) = caller.answer(&agreement) {
                        sdp::parse(&answer).expect("our own answer cannot be read");
                    }
                }
            }
            // Someone answers with it.
            let mut called = leg();
            called.offer(&Proposal::universal());
            let _ = called.receive_answer(&text);
        }
    });
    assert!(count > 100, "only {count} descriptions");
}

#[test]
fn damaged_audio_packets() {
    let packet = Header {
        payload_type: 0,
        marker: true,
        sequence: 65_535,
        timestamp: u32::MAX,
        ssrc: 7,
    }
    .with_payload(&[0x55; 160]);
    let report = [&[0x80, 200, 0, 6][..], &[1; 24]].concat();
    let key = KeyMaterial::random();
    let suite = Suite::AesCm128HmacSha1_80;
    let mut protector = Protector::new(suite, &key);
    let (mut secret, mut secret_report) = (packet.clone(), report.clone());
    protector.protect(&mut secret).unwrap();
    protector.protect_report(&mut secret_report).unwrap();
    let valid = [packet, report, secret, secret_report];

    let count = read_damaged(&valid, |data| {
        let _ = is_rtcp(data);
        if let Some((header, start)) = Header::parse(data) {
            assert!(start <= data.len());
            set_payload_type(&mut data.to_vec(), 8);
            let mut meter = QualityMeter::default();
            for clock_rate in [None, Some(0), Some(1), Some(8000), Some(u32::MAX)] {
                meter.receive(&header, clock_rate, Instant::now());
            }
            let _ = (meter.quality().loss_percent(), meter.quality().mos());
        }
        let mut unprotector = Unprotector::new(suite, &key);
        let _ = unprotector.unprotect(&mut data.to_vec());
        let _ = unprotector.unprotect_report(&mut data.to_vec());
        let _ = Protector::new(suite, &key).protect(&mut data.to_vec());
        let _ = Protector::new(suite, &key).protect_report(&mut data.to_vec());
    });
    assert!(count > 100, "only {count} packets");
}
