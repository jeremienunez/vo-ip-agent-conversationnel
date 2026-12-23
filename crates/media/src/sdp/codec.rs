/// A codec and the number that designates it in the packets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Codec {
    /// From 0 to 127.
    pub payload_type: u8,
    pub name: String,
    pub clock_rate: u32,
    pub channels: u8,
    /// Settings of the codec (`a=fmtp`).
    pub parameters: Option<String>,
}

impl Codec {
    pub fn new(payload_type: u8, name: &str, clock_rate: u32) -> Self {
        Self {
            payload_type,
            name: name.to_string(),
            clock_rate,
            channels: 1,
            parameters: None,
        }
    }

    pub fn pcmu() -> Self {
        Self::new(0, "PCMU", 8000)
    }

    pub fn pcma() -> Self {
        Self::new(8, "PCMA", 8000)
    }

    /// Keys pressed during the call (RFC 4733).
    pub fn telephone_event(payload_type: u8) -> Self {
        Self {
            parameters: Some("0-16".into()),
            ..Self::new(payload_type, "telephone-event", 8000)
        }
    }

    /// Codec of a number that needs no description (RFC 3551 §6).
    pub(super) fn well_known(payload_type: u8) -> Option<Self> {
        let (name, clock_rate) = match payload_type {
            0 => ("PCMU", 8000),
            3 => ("GSM", 8000),
            4 => ("G723", 8000),
            8 => ("PCMA", 8000),
            // 16 kHz, but announced as 8 kHz by the standard itself.
            9 => ("G722", 8000),
            13 => ("CN", 8000),
            15 => ("G728", 8000),
            18 => ("G729", 8000),
            _ => return None,
        };
        Some(Self::new(payload_type, name, clock_rate))
    }

    /// Whether two phones mean the same codec, whatever its number.
    pub fn is_same(&self, other: &Self) -> bool {
        self.name.eq_ignore_ascii_case(&other.name)
            && self.clock_rate == other.clock_rate
            && self.channels == other.channels
    }

    pub fn is_telephone_event(&self) -> bool {
        self.name.eq_ignore_ascii_case("telephone-event")
    }

    /// Whether it carries a voice, as opposed to keys, comfort noise or
    /// redundancy.
    pub fn is_voice(&self) -> bool {
        const OTHERS: [&str; 5] = ["telephone-event", "CN", "red", "ulpfec", "rtx"];
        !OTHERS
            .iter()
            .any(|name| self.name.eq_ignore_ascii_case(name))
    }

    /// Both variants of G.711 can be converted into each other.
    pub fn is_g711(&self) -> bool {
        self.is_same(&Self::pcmu()) || self.is_same(&Self::pcma())
    }
}
