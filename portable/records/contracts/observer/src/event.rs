//! Event identity: which subsystem defines an event, which one it is, and
//! which host-controlled channel gates it.

use core::fmt;

/// The subsystem that defines an event's id and encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Domain {
    Platform = 1,
    Phy = 2,
    Ieee80211 = 3,
}

impl Domain {
    /// The first mask bit and number of channels this domain owns.
    pub const fn channels(self) -> (u8, u8) {
        match self {
            Self::Platform => (0, 8),
            Self::Phy => (8, 12),
            Self::Ieee80211 => (20, 20),
        }
    }

    pub const fn from_raw(raw: u8) -> Option<Self> {
        Some(match raw {
            1 => Self::Platform,
            2 => Self::Phy,
            3 => Self::Ieee80211,
            _ => return None,
        })
    }
}

/// One event type: its domain and the domain's own id for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Kind {
    pub domain: Domain,
    pub event: u8,
}

impl Kind {
    pub const fn new(domain: Domain, event: u8) -> Self {
        Self { domain, event }
    }

    pub const fn raw(self) -> u16 {
        ((self.domain as u16) << 8) | self.event as u16
    }

    pub const fn from_raw(raw: u16) -> Option<Self> {
        let [domain, event] = raw.to_be_bytes();
        match Domain::from_raw(domain) {
            Some(domain) => Some(Self::new(domain, event)),
            None => None,
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let domain = match self.domain {
            Domain::Platform => "platform",
            Domain::Phy => "phy",
            Domain::Ieee80211 => "ieee80211",
        };
        write!(f, "{domain}.{}", self.event)
    }
}

/// A host-controlled enable bit. The 64 bits of the mask are split into
/// fixed per-domain ranges, so domains allocate channels independently.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Channel(u8);

/// An index outside the selected domain's channel range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidChannel {
    pub domain: Domain,
    pub index: u8,
}

impl Channel {
    /// The `index`th channel of `domain`, or the rejected input.
    pub const fn new(domain: Domain, index: u8) -> Result<Self, InvalidChannel> {
        let (first, count) = domain.channels();
        if index >= count {
            return Err(InvalidChannel { domain, index });
        }
        match first.checked_add(index) {
            Some(bit) if bit < 64 => Ok(Self(bit)),
            _ => Err(InvalidChannel { domain, index }),
        }
    }

    /// The mask bit of this channel.
    pub const fn bit_index(self) -> u8 {
        self.0
    }

    pub const fn mask(self) -> u64 {
        1 << self.0
    }
}

/// A trace point. Its encoding is the contract between the target that emits
/// it and the host that decodes it, so both link the same type.
pub trait Event: Sized {
    const KIND: Kind;
    const CHANNEL: Channel;

    fn encode(&self) -> [u32; 2];

    /// `None` for words this type never encodes.
    fn decode(words: [u32; 2]) -> Option<Self>;
}
