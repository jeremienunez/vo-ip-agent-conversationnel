use super::*;
use crate::sdp::parse;

const ALICE: &str = "v=0\nc=IN IP4 192.0.2.1\nm=audio 4000 RTP/AVP 96 8 101\n\
    a=rtpmap:96 opus/48000/2\na=fmtp:96 useinbandfec=1\na=rtpmap:101 telephone-event/8000\n";
const KEY: &str = "WVNfX19zZW1jdGwgKCkgewkyMjA7fQp9CnVubGVz";

fn negotiation(encryption: Encryption) -> Negotiation {
    Negotiation::new("203.0.113.1:20000".parse().unwrap(), encryption)
}

fn names(codecs: &[Codec]) -> Vec<(u8, &str)> {
    codecs
        .iter()
        .map(|codec| (codec.payload_type, codec.name.as_str()))
        .collect()
}

/// Audio section of a description we wrote.
fn audio(text: &str) -> Media {
    parse(text).unwrap().audio().unwrap().1.clone()
}

/// Relay the offer of a phone to another, and the answer back. Returns the
/// answer given to the first one, and both agreements.
fn relay(offer: &str, answer: &str) -> Result<(Media, Agreement, Agreement), NegotiationError> {
    let mut alice = negotiation(Encryption::OnRequest);
    let mut bob = negotiation(Encryption::OnRequest);
    let proposal = alice.receive_offer(offer)?;
    bob.offer(&proposal);
    let accepted = bob.receive_answer(answer)?.clone();
    let text = alice.answer(&accepted)?;
    Ok((audio(&text), alice.agreement.unwrap(), accepted))
}

#[test]
fn phones_that_share_a_codec_use_it() {
    let mut bob = negotiation(Encryption::OnRequest);
    let proposal = negotiation(Encryption::OnRequest)
        .receive_offer(ALICE)
        .unwrap();
    let offer = audio(&bob.offer(&proposal));
    assert_eq!(
        names(&offer.codecs),
        [
            (96, "opus"),
            (8, "PCMA"),
            (0, "PCMU"),
            (101, "telephone-event")
        ]
    );

    // Bob numbers opus differently.
    let (answer, alice, bob) = relay(
        ALICE,
        "v=0\nc=IN IP4 192.0.2.2\nm=audio 5000 RTP/AVP 111 100\n\
         a=rtpmap:111 opus/48000/2\na=fmtp:111 maxptime=60\na=rtpmap:100 telephone-event/8000\n",
    )
    .unwrap();
    assert_eq!(
        names(&answer.codecs),
        [(96, "opus"), (101, "telephone-event")]
    );
    assert_eq!(answer.codecs[0].parameters.as_deref(), Some("maxptime=60"));
    assert_eq!(
        names(&bob.received),
        [(96, "opus"), (101, "telephone-event")]
    );
    assert_eq!(names(&bob.sent), [(111, "opus"), (100, "telephone-event")]);
    assert_eq!(alice.voice().unwrap().name, "opus");
    assert_eq!(bob.audio_address.to_string(), "192.0.2.2:5000");
    assert_eq!(bob.report_address.port(), 5001);
}

#[test]
fn g711_is_converted_when_the_phones_differ() {
    let (answer, ..) = relay(ALICE, "v=0\nc=IN IP4 192.0.2.2\nm=audio 5000 RTP/AVP 0\n").unwrap();
    // Without the keys, which Bob does not understand.
    assert_eq!(names(&answer.codecs), [(8, "PCMA")]);
}

#[test]
fn phones_without_common_codec_cannot_talk() {
    let opus_only = "v=0\nc=IN IP4 192.0.2.1\nm=audio 1 RTP/AVP 96\na=rtpmap:96 opus/48000/2\n";
    let pcmu = "v=0\nc=IN IP4 192.0.2.2\nm=audio 5000 RTP/AVP 0\n";
    let error = |offer, answer| relay(offer, answer).err();
    assert_eq!(
        error(opus_only, pcmu),
        Some(NegotiationError::NoCommonCodec)
    );
    // An answer cannot bring a codec that was not offered.
    let g729 = pcmu.replace("AVP 0", "AVP 18");
    assert_eq!(error(ALICE, &g729), Some(NegotiationError::NoCommonCodec));
    let refused = pcmu.replace("5000", "0");
    assert_eq!(error(ALICE, &refused), Some(NegotiationError::NoAudio));
    let video = "v=0\nc=IN IP4 192.0.2.1\nm=video 1 RTP/AVP 31\n";
    assert_eq!(error(video, pcmu), Some(NegotiationError::NoAudio));
}

#[test]
fn hold_is_relayed_and_can_be_kept_to_one_side() {
    let mut alice = negotiation(Encryption::OnRequest);
    let mut bob = negotiation(Encryption::OnRequest);
    let held = format!("{ALICE}a=sendonly\n");
    let proposal = alice.receive_offer(&held).unwrap();
    assert!(proposal.is_hold());
    assert_eq!(audio(&bob.offer(&proposal)).direction.as_str(), "sendonly");
    let answer = "v=0\nc=IN IP4 192.0.2.2\nm=audio 5000 RTP/AVP 8\na=recvonly\n";
    let agreed = bob.receive_answer(answer).unwrap().clone();
    assert_eq!(agreed.direction, Direction::new(false, true));
    let text = alice.answer(&agreed).unwrap();
    assert_eq!(audio(&text).direction.as_str(), "recvonly");

    // Bob does not take part: Alice is still obeyed.
    alice.receive_offer(&held).unwrap();
    let unaware = Agreement {
        direction: Direction::BOTH,
        ..agreed
    };
    let text = alice.answer(&unaware).unwrap();
    assert_eq!(audio(&text).direction.as_str(), "recvonly");
    assert_eq!(
        alice.agreement().unwrap().direction,
        Direction::new(true, false)
    );
}

#[test]
fn keys_are_exchanged_with_encrypted_phones() {
    let mut phone = negotiation(Encryption::Offered);
    let text = phone.offer(&Proposal::universal());
    let offer = audio(&text);
    assert!(offer.is_encrypted());
    assert_eq!(offer.crypto.len(), 2);
    let answer = format!(
        "v=0\nc=IN IP4 192.0.2.2\nm=audio 5000 RTP/SAVP 0\n\
         a=crypto:2 AES_CM_128_HMAC_SHA1_32 inline:{KEY}\n"
    );
    let agreed = phone
        .receive_answer(&answer)
        .unwrap()
        .encryption
        .clone()
        .unwrap();
    assert_eq!(agreed.suite, Suite::AesCm128HmacSha1_32);
    assert!(agreed.ours == offer.crypto[1].key);
    assert_eq!(agreed.theirs.to_base64(), KEY);

    // The keys do not change during the call.
    let again = audio(&phone.offer(&Proposal::universal()));
    assert_eq!(again.crypto, offer.crypto);
}

#[test]
fn the_encryption_of_an_offer_is_answered_with_our_key() {
    let mut alice = negotiation(Encryption::OnRequest);
    let offer = format!(
        "v=0\nc=IN IP4 192.0.2.1\nm=audio 4000 RTP/SAVP 0\n\
         a=crypto:7 AES_CM_128_HMAC_SHA1_80 inline:{KEY}|2^20\n"
    );
    alice.receive_offer(&offer).unwrap();
    let (_, _, bob) = relay(ALICE, "v=0\nc=IN IP4 192.0.2.2\nm=audio 5000 RTP/AVP 0\n").unwrap();
    let answer = audio(&alice.answer(&bob).unwrap());
    assert!(answer.is_encrypted());
    assert_eq!(answer.crypto[0].tag, 7);
    assert_ne!(answer.crypto[0].key.to_base64(), KEY);

    let unusable = offer.replace("AES_CM_128", "AES_256_CM");
    assert_eq!(
        alice.receive_offer(&unusable).err(),
        Some(NegotiationError::EncryptionUnsupported)
    );
    assert_eq!(
        negotiation(Encryption::Required).receive_offer(ALICE).err(),
        Some(NegotiationError::EncryptionRequired)
    );
}

#[test]
fn a_failed_change_leaves_the_agreement_as_it_was() {
    let (_, _, bob) = relay(ALICE, "v=0\nc=IN IP4 192.0.2.2\nm=audio 5000 RTP/AVP 8\n").unwrap();
    let mut alice = negotiation(Encryption::OnRequest);
    assert_eq!(alice.answer(&bob), Err(NegotiationError::Unexpected));
    alice.receive_offer(ALICE).unwrap();
    alice.answer(&bob).unwrap();
    let before = alice.agreement().cloned();
    assert!(alice.receive_offer("v=0\n").is_err());
    alice.offer(&Proposal::universal());
    assert!(alice.receive_answer("nonsense").is_err());
    assert!(alice.agreement().cloned() == before);
}
