use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, Mutex};
use tokio::task::JoinHandle;
use tokio::time::sleep;

use voip_media::sdp;
use voip_sip::endpoint::LegError;
use voip_sip::{CallLeg, LegEvent, LegId, SipUri, StatusCode};

use crate::audio::PhoneAudio;
use crate::phone::address_of;
use crate::soon;

/// A call, seen by one of the phones.
pub struct PhoneCall {
    leg: CallLeg,
    audio: Arc<PhoneAudio>,
    /// What the server said, in order. What it asks is already answered.
    events: Mutex<mpsc::UnboundedReceiver<LegEvent>>,
    reaction: JoinHandle<()>,
}

impl PhoneCall {
    pub(crate) fn new(
        leg: CallLeg,
        received: mpsc::UnboundedReceiver<(LegId, LegEvent)>,
        audio: PhoneAudio,
    ) -> Self {
        let audio = Arc::new(audio);
        let (events_tx, events) = mpsc::unbounded_channel();
        let reaction = tokio::spawn(react(leg.clone(), Arc::clone(&audio), received, events_tx));
        Self {
            leg,
            audio,
            events: Mutex::new(events),
            reaction,
        }
    }

    pub fn leg(&self) -> &CallLeg {
        &self.leg
    }

    pub(crate) fn audio(&self) -> &Arc<PhoneAudio> {
        &self.audio
    }

    /// Name of the codec in use.
    pub fn codec(&self) -> String {
        self.audio.codec()
    }

    /// Whether the audio sent is encrypted.
    pub fn is_encrypted(&self) -> bool {
        self.audio.is_encrypted()
    }

    /// Pick up the phone.
    pub async fn accept(&self) {
        assert!(self.try_to_accept().await, "the caller already gave up");
    }

    /// Pick up the phone. Returns `false` when the caller already gave up.
    pub async fn try_to_accept(&self) -> bool {
        let Some(invite) = self.leg.invite() else {
            return false;
        };
        let offer = invite.sdp().expect("an offer");
        let answer = self.audio.receive_offer(&offer);
        self.leg.accept(&answer).await.is_ok()
    }

    /// Wait for the answer. The error is the status of the refusal.
    pub async fn answered(&self) -> Result<(), u16> {
        let over =
            |event: &LegEvent| matches!(event, LegEvent::Answered { .. } | LegEvent::Ended { .. });
        match self.wait_for("an answer", over).await {
            LegEvent::Ended { status, .. } => Err(status.map_or(0, |status| status.0)),
            _ => Ok(()),
        }
    }

    /// Wait for an event, and forget those that come before.
    pub async fn wait_for(&self, what: &str, matches: impl Fn(&LegEvent) -> bool) -> LegEvent {
        let mut events = self.events.lock().await;
        let found = async {
            loop {
                let event = events.recv().await;
                let event = event.unwrap_or_else(|| panic!("{what}: the call is over"));
                if matches(&event) {
                    return event;
                }
            }
        };
        soon(what, found).await
    }

    /// Wait until the server ends the call.
    pub async fn ended(&self) {
        let over = |event: &LegEvent| matches!(event, LegEvent::Ended { .. });
        self.wait_for("the end of the call", over).await;
    }

    pub async fn hang_up(&self) {
        soon("hanging up", self.leg.hang_up()).await;
    }

    /// Put the other party on hold.
    pub async fn hold(&self) {
        self.change_audio("sendonly").await;
    }

    pub async fn resume(&self) {
        self.change_audio("sendrecv").await;
    }

    async fn change_audio(&self, direction: &str) {
        let changed = async {
            while let Err(error) = self.try_to_change(direction).await {
                // The change of the other party comes first: try again.
                let busy = LegError::Refused(StatusCode::REQUEST_PENDING);
                assert_eq!(error, busy, "the change was refused");
                sleep(Duration::from_millis(10)).await;
            }
        };
        soon("the change of audio", changed).await;
    }

    /// Send the audio another way (`sendonly`, `sendrecv`...). Fails when the
    /// server refuses.
    pub async fn try_to_change(&self, direction: &str) -> Result<(), LegError> {
        let offer = self.audio.offer(direction);
        let answer = self.leg.offer(&offer).await?;
        self.audio.receive_answer(&answer.expect("an answer"));
        Ok(())
    }

    /// Wait until the other party puts us on hold.
    pub async fn held(&self) {
        self.wait_for("a hold", |event| listens(event) == Some(false))
            .await;
    }

    /// Wait until the other party takes us back.
    pub async fn resumed(&self) {
        self.wait_for("the end of the hold", |event| listens(event) == Some(true))
            .await;
    }

    /// Ask the server to put someone else in our place (REFER).
    pub async fn transfer_to(&self, user: &str) {
        let accepted = soon("a transfer", self.try_to_transfer(address_of(user).uri));
        assert!(accepted.await, "the transfer was refused");
    }

    /// Ask the server to put the other party of `other` in our place, after
    /// having talked to them.
    pub async fn transfer_into(&self, other: &Self, user: &str) {
        let accepted = soon("a transfer", self.try_to_transfer(other.replacement(user)));
        assert!(accepted.await, "the transfer was refused");
    }

    /// Same as the other transfers. Returns whether the server accepted to
    /// try.
    pub async fn try_to_transfer(&self, target: SipUri) -> bool {
        self.leg.request_transfer(&target).await.is_ok()
    }

    /// Address that designates `user`, in this very call.
    pub fn replacement(&self, user: &str) -> SipUri {
        self.find_replacement(user).expect("a conversation")
    }

    /// Same as [`Self::replacement`], if the call is still a conversation.
    pub fn find_replacement(&self, user: &str) -> Option<SipUri> {
        // As the server sees them: its own tag comes first.
        let (call_id, ours, theirs) = self.leg.dialog_identifiers()?;
        let replaces = format!("{call_id};to-tag={theirs};from-tag={ours}")
            .replace('@', "%40")
            .replace(';', "%3B")
            .replace('=', "%3D");
        let uri = format!("{}?Replaces={replaces}", address_of(user).uri);
        SipUri::parse(&uri).ok()
    }

    /// Wait for the outcome of the transfer, as a SIP status.
    pub async fn transferred(&self) -> u16 {
        let over =
            |event: &LegEvent| matches!(event, LegEvent::TransferProgress { finished: true, .. });
        match self.wait_for("the outcome of the transfer", over).await {
            LegEvent::TransferProgress { status, .. } => status.0,
            _ => 0,
        }
    }

    /// Press a key of the phone.
    pub async fn press(&self, key: char) {
        self.audio.press(key).await;
    }

    /// Keys pressed by the other party so far.
    pub fn keys_heard(&self) -> String {
        self.audio.keys_heard()
    }
}

impl Drop for PhoneCall {
    fn drop(&mut self) {
        // It would keep the port of the audio for ever.
        self.reaction.abort();
    }
}

/// Whether the other party still listens to us, according to an offer.
fn listens(event: &LegEvent) -> Option<bool> {
    let LegEvent::Offer { sdp: Some(offer) } = event else {
        return None;
    };
    let description = sdp::parse(offer).unwrap();
    let (_, audio) = description.audio().unwrap();
    Some(audio.direction.receives)
}

/// Do what a phone does by itself: follow the changes of the audio.
async fn react(
    leg: CallLeg,
    audio: Arc<PhoneAudio>,
    mut received: mpsc::UnboundedReceiver<(LegId, LegEvent)>,
    events: mpsc::UnboundedSender<LegEvent>,
) {
    while let Some((_, event)) = received.recv().await {
        match &event {
            LegEvent::Answered { sdp: Some(answer) } | LegEvent::AnswerReceived { sdp: answer } => {
                audio.receive_answer(answer)
            }
            LegEvent::Offer { sdp } => {
                let answer = match sdp {
                    Some(offer) => audio.receive_offer(offer),
                    None => audio.offer("sendrecv"),
                };
                leg.answer_offer(Ok(answer)).await;
            }
            _ => {}
        }
        let _ = events.send(event);
    }
}
