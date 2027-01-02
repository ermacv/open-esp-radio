//! What is read of others' names: who looks for a host or a service asks for it, and takes what the answers say of it.

use oer_portable_values_bounded::{Length, copy};

use super::{
    A, ANY_CLASS, Answer, AnyLabels, Asked, Asks, Digest, Full, INTERNET, KeptLabel, Kinds, LOCAL,
    Label, Letter, LocalName, NSEC, Over, PTR, QUESTION_LEN, SRV, Says, ServiceAt, ServiceKind,
    Sought, TXT, Told, Walked,
};
use crate::address::Ipv4Address;
use crate::dns::{KeptName, Name};

/// A kind of service in memory of its own.
#[derive(Clone, Copy, Debug)]
pub struct KeptKind {
    application: KeptLabel,
    over: Over,
}

impl KeptKind {
    #[must_use]
    pub fn of(kind: ServiceKind<'_>) -> Self {
        Self {
            application: KeptLabel::of(kind.application),
            over: kind.over,
        }
    }

    #[must_use]
    pub fn kind(&self) -> ServiceKind<'_> {
        ServiceKind {
            application: self.application.label(),
            over: self.over,
        }
    }
}

/// What is looked for of a name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LooksFor {
    Address,
    /// The services of a kind.
    There,
    /// Where a service is.
    Place,
    Texts,
}

impl LooksFor {
    const fn kind(self) -> u16 {
        match self {
            Self::Address => A,
            Self::There => PTR,
            Self::Place => SRV,
            Self::Texts => TXT,
        }
    }
}

impl Letter<'_> {
    /// Ask for what `name` has of one kind. Everybody hears the answer, as is asked of a question that a program makes (RFC
    /// 6762, 5.4).
    ///
    /// # Errors
    /// [`Full`].
    pub fn look_for(&mut self, name: LocalName<'_>, looks: LooksFor) -> Result<(), Full> {
        let asks = Asks::from_bytes([0; QUESTION_LEN])
            .with_kind(looks.kind())
            .with_class(INTERNET);
        self.question(name.labels(), asks)
    }
}

impl Sought<'_> {
    /// What the name comes to, for who keeps it beside the name.
    #[must_use]
    pub const fn digest(&self) -> Digest {
        self.digest
    }
}

impl Asked<'_> {
    /// What its name comes to.
    #[must_use]
    pub const fn digest(&self) -> Digest {
        self.name.knows
    }

    /// Whether it is that question to all: who would ask it hears the answers to this one.
    #[must_use]
    pub fn is(&self, name: LocalName<'_>, looks: LooksFor) -> bool {
        let class = self.class == INTERNET || self.class == ANY_CLASS;
        self.answer == Answer::ToAll && class && self.kind == looks.kind() && self.name.is(name)
    }
}

impl<'a> Told<'a> {
    /// What its name comes to.
    #[must_use]
    pub const fn digest(&self) -> Digest {
        self.name.knows
    }

    /// Whether it is of `name`, compared in whole.
    #[must_use]
    pub fn is_named(&self, name: LocalName<'_>) -> bool {
        self.class == INTERNET && self.name.is(name)
    }

    /// The service, or the kind of them, that it says is there.
    #[must_use]
    pub const fn there(&self) -> Option<There<'a>> {
        match self.says {
            Says::There(name) => Some(There(name)),
            _ => None,
        }
    }

    /// The port of a service, and its host.
    #[must_use]
    pub const fn place(&self) -> Option<(u16, There<'a>)> {
        match self.says {
            Says::At(at, host) => Some((ServiceAt::from_bytes(at).port(), There(host))),
            _ => None,
        }
    }

    #[must_use]
    pub fn address(&self) -> Option<Ipv4Address> {
        match self.says {
            Says::Octets(octets) if self.kind == A => octets.try_into().ok().map(Ipv4Address::new),
            _ => None,
        }
    }

    /// The texts of a service, each behind an octet that says how long it is.
    #[must_use]
    pub const fn texts(&self) -> Option<&'a [u8]> {
        match self.says {
            Says::Octets(octets) if self.kind == TXT => Some(octets),
            _ => None,
        }
    }

    /// Whether it says that its name has no address of IPv4. SOURCE: RFC 6762, 6.1; RFC 4034, 4.1.
    #[must_use]
    pub fn has_no_address(&self) -> bool {
        let Says::Octets(octets) = self.says else {
            return false;
        };
        // The block of the first 256 kinds: what it does not say of them is zero.
        let Some([0, 1..=32, kinds @ ..]) = behind_a_name(octets) else {
            return false;
        };
        let mut all = [0; 5];
        for (place, octet) in all.iter_mut().zip(kinds) {
            *place = *octet;
        }
        self.kind == NSEC && !Kinds::from_bytes(all).address()
    }
}

/// What lies behind the name that `octets` begin with.
fn behind_a_name(mut octets: &[u8]) -> Option<&[u8]> {
    // Each turn takes a label, or it is the last.
    loop {
        let (length, rest) = octets.split_first()?;
        octets = match length {
            0 => return Some(rest),
            1..=63 => rest.get(usize::from(*length)..)?,
            // A word that leads on, or what is no name.
            _ => return rest.get(1..),
        };
    }
}

/// A name that a record says.
#[derive(Clone, Copy, Debug)]
pub struct There<'a>(Walked<'a>);

impl<'a> There<'a> {
    /// What it comes to.
    #[must_use]
    pub const fn digest(&self) -> Digest {
        self.0.knows
    }

    /// Whether it is `name`, compared in whole.
    #[must_use]
    pub fn is(&self, name: LocalName<'_>) -> bool {
        self.0.is(name)
    }

    /// Of a service of `kind` what it is called among them. `None`: it is another name. SOURCE: RFC 6763, 4.1.
    #[must_use]
    pub fn of_kind(&self, kind: ServiceKind<'_>) -> Option<Label<'a>> {
        let mut labels = self.0.name.labels();
        let first = Label::new(labels.next()?)?;
        super::same(AnyLabels::Theirs(labels), LocalName::Kind(kind)).then_some(first)
    }

    /// Of a host of the local network its name, without `.local`. `None`: it is another name.
    #[must_use]
    pub fn host(&self) -> Option<Label<'a>> {
        let mut labels = self.0.name.labels();
        let first = Label::new(labels.next()?)?;
        let local = labels.next()?.eq_ignore_ascii_case(LOCAL);
        (local && labels.next().is_none()).then_some(first)
    }

    /// Keep it as a name that a server of DNS may be asked for. `None`: it is none, and what was kept is gone.
    pub fn keep<'k>(&self, kept: &'k mut KeptName) -> Option<Name<'k>> {
        kept.length = Length::ZERO;
        let mut at = 0_usize;
        for label in self.0.name.labels() {
            if at != 0 {
                *kept.octets.get_mut(at)? = b'.';
                at = at.saturating_add(1);
            }
            let end = at.saturating_add(label.len());
            copy(kept.octets.get_mut(at..end)?, label);
            at = end;
        }
        let length = Length::clamped(at);
        let name = core::str::from_utf8(length.prefix(&kept.octets)).ok()?;
        let name = Name::new(name).ok()?;
        kept.length = length;
        Some(name)
    }
}
