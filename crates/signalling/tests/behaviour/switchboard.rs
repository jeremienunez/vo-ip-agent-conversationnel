use std::convert::Infallible;
use std::fmt;
use std::str::FromStr;

use cucumber::{Parameter, World};

use voip_testkit::{Phone, PhoneCall, PhoneSettings, Platform};

/// Someone named in a scenario. `Alice` has the account `alice`.
#[derive(Debug, Clone, PartialEq, Eq, Parameter)]
#[param(name = "person", regex = "[A-Z][a-z]+")]
pub struct Person(pub String);

impl FromStr for Person {
    type Err = Infallible;

    fn from_str(name: &str) -> Result<Self, Infallible> {
        Ok(Self(name.to_lowercase()))
    }
}

/// A call, seen by one person.
pub struct Call {
    pub who: Person,
    pub with: Person,
    /// Which phone of that person: the first is 0.
    pub phone: usize,
    pub talking: bool,
    /// Whether that person asked to transfer it.
    pub transferring: bool,
    pub line: PhoneCall,
}

/// What a scenario remembers from one sentence to the next.
///
/// The service only starts when something happens: until then, the scenario
/// describes it and its phones, in any order.
#[derive(Default, World)]
pub struct Switchboard {
    options: Vec<(&'static str, String)>,
    platform: Option<Platform>,
    /// Phones to turn on.
    waiting: Vec<PhoneSettings>,
    phones: Vec<(Person, Phone)>,
    pub calls: Vec<Call>,
    /// Status given to the last phone that tried to register.
    pub registration: Option<u16>,
    /// What each person heard when voices were last exchanged.
    pub heard: Vec<(Person, Vec<i16>)>,
}

impl Switchboard {
    // ----- Description -----

    pub fn set(&mut self, option: &'static str, value: impl ToString) {
        assert!(self.platform.is_none(), "the service is already started");
        self.options.push((option, value.to_string()));
    }

    /// Give a phone to someone.
    pub fn equip(&mut self, settings: PhoneSettings) {
        self.waiting.push(settings);
    }

    /// Change a phone that is not turned on yet.
    pub fn adjust(&mut self, who: &Person, change: impl FnOnce(PhoneSettings) -> PhoneSettings) {
        let phone = self.waiting.iter_mut().find(|phone| phone.user == who.0);
        let phone = phone.expect("this person has no phone to adjust");
        *phone = change(phone.clone());
    }

    // ----- Action -----

    /// The service, started, with every phone described so far.
    pub async fn platform(&mut self) -> &Platform {
        if self.platform.is_none() {
            let options: Vec<_> = self.options.iter().map(|(k, v)| (*k, v.as_str())).collect();
            self.platform = Some(Platform::start_with(&options).await);
        }
        let platform = self.platform.as_ref().unwrap();
        for settings in self.waiting.drain(..) {
            let who = Person(settings.user.clone());
            let phone = platform.registered_with(settings).await;
            self.phones.push((who, phone));
        }
        platform
    }

    /// The phones of someone, in the order they got them.
    pub async fn phones(&mut self, who: &Person) -> Vec<&mut Phone> {
        self.platform().await;
        let theirs = self.phones.iter_mut().filter(|(owner, _)| owner == who);
        let phones: Vec<_> = theirs.map(|(_, phone)| phone).collect();
        assert!(!phones.is_empty(), "{who:?} has no phone");
        phones
    }

    pub async fn dial(&mut self, who: &Person, with: &Person) {
        let line = self.phones(who).await[0].dial(&with.0).await;
        self.calls.push(Call {
            who: who.clone(),
            with: with.clone(),
            phone: 0,
            talking: false,
            transferring: false,
            line,
        });
    }

    /// Wait until every phone of `who` rings.
    pub async fn ring(&mut self, who: &Person) {
        // After a transfer, the caller is the one who keeps the conversation.
        let caller = |call: &&Call| call.with == *who || call.transferring;
        let caller = self.calls.iter().rfind(caller).expect("nobody calls");
        let with = if caller.transferring {
            caller.with.clone()
        } else {
            caller.who.clone()
        };
        let mut lines = Vec::new();
        for phone in self.phones(who).await {
            lines.push(phone.ringing().await);
        }
        for (phone, line) in lines.into_iter().enumerate() {
            self.calls.push(Call {
                who: who.clone(),
                with: with.clone(),
                phone,
                talking: false,
                transferring: false,
                line,
            });
        }
    }

    /// Answer with one of the phones of `who`, once it rings.
    pub async fn answer(&mut self, who: &Person, phone: usize) {
        if !self
            .calls
            .iter()
            .any(|call| call.who == *who && !call.talking)
        {
            self.ring(who).await;
        }
        let rings = |call: &&mut Call| call.who == *who && !call.talking && call.phone == phone;
        let call = self.calls.iter_mut().find(rings).expect("no such phone");
        call.line.accept().await;
        call.talking = true;
        let caller = call.with.clone();
        let dials = |call: &&mut Call| call.who == caller && call.with == *who && !call.talking;
        if let Some(call) = self.calls.iter_mut().find(dials) {
            call.line.answered().await.expect("the call was refused");
            call.talking = true;
        }
    }

    // ----- Calls -----

    fn position(&self, who: &Person, matches: impl Fn(&Call) -> bool) -> usize {
        let found = |call: &Call| call.who == *who && matches(call);
        let position = self.calls.iter().rposition(found);
        position.unwrap_or_else(|| panic!("no such call for {who:?} in {self:?}"))
    }

    /// The conversation of `who`, the last one if there are several.
    pub fn conversation(&self, who: &Person) -> &PhoneCall {
        &self.calls[self.position(who, |call| call.talking)].line
    }

    pub fn conversation_with(&self, who: &Person, with: &Person) -> &PhoneCall {
        &self.calls[self.position(who, |call| call.talking && call.with == *with)].line
    }

    /// Note that `who` asks for the transfer of their call with `with`, or of
    /// the last one.
    pub fn transferring(&mut self, who: &Person, with: Option<&Person>) -> &PhoneCall {
        let suits = |call: &Call| call.talking && with.is_none_or(|with| call.with == *with);
        let position = self.position(who, suits);
        self.calls[position].transferring = true;
        &self.calls[position].line
    }

    /// Take the last call of `who`, answered or not: it is about to end.
    pub fn take(&mut self, who: &Person) -> PhoneCall {
        let position = self.position(who, |_| true);
        self.calls.remove(position).line
    }

    pub fn take_from(&mut self, who: &Person, phone: usize) -> PhoneCall {
        let position = self.position(who, |call| call.phone == phone);
        self.calls.remove(position).line
    }
}

impl fmt::Debug for Call {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = if self.talking { "talks" } else { "rings" };
        write!(f, "{} {state} with {}", self.who.0, self.with.0)
    }
}

/// Shown under a scenario that fails.
impl fmt::Debug for Switchboard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Switchboard")
            .field("options", &self.options)
            .field("registration", &self.registration)
            .field("calls", &self.calls)
            .finish_non_exhaustive()
    }
}
