use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tokio::net::UdpSocket;
use tokio::task::JoinHandle;

use voip_media::codec::g711::{decode_alaw, decode_ulaw, encode_alaw, encode_ulaw};
use voip_media::rtp::Header;
use voip_media::sdp::{self, Codec, CryptoLine, Media};
use voip_media::srtp::{KeyMaterial, Protector, Suite, Unprotector};

use crate::{PhoneCall, PhoneSettings};

/// Samples in 20 ms.
pub const FRAME: usize = 160;
const FRAME_TIME: Duration = Duration::from_millis(20);
/// Time left to the last packets to arrive.
const ON_ITS_WAY: Duration = Duration::from_millis(200);
const KEYS: &str = "0123456789*#ABCD";

/// What a phone sends and hears. Its session descriptions are written here, by
/// hand, and not with the code under test.
pub struct PhoneAudio {
    socket: Arc<UdpSocket>,
    local: SocketAddr,
    codecs: Vec<Codec>,
    /// Key of what we send, when it is encrypted.
    key: Option<KeyMaterial>,
    version: AtomicU32,
    stream: Mutex<Stream>,
    heard: Arc<Mutex<Heard>>,
    listener: JoinHandle<()>,
}

/// What we send.
struct Stream {
    /// Where, once it was agreed.
    to: Option<SocketAddr>,
    codec: Option<Codec>,
    keys: Option<u8>,
    protector: Option<Protector>,
    next: Header,
    /// Number of each packet, and when it left.
    departures: Vec<(u16, Instant)>,
}

/// What we receive.
#[derive(Default)]
struct Heard {
    codecs: Vec<Codec>,
    unprotector: Option<Unprotector>,
    samples: Vec<i16>,
    /// Number of each packet, and when it arrived.
    arrivals: Vec<(u16, Instant)>,
    keys: String,
    /// Time of the last key: each one is repeated in several packets.
    last_key: Option<u32>,
}

impl PhoneAudio {
    pub async fn open(settings: &PhoneSettings) -> Self {
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let heard = Arc::new(Mutex::new(Heard {
            codecs: settings.codecs.clone(),
            ..Heard::default()
        }));
        let listener = tokio::spawn(listen(Arc::clone(&socket), Arc::clone(&heard)));
        Self {
            local: socket.local_addr().unwrap(),
            socket,
            codecs: settings.codecs.clone(),
            key: settings.encrypted.then(KeyMaterial::random),
            version: AtomicU32::new(0),
            stream: Mutex::new(Stream {
                to: None,
                codec: None,
                keys: None,
                protector: None,
                next: Header {
                    payload_type: 0,
                    marker: true,
                    sequence: 60_000,
                    timestamp: 0,
                    ssrc: uuid::Uuid::new_v4().as_fields().0,
                },
                departures: Vec::new(),
            }),
            heard,
            listener,
        }
    }

    /// Everything the phone can do.
    pub fn offer(&self, direction: &str) -> String {
        let key = self.key.clone();
        self.describe(&self.codecs, key.map(|key| (1, key)), direction)
    }

    /// Accept what another phone, or the server, offers.
    pub fn receive_offer(&self, offer: &str) -> String {
        let mut audio = audio_of(offer);
        let codecs: Vec<Codec> = audio
            .codecs
            .iter()
            .filter(|theirs| self.codecs.iter().any(|ours| ours.is_same(theirs)))
            .cloned()
            .collect();
        assert!(codecs.iter().any(Codec::is_voice), "no codec in: {offer}");
        let key = audio.crypto.first().map(|line| {
            let key = self.stream_key();
            (line.tag, key)
        });
        self.heard.lock().codecs.clone_from(&codecs);
        audio.codecs.clone_from(&codecs);
        self.follow(&audio);
        let direction = match (audio.direction.sends, audio.direction.receives) {
            (true, true) => "sendrecv",
            (true, false) => "recvonly",
            (false, true) => "sendonly",
            (false, false) => "inactive",
        };
        self.describe(&codecs, key, direction)
    }

    pub fn receive_answer(&self, answer: &str) {
        self.follow(&audio_of(answer));
    }

    /// Send the audio where `audio` asks for it, the way it asks for it.
    fn follow(&self, audio: &Media) {
        let mut stream = self.stream.lock();
        stream.to = Some((audio.address.unwrap(), audio.port).into());
        stream.codec = audio.codecs.iter().find(|codec| codec.is_voice()).cloned();
        let keys = audio.codecs.iter().find(|c| c.is_telephone_event());
        stream.keys = keys.map(|codec| codec.payload_type);
        if let Some(CryptoLine { suite, key, .. }) = audio.crypto.first() {
            assert!(audio.is_encrypted(), "a key without encryption");
            if stream.protector.is_none() {
                stream.protector = Some(Protector::new(*suite, &self.stream_key()));
                self.heard.lock().unprotector = Some(Unprotector::new(*suite, key));
            }
        }
    }

    /// A phone that was not set to encrypt uses the same key all along too.
    fn stream_key(&self) -> KeyMaterial {
        match &self.key {
            Some(key) => key.clone(),
            None => KeyMaterial::from_bytes(&[self.local.port() as u8; 30]).unwrap(),
        }
    }

    fn describe(
        &self,
        codecs: &[Codec],
        key: Option<(u32, KeyMaterial)>,
        direction: &str,
    ) -> String {
        let version = self.version.fetch_add(1, Ordering::SeqCst);
        let port = self.local.port();
        let profile = if key.is_some() { "RTP/SAVP" } else { "RTP/AVP" };
        let numbers: String = codecs
            .iter()
            .map(|codec| format!(" {}", codec.payload_type))
            .collect();
        let maps: String = codecs
            .iter()
            .map(|c| {
                format!(
                    "a=rtpmap:{} {}/{}\r\n",
                    c.payload_type, c.name, c.clock_rate
                )
            })
            .collect();
        let crypto = key.map_or_else(String::new, |(tag, key)| {
            let suite = Suite::AesCm128HmacSha1_80.as_str();
            format!("a=crypto:{tag} {suite} inline:{}\r\n", key.to_base64())
        });
        format!(
            "v=0\r\no=phone {port} {version} IN IP4 127.0.0.1\r\ns=-\r\n\
             c=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio {port} {profile}{numbers}\r\n\
             {maps}{crypto}a=ptime:20\r\na={direction}\r\n"
        )
    }

    pub fn codec(&self) -> String {
        let stream = self.stream.lock();
        stream.codec.as_ref().expect("no codec yet").name.clone()
    }

    pub fn is_encrypted(&self) -> bool {
        self.stream.lock().protector.is_some()
    }

    pub fn keys_heard(&self) -> String {
        self.heard.lock().keys.clone()
    }

    /// Forget what was said and heard so far.
    pub fn forget(&self) {
        self.stream.lock().departures.clear();
        let mut heard = self.heard.lock();
        heard.samples.clear();
        heard.arrivals.clear();
    }

    /// Time that each packet took from here to `other`. `None` for those that
    /// did not arrive.
    pub fn delays_to(&self, other: &Self) -> Vec<Option<Duration>> {
        let arrivals: HashMap<u16, Instant> = other.heard.lock().arrivals.iter().copied().collect();
        let stream = self.stream.lock();
        let delay =
            |(number, left): &(u16, Instant)| Some(arrivals.get(number)?.duration_since(*left));
        stream.departures.iter().map(delay).collect()
    }

    pub fn samples(&self) -> Vec<i16> {
        self.heard.lock().samples.clone()
    }

    /// Send 20 ms of audio.
    pub async fn say(&self, samples: &[i16]) {
        let packet = {
            let mut stream = self.stream.lock();
            let codec = stream.codec.clone().expect("no codec yet");
            let encode = match codec.name.as_str() {
                "PCMA" => encode_alaw,
                _ => encode_ulaw,
            };
            let payload: Vec<u8> = samples.iter().map(|sample| encode(*sample)).collect();
            stream.packet(codec.payload_type, samples.len() as u32, &payload)
        };
        self.send(packet).await;
    }

    /// Press a key during 60 ms, as an event of RFC 4733.
    pub async fn press(&self, key: char) {
        let event = KEYS.find(key).expect("not a key") as u8;
        let number = self.stream.lock().keys.expect("keys were not agreed");
        for step in 1..=5_u16 {
            // The end is repeated three times, in case a packet is lost.
            let end = if step >= 3 { 0x80 } else { 0 };
            let duration = step.min(3) * FRAME as u16;
            let [high, low] = duration.to_be_bytes();
            let packet = {
                let mut stream = self.stream.lock();
                stream.next.marker = step == 1;
                stream.packet(number, 0, &[event, end | 10, high, low])
            };
            self.send(packet).await;
            tokio::time::sleep(FRAME_TIME).await;
        }
        self.stream.lock().next.timestamp += 5 * FRAME as u32;
    }

    async fn send(&self, (packet, to): (Vec<u8>, SocketAddr)) {
        // The other side may already have left at the end of a test.
        let _ = self.socket.send_to(&packet, to).await;
    }
}

impl Stream {
    fn packet(&mut self, number: u8, samples: u32, payload: &[u8]) -> (Vec<u8>, SocketAddr) {
        self.next.payload_type = number;
        self.departures.push((self.next.sequence, Instant::now()));
        let mut packet = self.next.with_payload(payload);
        self.next.marker = false;
        self.next.sequence = self.next.sequence.wrapping_add(1);
        self.next.timestamp = self.next.timestamp.wrapping_add(samples);
        if let Some(protector) = &mut self.protector {
            protector.protect(&mut packet).unwrap();
        }
        (packet, self.to.expect("nothing was agreed yet"))
    }
}

impl Drop for PhoneAudio {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

/// Both parties speak at the same time, 20 ms after 20 ms. Returns what each of
/// them heard, in the same order.
pub async fn exchange(
    first: (&PhoneCall, impl Iterator<Item = Vec<i16>>),
    second: (&PhoneCall, impl Iterator<Item = Vec<i16>>),
) -> (Vec<i16>, Vec<i16>) {
    let (one, two) = (first.0.audio(), second.0.audio());
    one.forget();
    two.forget();
    tokio::join!(speak(one, first.1), speak(two, second.1));
    tokio::time::sleep(ON_ITS_WAY).await;
    (one.samples(), two.samples())
}

/// Both parties speak at the same time, 20 ms after 20 ms. Returns the time
/// that each packet took, or `None` if it was still not there after `patience`.
pub async fn time_exchange(
    first: &PhoneCall,
    second: &PhoneCall,
    duration: Duration,
    patience: Duration,
) -> Vec<Option<Duration>> {
    let (one, two) = (first.audio(), second.audio());
    one.forget();
    two.forget();
    let frames = duration.as_millis() as usize / 20;
    let speech = || std::iter::repeat_n(vec![1000; FRAME], frames);
    tokio::join!(speak(one, speech()), speak(two, speech()));
    tokio::time::sleep(patience).await;
    [one.delays_to(two), two.delays_to(one)].concat()
}

/// One party speaks. Returns what it heard meanwhile.
pub async fn monologue(call: &PhoneCall, frames: impl Iterator<Item = Vec<i16>>) -> Vec<i16> {
    let audio = call.audio();
    audio.forget();
    speak(audio, frames).await;
    tokio::time::sleep(ON_ITS_WAY).await;
    audio.samples()
}

async fn speak(audio: &PhoneAudio, frames: impl Iterator<Item = Vec<i16>>) {
    let mut ticker = tokio::time::interval(FRAME_TIME);
    for samples in frames {
        ticker.tick().await;
        audio.say(&samples).await;
    }
}

fn audio_of(description: &str) -> Media {
    let description = sdp::parse(description).unwrap();
    let (_, audio) = description.audio().expect("no audio");
    audio.clone()
}

async fn listen(socket: Arc<UdpSocket>, heard: Arc<Mutex<Heard>>) {
    let mut buffer = vec![0; 2048];
    loop {
        // An error only means that a packet we sent was not received.
        if let Ok((length, _)) = socket.recv_from(&mut buffer).await {
            heard.lock().receive(buffer[..length].to_vec());
        }
    }
}

impl Heard {
    fn receive(&mut self, mut packet: Vec<u8>) {
        if let Some(unprotector) = &mut self.unprotector {
            // What cannot be read is not heard: the test will notice.
            if unprotector.unprotect(&mut packet).is_err() {
                return;
            }
        }
        let Some((header, start)) = Header::parse(&packet) else {
            return;
        };
        self.arrivals.push((header.sequence, Instant::now()));
        let payload = &packet[start..];
        let number = header.payload_type;
        let Some(codec) = self.codecs.iter().find(|c| c.payload_type == number) else {
            return;
        };
        match codec.name.as_str() {
            "PCMU" => self.samples.extend(payload.iter().map(|b| decode_ulaw(*b))),
            "PCMA" => self.samples.extend(payload.iter().map(|b| decode_alaw(*b))),
            "telephone-event" if self.last_key != Some(header.timestamp) => {
                self.last_key = Some(header.timestamp);
                self.keys.extend(KEYS.chars().nth(payload[0].into()));
            }
            _ => {}
        }
    }
}
