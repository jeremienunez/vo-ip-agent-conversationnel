//! The path of each packet: check it, decrypt it, measure it, convert it,
//! encrypt it, send it.

use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use parking_lot::{Mutex, RwLock};
use tokio::net::UdpSocket;
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use tracing::{debug, trace};

use super::gate::{Admission, Gate};
use super::leg::LegReport;
use super::ports::Sockets;
use super::route::Route;
use crate::negotiation::{AgreedEncryption, Agreement};
use crate::rtp::{is_rtcp, Header, QualityMeter};
use crate::srtp::{Protector, Unprotector};

/// Larger than anything that crosses a network in one piece.
const MAX_PACKET: usize = 2048;

/// Sockets of one phone, and what is needed to use them.
pub(super) struct Channel {
    audio: UdpSocket,
    reports: UdpSocket,
    input: Mutex<Input>,
    output: Mutex<Output>,
    /// Where the audio of this phone goes.
    bridge: RwLock<Option<Bridge>>,
}

/// What concerns the packets received from the phone.
struct Input {
    audio_gate: Gate,
    report_gate: Gate,
    encryption: Option<(AgreedEncryption, Unprotector)>,
    /// Clock of each voice codec, to measure the jitter.
    clocks: [Option<u32>; 128],
    meter: QualityMeter,
    last_packet: Option<Instant>,
}

/// What concerns the packets sent to the phone.
#[derive(Default)]
struct Output {
    audio_address: Option<SocketAddr>,
    report_address: Option<SocketAddr>,
    encryption: Option<(AgreedEncryption, Protector)>,
    packets: u64,
}

struct Bridge {
    to: Weak<Channel>,
    route: Route,
}

/// Forward the packets of a phone until `stop`.
pub(super) async fn run(channel: Arc<Channel>, stop: CancellationToken) {
    let mut audio = Vec::with_capacity(MAX_PACKET);
    let mut report = Vec::with_capacity(MAX_PACKET);
    loop {
        audio.clear();
        report.clear();
        let result = tokio::select! {
            result = channel.audio.recv_buf_from(&mut audio) => result.map(|(_, from)| {
                if is_rtcp(&audio) {
                    channel.forward_report(&mut audio, from);
                } else {
                    channel.forward_audio(&mut audio, from);
                }
            }),
            result = channel.reports.recv_buf_from(&mut report) => result.map(|(_, from)| {
                channel.forward_report(&mut report, from);
            }),
            () = stop.cancelled() => return,
        };
        if let Err(error) = result {
            debug!(%error, "media packet not received");
            sleep(Duration::from_millis(10)).await;
        }
    }
}

impl Channel {
    pub fn new(sockets: Sockets, signalling_ip: IpAddr) -> Self {
        Self {
            audio: sockets.audio,
            reports: sockets.reports,
            input: Mutex::new(Input {
                audio_gate: Gate::new(signalling_ip),
                report_gate: Gate::new(signalling_ip),
                encryption: None,
                clocks: [None; 128],
                meter: QualityMeter::default(),
                last_packet: None,
            }),
            output: Mutex::default(),
            bridge: RwLock::new(None),
        }
    }

    /// Apply what was agreed with the phone.
    pub fn install(&self, agreement: &Agreement) {
        let (audio_address, report_address) = {
            let mut input = self.input.lock();
            input.clocks = [None; 128];
            for codec in agreement.received.iter().filter(|codec| codec.is_voice()) {
                if let Some(clock) = input.clocks.get_mut(usize::from(codec.payload_type)) {
                    *clock = Some(codec.clock_rate);
                }
            }
            // The counters live as long as the key: only a new one restarts them.
            if input.encryption.as_ref().map(|(keys, _)| keys) != agreement.encryption.as_ref() {
                input.encryption = agreement.encryption.clone().map(|keys| {
                    let unprotector = Unprotector::new(keys.suite, &keys.theirs);
                    (keys, unprotector)
                });
            }
            // The phone is there, and has some time to be heard again after a
            // hold.
            input.last_packet = Some(Instant::now());
            (
                input.audio_gate.announce(agreement.audio_address),
                input.report_gate.announce(agreement.report_address),
            )
        };
        let mut output = self.output.lock();
        output.audio_address = Some(audio_address);
        output.report_address = Some(report_address);
        let same_key = match (&output.encryption, &agreement.encryption) {
            (Some((before, _)), Some(now)) => before.suite == now.suite && before.ours == now.ours,
            (None, None) => true,
            _ => false,
        };
        if !same_key {
            output.encryption = agreement.encryption.clone().map(|keys| {
                let protector = Protector::new(keys.suite, &keys.ours);
                (keys, protector)
            });
        }
    }

    pub fn connect(&self, to: &Arc<Self>, route: Route) {
        *self.bridge.write() = Some(Bridge {
            to: Arc::downgrade(to),
            route,
        });
    }

    pub fn report(&self) -> LegReport {
        LegReport {
            received: self.input.lock().meter.quality(),
            packets_sent: self.output.lock().packets,
        }
    }

    pub fn last_packet(&self) -> Option<Instant> {
        self.input.lock().last_packet
    }

    fn forward_audio(&self, packet: &mut Vec<u8>, from: SocketAddr) {
        let Some((payload_type, start)) = self.take_audio(packet, from) else {
            return;
        };
        let bridge = self.bridge.read();
        let Some(bridge) = bridge.as_ref() else {
            return;
        };
        if !bridge.route.apply(packet, payload_type, start) {
            return;
        }
        if let Some(to) = bridge.to.upgrade() {
            to.send_audio(packet);
        }
    }

    /// Check, decrypt and measure a packet of the phone. Returns its codec and
    /// the position of its content.
    fn take_audio(&self, packet: &mut Vec<u8>, from: SocketAddr) -> Option<(u8, usize)> {
        let now = Instant::now();
        let mut input = self.input.lock();
        let admission = input.audio_gate.check(from, now);
        if admission == Admission::Stranger {
            trace!(%from, "audio from a stranger ignored");
            return None;
        }
        if let Some((_, unprotector)) = &mut input.encryption {
            if let Err(error) = unprotector.unprotect(packet) {
                trace!(%from, %error, "encrypted audio refused");
                return None;
            }
        }
        let (header, start) = Header::parse(packet)?;
        input.audio_gate.accept(from, now);
        input.last_packet = Some(now);
        let clock = input.clocks[usize::from(header.payload_type)];
        input.meter.receive(&header, clock, now);
        drop(input);
        if admission == Admission::Moved {
            self.output.lock().audio_address = Some(from);
        }
        Some((header.payload_type, start))
    }

    fn send_audio(&self, packet: &mut Vec<u8>) {
        let mut output = self.output.lock();
        let Some(address) = output.audio_address.filter(is_sendable) else {
            return;
        };
        if let Some((_, protector)) = &mut output.encryption {
            if let Err(error) = protector.protect(packet) {
                trace!(%error, "audio not encrypted");
                return;
            }
        }
        output.packets += 1;
        drop(output);
        send(&self.audio, packet, address);
    }

    fn forward_report(&self, packet: &mut Vec<u8>, from: SocketAddr) {
        let now = Instant::now();
        let admission = {
            let mut input = self.input.lock();
            let admission = input.report_gate.check(from, now);
            if admission == Admission::Stranger {
                return;
            }
            if let Some((_, unprotector)) = &mut input.encryption {
                if unprotector.unprotect_report(packet).is_err() {
                    return;
                }
            }
            if !is_rtcp(packet) {
                return;
            }
            input.report_gate.accept(from, now);
            admission
        };
        if admission == Admission::Moved {
            self.output.lock().report_address = Some(from);
        }
        let to = self.bridge.read().as_ref().and_then(|b| b.to.upgrade());
        if let Some(to) = to {
            to.send_report(packet);
        }
    }

    fn send_report(&self, packet: &mut Vec<u8>) {
        let mut output = self.output.lock();
        let Some(address) = output.report_address.filter(is_sendable) else {
            return;
        };
        if let Some((_, protector)) = &mut output.encryption {
            if protector.protect_report(packet).is_err() {
                return;
            }
        }
        drop(output);
        send(&self.reports, packet, address);
    }
}

/// Audio that cannot leave now is late: it is dropped rather than queued.
fn send(socket: &UdpSocket, packet: &[u8], address: SocketAddr) {
    if let Err(error) = socket.try_send_to(packet, address) {
        trace!(%address, %error, "media packet not sent");
    }
}

fn is_sendable(address: &SocketAddr) -> bool {
    !address.ip().is_unspecified() && address.port() != 0
}
