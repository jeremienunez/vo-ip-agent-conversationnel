//! A telephone service without phones: the test plays their role.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use parking_lot::Mutex;
use tokio::time::sleep;
use uuid::Uuid;

use voip_core::domain::{Address, Call, HomeDomain, LineQuality, Phone, PhoneContact, Transport};
use voip_core::ports::{
    AccountStore, AccountStoreError, CallEvent, DialogName, LineError, LineEvent, LineEvents,
    LineId, MediaError, MediaGateway, MediaId, MediaOffer, Notice, Observer, PhoneLines,
};
use voip_core::usecases::calls::{CallRegistry, CallRules, CallService, CallTools, IncomingCall};
use voip_core::usecases::PhoneBook;

/// Everything a call did, in order: `ring bob-1`, `answer alice`...
type Log = Arc<Mutex<Vec<String>>>;

/// The phones. Lines are called after their user: `bob`, `bob-2` for the
/// second phone, and so on.
pub struct Lines {
    log: Log,
    listeners: Mutex<HashMap<String, LineEvents>>,
    /// Lines that refuse every change of the audio.
    pub stubborn: Mutex<Vec<String>>,
    /// Lines whose caller hung up just before the answer.
    pub gone: Mutex<Vec<String>>,
    /// Lines whose phone does not answer any more.
    pub unplugged: Mutex<Vec<String>>,
    /// The first reports of a transfer take longer than the next ones.
    pub slow_reports: Mutex<bool>,
}

impl Lines {
    fn note(&self, action: String) {
        self.log.lock().push(action);
    }

    /// Wait for the answer of a phone.
    async fn answered(&self, line: &LineId) {
        if self.unplugged.lock().contains(&line.0) {
            std::future::pending::<()>().await;
        }
    }

    /// Something happens on a line.
    pub fn emit(&self, line: &str, event: LineEvent) {
        let listener = self.listeners.lock().get(line).cloned();
        let listener = listener.unwrap_or_else(|| panic!("nobody listens to {line}"));
        let _ = listener.send((LineId(line.into()), event));
    }
}

#[async_trait]
impl PhoneLines for Lines {
    fn ring(&self, phone: &Phone, from: &Address, sdp: String, events: LineEvents) -> LineId {
        let mut listeners = self.listeners.lock();
        let name = (1..)
            .map(|index| match index {
                1 => phone.user.clone(),
                _ => format!("{}-{index}", phone.user),
            })
            .find(|name| !listeners.contains_key(name))
            .expect("a free name");
        listeners.insert(name.clone(), events);
        self.note(format!("ring {name} for {} with {sdp}", from.user));
        LineId(name)
    }

    fn listen(&self, line: &LineId, events: LineEvents) {
        self.listeners.lock().insert(line.0.clone(), events);
    }

    async fn show_ringing(&self, line: &LineId) {
        self.note(format!("ringing {line}"));
    }

    async fn answer(&self, line: &LineId, sdp: &str) -> Result<(), LineError> {
        if self.gone.lock().contains(&line.0) {
            return Err(LineError("the caller left".into()));
        }
        self.note(format!("answer {line} with {sdp}"));
        Ok(())
    }

    async fn refuse(&self, line: &LineId, status: u16) {
        self.note(format!("refuse {line} {status}"));
    }

    async fn hang_up(&self, line: &LineId) {
        self.note(format!("hang up {line}"));
        self.answered(line).await;
    }

    async fn offer_media(&self, line: &LineId, sdp: &str) -> Result<Option<String>, LineError> {
        self.note(format!("offer {line} {sdp}"));
        self.answered(line).await;
        if self.stubborn.lock().contains(&line.0) {
            return Err(LineError("refused".into()));
        }
        Ok(Some(format!("{line} agrees")))
    }

    async fn answer_media(&self, line: &LineId, answer: Result<String, u16>) {
        match answer {
            Ok(sdp) => self.note(format!("accept {line} with {sdp}")),
            Err(status) => self.note(format!("refuse change of {line} {status}")),
        }
    }

    async fn report_transfer(&self, line: &LineId, status: u16) {
        if status < 200 && *self.slow_reports.lock() {
            sleep(Duration::from_millis(u64::from(200 - status))).await;
        }
        self.note(format!("report {line} {status}"));
    }

    async fn send_info(&self, line: &LineId, content_type: &str, body: Vec<u8>) {
        let body = String::from_utf8_lossy(&body).into_owned();
        self.note(format!("info {line} {content_type} {body}"));
        self.answered(line).await;
    }

    fn find(&self, name: &DialogName) -> Option<LineId> {
        let known = self.listeners.lock().contains_key(&name.service_tag);
        known.then(|| LineId(name.service_tag.clone()))
    }
}

/// Session descriptions are plain words here: `hold`, `same`, `unusable`, or
/// anything else.
#[derive(Default)]
pub struct Media {
    open: Mutex<HashMap<MediaId, u64>>,
    next: AtomicU64,
    connected: Mutex<Vec<(u64, u64)>>,
    /// Nobody says anything any more.
    pub silent: Mutex<bool>,
    /// What was agreed with two phones does not let them talk.
    pub incompatible: Mutex<bool>,
}

impl Media {
    fn number(&self, id: MediaId) -> Result<u64, MediaError> {
        let open = self.open.lock();
        open.get(&id).copied().ok_or(MediaError("closed".into()))
    }

    /// Audio left open.
    pub fn open_count(&self) -> usize {
        self.open.lock().len()
    }

    /// Who hears whom, by order of opening.
    pub fn last_connection(&self) -> Option<(u64, u64)> {
        self.connected.lock().last().copied()
    }
}

#[async_trait]
impl MediaGateway for Media {
    async fn open(&self, _: IpAddr, _: bool) -> Result<MediaId, MediaError> {
        let id = MediaId(Uuid::new_v4());
        let number = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        self.open.lock().insert(id, number);
        Ok(id)
    }

    fn close(&self, id: MediaId) {
        self.open.lock().remove(&id);
    }

    fn receive_offer(&self, id: MediaId, sdp: &str) -> Result<MediaOffer, MediaError> {
        self.number(id)?;
        if sdp == "unusable" {
            return Err(MediaError("no codec in common".into()));
        }
        Ok(MediaOffer {
            holds: sdp == "hold",
            changes: sdp != "same",
        })
    }

    fn answer(&self, id: MediaId, other: MediaId) -> Result<String, MediaError> {
        self.number(other)?;
        self.number(id).map(|id| format!("answer{id}"))
    }

    fn offer(&self, id: MediaId, other: Option<MediaId>) -> Result<String, MediaError> {
        if let Some(other) = other {
            self.number(other)?;
        }
        self.number(id).map(|id| format!("offer{id}"))
    }

    fn receive_answer(&self, id: MediaId, sdp: &str) -> Result<(), MediaError> {
        self.number(id)?;
        if sdp == "unusable" {
            return Err(MediaError("no codec in common".into()));
        }
        Ok(())
    }

    fn can_talk(&self, _: MediaId, _: MediaId) -> bool {
        !*self.incompatible.lock()
    }

    fn connect(&self, first: MediaId, second: MediaId) {
        if let (Ok(first), Ok(second)) = (self.number(first), self.number(second)) {
            self.connected.lock().push((first, second));
        }
    }

    fn codec(&self, _: MediaId) -> Option<String> {
        Some("PCMU".into())
    }

    fn quality(&self, id: MediaId) -> LineQuality {
        LineQuality {
            packets_received: self.number(id).unwrap_or_default(),
            ..Default::default()
        }
    }

    fn idle_for(&self, _: MediaId) -> Duration {
        if *self.silent.lock() {
            Duration::from_secs(3600)
        } else {
            Duration::ZERO
        }
    }
}

struct Accounts;

#[async_trait]
impl AccountStore for Accounts {
    async fn digest_secret(&self, user: &str) -> Result<Option<String>, AccountStoreError> {
        match user {
            "broken" => Err(AccountStoreError("down".into())),
            "nobody" => Ok(None),
            _ => Ok(Some("secret".into())),
        }
    }
}

#[derive(Default)]
struct Journal(Mutex<Vec<(CallEvent, Call)>>);

impl Observer for Journal {
    fn notify(&self, notice: &Notice) {
        if let Notice::Call(event, call) = notice {
            self.0.lock().push((*event, (**call).clone()));
        }
    }
}

/// The service under test, and what surrounds it.
pub struct World {
    pub calls: Arc<CallService>,
    pub lines: Arc<Lines>,
    pub media: Arc<Media>,
    pub phones: Arc<PhoneBook>,
    pub registry: Arc<CallRegistry>,
    journal: Arc<Journal>,
    log: Log,
}

pub fn address(user: &str) -> Address {
    Address::new(user, "pbx")
}

impl World {
    /// A service in which `users` have one phone each.
    pub fn new(users: &[&str]) -> Self {
        let log = Log::default();
        let journal = Arc::new(Journal::default());
        let lines = Arc::new(Lines {
            log: log.clone(),
            listeners: Mutex::default(),
            stubborn: Mutex::default(),
            gone: Mutex::default(),
            unplugged: Mutex::default(),
            slow_reports: Mutex::default(),
        });
        let media = Arc::new(Media::default());
        let phones = Arc::new(PhoneBook::new(journal.clone()));
        let registry = Arc::new(CallRegistry::new(journal.clone()));
        let rules = CallRules {
            ring_timeout: Duration::from_secs(30),
            max_duration: Duration::from_secs(3600),
            silence_timeout: Duration::from_secs(60),
        };
        let calls = CallService::new(
            rules,
            HomeDomain::new("pbx", &[], &[]),
            CallTools {
                lines: lines.clone(),
                media: media.clone(),
                accounts: Arc::new(Accounts),
                phones: phones.clone(),
                registry: registry.clone(),
            },
        );
        let world = Self {
            calls,
            lines,
            media,
            phones,
            registry,
            journal,
            log,
        };
        for user in users {
            world.add_phone(user, "desk");
        }
        world
    }

    pub fn add_phone(&self, user: &str, name: &str) {
        // One address per phone.
        let port = 5060 + self.phones.all().len() as u16;
        let address = std::net::SocketAddr::from(([192, 0, 2, 1], port));
        let contact = PhoneContact {
            uri: format!("sip:{user}@{name}"),
            address,
            transport: Transport::Udp,
            source: address,
            user_agent: None,
        };
        self.phones
            .register(user, contact, Duration::from_secs(3600));
    }

    /// The phone of `from` calls `to`, on a line called `from`.
    pub async fn dial(&self, from: &str, to: &str) -> Uuid {
        self.dial_on(from, from, to, Some("offer")).await
    }

    pub async fn dial_on(&self, line: &str, from: &str, to: &str, sdp: Option<&str>) -> Uuid {
        let id = self.calls.receive(IncomingCall {
            line: LineId(line.into()),
            sip_call_id: "abc@phone".into(),
            caller: address(from),
            callee: address(to),
            phone_ip: IpAddr::from([192, 0, 2, 1]),
            private: false,
            sdp: sdp.map(Into::into),
        });
        self.settle().await;
        id
    }

    /// `from` and `to` talk.
    pub async fn talk(&self, from: &str, to: &str) -> Uuid {
        let id = self.dial(from, to).await;
        self.answer(to).await;
        self.forget();
        id
    }

    pub async fn event(&self, line: &str, event: LineEvent) {
        self.lines.emit(line, event);
        self.settle().await;
    }

    pub async fn answer(&self, line: &str) {
        let sdp = Some("answer".into());
        self.event(line, LineEvent::Answered { sdp }).await;
    }

    pub async fn refuse(&self, line: &str, status: u16) {
        let reason = "refused".to_string();
        let status = Some(status);
        self.event(line, LineEvent::Ended { status, reason }).await;
    }

    pub async fn hang_up(&self, line: &str) {
        let reason = "hung up".to_string();
        let status = None;
        self.event(line, LineEvent::Ended { status, reason }).await;
    }

    pub async fn change(&self, line: &str, sdp: &str) {
        let sdp = Some(sdp.to_string());
        self.event(line, LineEvent::MediaOffered { sdp }).await;
    }

    /// Let the tasks react. The clock of the tests is virtual.
    pub async fn settle(&self) {
        sleep(Duration::from_millis(1)).await;
    }

    /// What was done since the last look.
    pub fn done(&self) -> Vec<String> {
        std::mem::take(&mut *self.log.lock())
    }

    pub fn forget(&self) {
        self.log.lock().clear();
    }

    pub fn events(&self) -> Vec<CallEvent> {
        let journal = self.journal.0.lock();
        journal.iter().map(|(event, _)| *event).collect()
    }

    /// Last state announced for a call.
    pub fn last(&self, id: Uuid) -> Call {
        let journal = self.journal.0.lock();
        let mut calls = journal.iter().rev().map(|(_, call)| call);
        calls.find(|call| call.id == id).expect("a call").clone()
    }

    /// Check how a call ended, and that nothing was left behind.
    pub fn assert_over(&self, id: Uuid, status: Option<u16>, reason: &str) {
        let call = self.last(id);
        assert!(call.ended_at.is_some(), "still {:?}", call.state);
        assert_eq!(call.sip_status, status);
        assert_eq!(call.end_reason.as_deref(), Some(reason));
        if self.registry.is_empty() {
            assert_eq!(self.media.open_count(), 0, "audio left open");
        }
    }
}
