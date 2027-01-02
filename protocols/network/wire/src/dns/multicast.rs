//! Messages of multicast DNS: what a host of the local network asks there, and what it says of itself and its services.
//!
//! Where DNS has a server and a question for it, here each host answers for its own names, in messages of several questions
//! and records. A name is of labels and never a text: a service's has any octets in its first, dots among them (RFC 6763,
//! 4.3).
//!
//! SOURCE: RFC 6762, 6.1 (NSEC), 8.2 (the order of records), 10 (lives) and 18 (format); RFC 6763, 4.1, 6 and 9 (services);
//! RFC 2782 (SRV); RFC 1035, 3.3.12 (PTR), 3.3.14 (TXT) and 4.1.4 (compression).

use core::cmp::Ordering;

use oer_portable_values_bounded::Length;
use oer_portable_values_bounded::bits::U16;
use oer_portable_values_wire::{Reader, Writer};

use super::{
    A, FIELDS, HEADER_LEN, Header, LABEL, Labels, NAME, POINTER_KIND, PlacedName, Pointer,
    QUESTION_LEN, Step, alike,
};
use crate::address::Ipv4Address;

mod others;

pub use others::{KeptKind, LooksFor, There};

/// Where every host of multicast DNS listens and speaks. SOURCE: RFC 6762, 3.
pub const PORT: u16 = 5353;
/// What a message may have in a packet of 1 500 octets, behind the headers of IPv4 and UDP. SOURCE: RFC 6762, 17.
pub const LONGEST: usize = 1472;

/// SOURCE: RFC 1035, 3.2.2; RFC 2782; RFC 4034, 4.
const PTR: u16 = 12;
const TXT: u16 = 16;
const SRV: u16 = 33;
const NSEC: u16 = 47;
/// SOURCE: RFC 1035, 3.2.3 (QTYPE) and 3.2.5 (QCLASS).
const ANY: u16 = 255;
/// A class, below its bit.
type Class = U16<15>;
const INTERNET: Class = Class::constant::<{ super::INTERNET }>();
const ANY_CLASS: Class = Class::constant::<ANY>();

oer_portable_values_wire::bitfield! {
    /// Behind a question's name. Above the class stands whether the asker takes an answer that goes to it alone.
    /// SOURCE: RFC 1035, 4.1.2; RFC 6762, 18.12.
    struct Asks[4] (big) {
        kind, with_kind: {u16} = 16..32;
        alone, with_alone: bool = 15..16;
        class, with_class: (u16) = 0..15;
    }
}

oer_portable_values_wire::bitfield! {
    /// Behind a record's name. Above the class stands whether it is one host's alone.
    /// SOURCE: RFC 1035, 4.1.3; RFC 6762, 18.13.
    struct Fields[10] (big) {
        kind, with_kind: {u16} = 64..80;
        own, with_own: bool = 63..64;
        class, with_class: (u16) = 48..63;
        life, with_life: {u32} = 16..48;
        length, with_length: {u16} = 0..16;
    }
}

oer_portable_values_wire::bitfield! {
    /// The data of a service's record before its host. SOURCE: RFC 2782.
    struct ServiceAt[6] (big) {
        priority, with_priority: {u16} = 32..48;
        weight, with_weight: {u16} = 16..32;
        port, with_port: {u16} = 0..16;
    }
}

oer_portable_values_wire::bitfield! {
    /// Which of the kinds up to 39 a name has: the bit of a kind is so many behind the first.
    /// SOURCE: RFC 4034, 4.1.2; RFC 6762, 6.1.
    struct Kinds[5] (big) {
        service, with_service: bool = 6..7;
        text, with_text: bool = 23..24;
        address, with_address: bool = 38..39;
    }
}

/// How long what a record says may be believed, in seconds.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Life(u32);

impl Life {
    /// It holds no more. SOURCE: RFC 6762, 10.1.
    pub const GONE: Self = Self(0);
    /// Of a record that has a host's name. SOURCE: RFC 6762, 10.
    pub const OF_A_HOST: Self = Self(120);
    /// Of any other. SOURCE: RFC 6762, 10.
    pub const OF_ANOTHER: Self = Self(75 * 60);
    /// The most that an asker gets who does not hear what is said later. SOURCE: RFC 6762, 6.7.
    pub const OF_ONE_ANSWER: Self = Self(10);

    pub const fn span<D>(self) -> oer_portable_time_values::DomainDuration<D> {
        oer_portable_time_values::DomainDuration::from_secs(self.0)
    }

    /// Whether an asker who was told so long ago that `self` is left needs no answer: half of `whole` at the least. SOURCE:
    /// RFC 6762, 7.1.
    #[must_use]
    pub const fn is_half_of(self, whole: Self) -> bool {
        self.0 >= whole.0.saturating_sub(self.0)
    }
}

/// A label: one to 63 octets, whatever they are.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Label<'a>(&'a [u8]);

impl<'a> Label<'a> {
    /// `None`: there is nothing, or more than 63 octets.
    #[must_use]
    pub const fn new(octets: &'a [u8]) -> Option<Self> {
        if octets.is_empty() || octets.len() > LABEL {
            None
        } else {
            Some(Self(octets))
        }
    }

    #[must_use]
    pub const fn octets(self) -> &'a [u8] {
        self.0
    }
}

/// A label in memory of its own, for one that is made.
#[derive(Clone, Copy, Debug)]
pub struct KeptLabel {
    octets: [u8; LABEL],
    /// One at the least.
    length: Length<LABEL>,
}

impl KeptLabel {
    /// `label`, to begin with.
    #[must_use]
    pub fn of(label: Label<'_>) -> Self {
        let mut made = Self {
            octets: [0; LABEL],
            length: Length::ZERO,
        };
        made.append(label.0);
        made
    }

    /// What of `octets` a label has room for goes behind what is there.
    pub fn append(&mut self, octets: &[u8]) {
        let at = self.length.get();
        for (place, octet) in self.octets.iter_mut().skip(at).zip(octets) {
            *place = *octet;
        }
        self.length = Length::clamped(at.saturating_add(octets.len()));
    }

    #[must_use]
    pub fn label(&self) -> Label<'_> {
        Label(self.length.prefix(&self.octets))
    }
}

const LOCAL: &[u8] = b"local";

/// By which protocol a service is reached. SOURCE: RFC 6763, 4.1.2.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Over {
    Tcp,
    /// Any other than TCP is named so.
    Udp,
}

/// What a service is.
///
/// One that is known when this compiles is checked there:
///
/// ```
/// use oer_protocols_network_wire::dns::multicast::{Over, ServiceKind};
/// const PAGES: ServiceKind<'_> = match ServiceKind::new("_http", Over::Tcp) {
///     Some(kind) => kind,
///     None => panic!("a kind of service"),
/// };
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ServiceKind<'a> {
    application: Label<'a>,
    over: Over,
}

impl<'a> ServiceKind<'a> {
    /// `application` is the service's registered name behind an underscore. `None`: it has none, or another octet than a
    /// letter, a digit or a hyphen, or more than fifteen of them.
    ///
    /// SOURCE: RFC 6763, 7; RFC 6335, 5.1.
    #[must_use]
    pub const fn new(application: &'a str, over: Over) -> Option<Self> {
        let [b'_', name @ ..] = application.as_bytes() else {
            return None;
        };
        if name.is_empty() || name.len() > 15 {
            return None;
        }
        let mut rest = name;
        while let [octet, behind @ ..] = rest {
            if !matches!(octet, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-') {
                return None;
            }
            rest = behind;
        }
        match Label::new(application.as_bytes()) {
            Some(application) => Some(Self { application, over }),
            None => None,
        }
    }

    /// Whether it is `other`: case says nothing (RFC 6763, 7).
    #[must_use]
    pub const fn is(self, other: ServiceKind<'_>) -> bool {
        let over = matches!(
            (self.over, other.over),
            (Over::Tcp, Over::Tcp) | (Over::Udp, Over::Udp)
        );
        over && self.application.0.eq_ignore_ascii_case(other.application.0)
    }

    const fn labels(self) -> [&'a [u8]; 2] {
        let over: &[u8] = match self.over {
            Over::Tcp => b"_tcp",
            Over::Udp => b"_udp",
        };
        [self.application.0, over]
    }
}

/// A name of the local network that a host may have.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocalName<'a> {
    Host(Label<'a>),
    /// All services of a kind.
    Kind(ServiceKind<'a>),
    /// One of them.
    Service(Label<'a>, ServiceKind<'a>),
    /// All kinds of services. SOURCE: RFC 6763, 9.
    EveryKind,
}

impl<'a> LocalName<'a> {
    fn labels(self) -> AnyLabels<'a> {
        let none: &[u8] = &[];
        let labels = match self {
            Self::Host(host) => [host.0, LOCAL, none, none],
            Self::Kind(kind) => {
                let [application, over] = kind.labels();
                [application, over, LOCAL, none]
            }
            Self::Service(service, kind) => {
                let [application, over] = kind.labels();
                [service.0, application, over, LOCAL]
            }
            Self::EveryKind => [&b"_services"[..], b"_dns-sd", b"_udp", LOCAL],
        };
        AnyLabels::Ours(labels.into_iter())
    }
}

/// The labels of a name of ours or of a message's. One type for both, so that what goes through them is there once.
#[derive(Clone)]
enum AnyLabels<'a> {
    /// What is empty is no label, and the end.
    Ours(core::array::IntoIter<&'a [u8], 4>),
    Theirs(Labels<'a>),
}

impl<'a> Iterator for AnyLabels<'a> {
    type Item = &'a [u8];

    #[inline(never)]
    fn next(&mut self) -> Option<&'a [u8]> {
        match self {
            Self::Ours(labels) => labels.next().filter(|label| !label.is_empty()),
            Self::Theirs(labels) => labels.next(),
        }
    }
}

/// Whether two names have the same labels: case says nothing (RFC 4343, 3).
#[inline(never)]
fn same(one: AnyLabels<'_>, other: LocalName<'_>) -> bool {
    alike(one, other.labels())
}

/// What a name comes to, the case of its letters apart: two that are alike have one. Two that are not may have one too, so it
/// tells only which names are worth comparing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Digest(u32);

impl Digest {
    /// Of no label. FNV-1a's basis, and its prime below.
    pub const EMPTY: Self = Self(0x811C_9DC5);

    fn with(self, label: &[u8]) -> Self {
        // The length keeps the ends of labels apart.
        let length = Length::<LABEL>::clamped(label.len()).to_u8();
        let octets = label.iter().map(u8::to_ascii_lowercase);
        let all = core::iter::once(length).chain(octets);
        Self(all.fold(self.0, |digest, octet| {
            (digest ^ u32::from(octet)).wrapping_mul(0x0100_0193)
        }))
    }
}

/// A name of ours that the names of messages are compared with, many times over.
#[derive(Clone, Copy, Debug)]
pub struct Sought<'a> {
    name: LocalName<'a>,
    digest: Digest,
}

impl<'a> Sought<'a> {
    #[must_use]
    pub fn of(name: LocalName<'a>) -> Self {
        Self {
            name,
            digest: name.labels().fold(Digest::EMPTY, Digest::with),
        }
    }

    fn is(&self, walked: &Walked<'_>) -> bool {
        self.digest == walked.knows && walked.is(self.name)
    }
}

/// What a service says beside where it is: some texts, each `key=value` as its kind has it. SOURCE: RFC 6763, 6.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Texts<'a>(&'a [&'a str]);

impl<'a> Texts<'a> {
    pub const NONE: Self = Self(&[]);

    /// As they lie in a record: where there is none, one that is empty (RFC 6763, 6.1).
    const fn lie(self) -> &'a [&'a str] {
        if self.0.is_empty() { &[""] } else { self.0 }
    }

    /// `None`: one is longer than 255 octets, or all are longer than the 400 that leave a message its room (RFC 6763, 6.2).
    #[must_use]
    pub const fn new(texts: &'a [&'a str]) -> Option<Self> {
        let (mut rest, mut whole) = (texts, 0_usize);
        while let [text, behind @ ..] = rest {
            whole = whole.saturating_add(text.len()).saturating_add(1);
            if text.len() > 255 || whole > 400 {
                return None;
            }
            rest = behind;
        }
        Some(Self(texts))
    }
}

/// The kinds that a name has, and no others. SOURCE: RFC 6762, 6.1.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Only {
    /// A host's: addresses of IPv4.
    Address,
    /// A service's: where it is and its texts.
    Service,
}

/// What a record of ours says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Data<'a> {
    Address(Ipv4Address),
    /// PTR: there is this one.
    There(LocalName<'a>),
    /// SRV: where a service is. One of several is nobody's choice here, so its priority and its weight are zero (RFC 6763,
    /// 5).
    At {
        host: Label<'a>,
        port: u16,
    },
    Texts(Texts<'a>),
    /// NSEC.
    Only(Only),
}

impl Data<'_> {
    const fn kind(self) -> u16 {
        match self {
            Self::Address(_) => A,
            Self::There(_) => PTR,
            Self::At { .. } => SRV,
            Self::Texts(_) => TXT,
            Self::Only(_) => NSEC,
        }
    }
}

/// Whether others may have records of the same name and kind. SOURCE: RFC 6762, 2.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Whose {
    /// Each host's that has one.
    Shared,
    /// One host's alone: what others said of it before is gone (RFC 6762, 10.2).
    Own,
}

/// A record of ours.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Record<'a> {
    pub name: LocalName<'a>,
    pub data: Data<'a>,
}

impl Record<'_> {
    /// Only what there is of a kind or of all is shared: a name is one host's. SOURCE: RFC 6763, 4.1; RFC 6762, 8.1.
    #[must_use]
    pub const fn whose(&self) -> Whose {
        match self.data {
            Data::There(_) => Whose::Shared,
            _ => Whose::Own,
        }
    }

    /// SOURCE: RFC 6762, 10, and 6.1 for a record of what there is not.
    #[must_use]
    pub const fn life(&self) -> Life {
        match self.data {
            Data::Address(_) | Data::At { .. } | Data::Only(_) => Life::OF_A_HOST,
            Data::There(_) | Data::Texts(_) => Life::OF_ANOTHER,
        }
    }
}

/// The data of a record, octet by octet, with its names whole: what it is compared by, whoever has it.
struct Octets<'a> {
    now: &'a [u8],
    then: Then<'a>,
}

/// What lies behind the octets that are read now.
enum Then<'a> {
    Nothing,
    Name(AnyLabels<'a>),
    /// Texts, a length before each.
    Texts(&'a [&'a str]),
    /// What follows the length that is read now.
    Label(&'a [u8], AnyLabels<'a>),
    Text(&'a str, &'a [&'a str]),
}

/// Each length as an octet that can be lent.
const LENGTHS: [u8; 256] = {
    let mut all = [0; 256];
    let mut left: &mut [u8] = &mut all;
    let mut nth = 0_u8;
    while let [length, rest @ ..] = left {
        *length = nth;
        nth = nth.wrapping_add(1);
        left = rest;
    }
    all
};

fn length_of(octets: &[u8]) -> &'static [u8] {
    LENGTHS
        .get(octets.len()..)
        .and_then(|rest| rest.get(..1))
        .unwrap_or(&[])
}

impl Iterator for Octets<'_> {
    type Item = u8;

    fn next(&mut self) -> Option<u8> {
        // Each turn has an octet, or goes on to what is behind.
        loop {
            if let [octet, rest @ ..] = self.now {
                self.now = rest;
                return Some(*octet);
            }
            (self.now, self.then) = match core::mem::replace(&mut self.then, Then::Nothing) {
                Then::Nothing => return None,
                Then::Name(mut labels) => match labels.next() {
                    Some(label) => (length_of(label), Then::Label(label, labels)),
                    None => (&[0][..], Then::Nothing),
                },
                Then::Label(label, labels) => (label, Then::Name(labels)),
                Then::Texts([text, rest @ ..]) => {
                    (length_of(text.as_bytes()), Then::Text(text, rest))
                }
                Then::Texts([]) => return None,
                Then::Text(text, rest) => (text.as_bytes(), Then::Texts(rest)),
            };
        }
    }
}

/// Octets that are no message of multicast DNS, or one of a later time: nobody reads them (RFC 6762, 18.3 and 18.11).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoMessage;

/// What a message is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Purpose {
    /// It asks. Its answers are what the asker knows already, and its authorities what it would like to say (RFC 6762, 7.1
    /// and 8.2).
    Asks,
    /// It tells. Its questions, if it has any, are nobody's (RFC 6762, 6).
    Tells,
}

/// Whether more of what an asker knows follows in another message. SOURCE: RFC 6762, 18.5.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum More {
    Follows,
    Nothing,
}

/// Which part of a message a record is of.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Section {
    Answers,
    Authorities,
    Additionals,
}

/// How many octets the names of a message have, each with those that it leads to, beside four for each octet of the message.
/// Those of a full one that somebody means have two for an octet: a list of sixty services. Questions of six octets that
/// all lead to one long name have forty, and were made to be walked for long.
const WALKED: usize = 1024;

/// A message that was read whole: each of its names has an end, and each record its octets.
#[derive(Clone, Copy, Debug)]
pub struct Message<'a> {
    octets: &'a [u8],
    header: Header,
    /// Where the records begin.
    records: usize,
}

impl<'a> Message<'a> {
    /// # Errors
    /// [`NoMessage`].
    pub fn parse(octets: &'a [u8]) -> Result<Self, NoMessage> {
        let header = Reader::new(octets).read().map_err(|_| NoMessage)?;
        let header = Header::from_bytes(header);
        if header.opcode() != 0 || header.code() != 0 {
            return Err(NoMessage);
        }
        let within = &mut Within(WALKED.saturating_add(octets.len().saturating_mul(4)));
        let mut at = HEADER_LEN;
        for _ in 0..header.questions() {
            at = question(octets, at, within)?.1;
        }
        let made = Self {
            octets,
            header,
            records: at,
        };
        let mut records = made.records();
        while records.left() {
            records.step(within)?;
        }
        Ok(made)
    }

    #[must_use]
    pub const fn purpose(&self) -> Purpose {
        if self.header.response() {
            Purpose::Tells
        } else {
            Purpose::Asks
        }
    }

    #[must_use]
    pub const fn more(&self) -> More {
        if self.header.truncated() {
            More::Follows
        } else {
            More::Nothing
        }
    }

    /// Its number, which an asker that is no host of multicast DNS wants again (RFC 6762, 6.7).
    #[must_use]
    pub const fn id(&self) -> u16 {
        self.header.id()
    }

    pub fn questions(&self) -> impl Iterator<Item = Asked<'a>> + Clone + use<'a> {
        let octets = self.octets;
        let (mut at, mut left) = (HEADER_LEN, self.header.questions());
        core::iter::from_fn(move || {
            left = left.checked_sub(1)?;
            // It was walked before, within its bound.
            let (asked, behind) = question(octets, at, &mut Compares).ok()?;
            at = behind;
            Some(asked)
        })
    }

    #[must_use]
    pub const fn records(&self) -> Records<'a> {
        Records {
            octets: self.octets,
            at: self.records,
            answers: self.header.answers(),
            authorities: self.header.authorities(),
            additionals: self.header.additionals(),
        }
    }
}

/// The question at `at` of `message`, and where the octets behind it begin.
fn question<'m, W: Walks>(
    message: &'m [u8],
    at: usize,
    walks: &mut W,
) -> Result<(Asked<'m, W::Knows>, usize), NoMessage> {
    let (name, behind) = walk(PlacedName { message, at }, walks)?;
    let mut reader = Reader::new(message.get(behind..).unwrap_or(&[]));
    let asks = Asks::from_bytes(reader.read().map_err(|_| NoMessage)?);
    let asked = Asked {
        name,
        kind: asks.kind(),
        class: asks.class(),
        answer: if asks.alone() {
            Answer::ToTheAsker
        } else {
            Answer::ToAll
        },
    };
    Ok((asked, behind.saturating_add(QUESTION_LEN)))
}

/// Who goes along the names of a message. It is read twice, each time for something else.
trait Walks {
    /// What he knows of a name behind it.
    type Knows: Copy;
    const BEGINS: Self::Knows;
    /// A label, or `None` for a word that leads on and for the end.
    fn takes(&mut self, knows: &mut Self::Knows, label: Option<&[u8]>) -> Result<(), NoMessage>;
}

/// The first time: so many octets may yet be walked.
struct Within(usize);

impl Walks for Within {
    type Knows = ();
    const BEGINS: () = ();

    fn takes(&mut self, (): &mut (), label: Option<&[u8]>) -> Result<(), NoMessage> {
        let octets = label.map_or(0, <[u8]>::len).saturating_add(1);
        self.0 = self.0.checked_sub(octets).ok_or(NoMessage)?;
        Ok(())
    }
}

/// The second time, of a message that kept its bound: what each name comes to.
struct Compares;

impl Walks for Compares {
    type Knows = Digest;
    const BEGINS: Digest = Digest::EMPTY;

    fn takes(&mut self, knows: &mut Digest, label: Option<&[u8]>) -> Result<(), NoMessage> {
        if let Some(label) = label {
            *knows = knows.with(label);
        }
        Ok(())
    }
}

/// A name that was walked.
#[derive(Clone, Copy, Debug)]
struct Walked<'a, K = Digest> {
    name: PlacedName<'a>,
    knows: K,
}

impl<'a, K> Walked<'a, K> {
    fn labels(&self) -> AnyLabels<'a> {
        AnyLabels::Theirs(self.name.labels())
    }

    fn is(&self, ours: LocalName<'_>) -> bool {
        same(self.labels(), ours)
    }
}

/// Go through `name`: it, and where the octets behind it begin.
#[inline(never)]
fn walk<'a, W: Walks>(
    name: PlacedName<'a>,
    walks: &mut W,
) -> Result<(Walked<'a, W::Knows>, usize), NoMessage> {
    let (mut at, mut run, mut behind) = (name.at, name.at, None);
    // The root's.
    let (mut length, mut knows) = (1_usize, W::BEGINS);
    loop {
        match name.step(at, run).map_err(|_| NoMessage)? {
            Step::Label(label, next) => {
                walks.takes(&mut knows, Some(label))?;
                length = length.saturating_add(label.len()).saturating_add(1);
                if length > NAME {
                    return Err(NoMessage);
                }
                at = next;
            }
            Step::On(to) => {
                walks.takes(&mut knows, None)?;
                behind = behind.or(Some(at.saturating_add(2)));
                (at, run) = (to, to);
            }
            Step::Root => {
                walks.takes(&mut knows, None)?;
                let walked = Walked { name, knows };
                return Ok((walked, behind.unwrap_or(at.saturating_add(1))));
            }
        }
    }
}

/// To whom an answer may go. SOURCE: RFC 6762, 5.4.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Answer {
    ToAll,
    /// The asker takes one that goes to it alone.
    ToTheAsker,
}

/// A question of a message.
#[derive(Clone, Copy, Debug)]
pub struct Asked<'a, K = Digest> {
    name: Walked<'a, K>,
    kind: u16,
    class: Class,
    pub answer: Answer,
}

impl Asked<'_> {
    /// Whether it is for `name`, whatever kind it asks for.
    #[must_use]
    pub fn names(&self, name: &Sought<'_>) -> bool {
        (self.class == INTERNET || self.class == ANY_CLASS) && name.is(&self.name)
    }

    /// Whether `record`, one of the name that it [names](Self::names), is of a kind that it asks for. SOURCE: RFC 6762, 6.
    #[must_use]
    pub const fn asks_for(&self, record: &Record<'_>) -> bool {
        self.kind == ANY || self.kind == record.data.kind()
    }
}

/// The records of a message, its sections one behind another.
#[derive(Clone, Copy, Debug)]
pub struct Records<'a> {
    octets: &'a [u8],
    at: usize,
    answers: u16,
    authorities: u16,
    additionals: u16,
}

impl<'a> Records<'a> {
    const fn left(&self) -> bool {
        self.answers != 0 || self.authorities != 0 || self.additionals != 0
    }

    fn step<W: Walks>(&mut self, walks: &mut W) -> Result<Told<'a, W::Knows>, NoMessage> {
        let section = [
            (&mut self.answers, Section::Answers),
            (&mut self.authorities, Section::Authorities),
            (&mut self.additionals, Section::Additionals),
        ]
        .into_iter()
        .find(|(left, _)| **left != 0);
        let (left, section) = section.ok_or(NoMessage)?;
        *left = left.saturating_sub(1);
        let message = self.octets;
        let name = PlacedName {
            message,
            at: self.at,
        };
        let (name, fields_at) = walk(name, walks)?;
        let mut reader = Reader::new(message.get(fields_at..).unwrap_or(&[]));
        let fields = Fields::from_bytes(reader.read::<FIELDS>().map_err(|_| NoMessage)?);
        let data = reader
            .take(usize::from(fields.length()))
            .map_err(|_| NoMessage)?;
        let data_at = fields_at.saturating_add(FIELDS);
        self.at = data_at.saturating_add(data.len());
        let says = match fields.kind() {
            PTR if fields.class() == INTERNET => Says::There(self.name_at(data_at, walks)?),
            SRV if fields.class() == INTERNET => {
                let (before, _) = data.split_first_chunk().ok_or(NoMessage)?;
                let host = self.name_at(data_at.saturating_add(before.len()), walks)?;
                Says::At(*before, host)
            }
            _ => Says::Octets(data),
        };
        Ok(Told {
            section,
            name,
            kind: fields.kind(),
            class: fields.class(),
            whose: if fields.own() {
                Whose::Own
            } else {
                Whose::Shared
            },
            // RFC 2181, 8: above 2^31 - 1 it is zero.
            life: match fields.life() {
                life @ 0..=0x7FFF_FFFF => Life(life),
                _ => Life::GONE,
            },
            says,
        })
    }

    /// The name at `at`, which fills its record up to the end.
    fn name_at<W: Walks>(
        &self,
        at: usize,
        walks: &mut W,
    ) -> Result<Walked<'a, W::Knows>, NoMessage> {
        let message = self.octets;
        match walk(PlacedName { message, at }, walks)? {
            (name, behind) if behind == self.at => Ok(name),
            _ => Err(NoMessage),
        }
    }
}

impl<'a> Iterator for Records<'a> {
    type Item = Told<'a>;

    fn next(&mut self) -> Option<Told<'a>> {
        // The message was read whole, so none is broken, and its names were walked within their bound.
        self.step(&mut Compares).ok()
    }
}

/// What a record's data is, its names where they lie.
#[derive(Clone, Copy, Debug)]
enum Says<'a, K> {
    There(Walked<'a, K>),
    At([u8; 6], Walked<'a, K>),
    Octets(&'a [u8]),
}

/// A record that somebody told.
#[derive(Clone, Copy, Debug)]
pub struct Told<'a, K = Digest> {
    pub section: Section,
    name: Walked<'a, K>,
    kind: u16,
    class: Class,
    pub whose: Whose,
    pub life: Life,
    says: Says<'a, K>,
}

impl Told<'_> {
    /// Whether it is of `name`.
    #[must_use]
    pub fn is_of(&self, name: &Sought<'_>) -> bool {
        self.class == INTERNET && name.is(&self.name)
    }

    /// Whether it is of the kind that `record` is of.
    #[must_use]
    pub const fn is_of_its_kind(&self, record: &Record<'_>) -> bool {
        self.kind == record.data.kind()
    }

    /// Whether what it says that there is comes to what `name` does. Such a one is `name` itself, but for one in four
    /// billions, and for those that somebody made so.
    #[must_use]
    pub fn comes_to(&self, name: &Sought<'_>) -> bool {
        matches!(&self.says, Says::There(there) if there.knows == name.digest)
    }

    /// Whether it says that there is `name`, as a record of a kind of services does.
    #[must_use]
    pub fn leads_to(&self, name: &Sought<'_>) -> bool {
        matches!(&self.says, Says::There(there) if name.is(there))
    }

    /// Whether it, a record of the [same name](Self::is_of), says what `record` says: of a name in it case says nothing.
    #[must_use]
    pub fn says(&self, record: &Record<'_>) -> bool {
        self.is_of_its_kind(record)
            && match (self.says, record.data) {
                (Says::There(name), Data::There(ours)) => name.is(ours),
                (Says::At(at, name), Data::At { host, port }) => {
                    at == at_port(port) && name.is(LocalName::Host(host))
                }
                _ => self.stands_to(record) == Ordering::Equal,
            }
    }

    /// Which of the two is the later one, of two hosts that want one name at once: the later keeps it. What ends first is the
    /// earlier.
    ///
    /// SOURCE: RFC 6762, 8.2: by the class, the kind, and the octets of the data with its names whole.
    #[must_use]
    #[inline(never)]
    pub fn stands_to(&self, record: &Record<'_>) -> Ordering {
        let kinds = (self.class.get(), self.kind).cmp(&(INTERNET.get(), record.data.kind()));
        if kinds != Ordering::Equal {
            return kinds;
        }
        let (at, address);
        let theirs = match self.says {
            Says::There(name) => (&[][..], Then::Name(name.labels())),
            Says::At(ref at, name) => (&at[..], Then::Name(name.labels())),
            Says::Octets(octets) => (octets, Then::Nothing),
        };
        let ours = match record.data {
            Data::Address(ours) => {
                address = ours.octets();
                (&address[..], Then::Nothing)
            }
            Data::There(name) => (&[][..], Then::Name(name.labels())),
            Data::At { host, port } => {
                at = at_port(port);
                (&at[..], Then::Name(LocalName::Host(host).labels()))
            }
            Data::Texts(texts) => (&[][..], Then::Texts(texts.lie())),
            // No host wants a name by what it has not.
            Data::Only(_) => (&[][..], Then::Nothing),
        };
        let of = |(now, then)| Octets { now, then };
        of(theirs).cmp(of(ours))
    }
}

const fn at_port(port: u16) -> [u8; 6] {
    ServiceAt::from_bytes([0; 6]).with_port(port).to_bytes()
}

/// A message does not take this beside what it has. What it has stays as it is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Full;

/// Who reads a message that we write.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Readers {
    /// Hosts of multicast DNS.
    Hosts,
    /// One who asked as a server of DNS is asked, by this number: it gets an answer of that form, whose records are believed
    /// for ten seconds and replace none, and the host of a service whole (RFC 6762, 6.7 and 18.14).
    OneWhoAsked(u16),
}

/// How many names of a message are known to those behind them.
const NAMES: usize = 24;

/// A message as it is written: its questions first, then its records, section by section.
#[derive(Debug)]
pub struct Letter<'w> {
    into: &'w mut [u8],
    at: usize,
    readers: Readers,
    questions: u16,
    answers: u16,
    authorities: u16,
    additionals: u16,
    /// Where labels begin whose names may be told again by a word of two octets (RFC 1035, 4.1.4).
    names: [u16; NAMES],
    named: Length<NAMES>,
}

impl<'w> Letter<'w> {
    /// An empty one, at the front of `into`.
    ///
    /// # Errors
    /// [`Full`]: there is no room for the least of a message.
    pub fn begin(into: &'w mut [u8], readers: Readers) -> Result<Self, Full> {
        if into.len() < HEADER_LEN {
            return Err(Full);
        }
        Ok(Self {
            into,
            at: HEADER_LEN,
            readers,
            questions: 0,
            answers: 0,
            authorities: 0,
            additionals: 0,
            names: [0; NAMES],
            named: Length::ZERO,
        })
    }

    /// Ask for all that there is of `name`.
    ///
    /// # Errors
    /// [`Full`].
    pub fn ask(&mut self, name: LocalName<'_>, answer: Answer) -> Result<(), Full> {
        let asks = Asks::from_bytes([0; QUESTION_LEN])
            .with_kind(ANY)
            .with_alone(answer == Answer::ToTheAsker)
            .with_class(INTERNET);
        self.question(name.labels(), asks)
    }

    /// The question `asked` again, as one who asked wants it (RFC 6762, 6.7).
    ///
    /// # Errors
    /// [`Full`].
    pub fn repeat(&mut self, asked: &Asked<'_>) -> Result<(), Full> {
        let asks = Asks::from_bytes([0; QUESTION_LEN])
            .with_kind(asked.kind)
            .with_class(asked.class);
        self.question(asked.name.labels(), asks)
    }

    /// `record`, behind the others of `section`, to be believed for `life`.
    ///
    /// # Errors
    /// [`Full`].
    pub fn tell(&mut self, section: Section, record: &Record<'_>, life: Life) -> Result<(), Full> {
        let (begun, named) = (self.at, self.named);
        let told = self.record(section, record, life);
        if told.is_err() {
            (self.at, self.named) = (begun, named);
        }
        told
    }

    /// How many octets the message has, now that all is in it.
    #[must_use]
    pub fn finish(self, purpose: Purpose) -> usize {
        let header = Header::from_bytes([0; HEADER_LEN])
            .with_id(match self.readers {
                Readers::Hosts => 0,
                Readers::OneWhoAsked(id) => id,
            })
            .with_response(purpose == Purpose::Tells)
            .with_authoritative(purpose == Purpose::Tells)
            .with_questions(self.questions)
            .with_answers(self.answers)
            .with_authorities(self.authorities)
            .with_additionals(self.additionals);
        if let Some(front) = self.into.first_chunk_mut() {
            *front = header.to_bytes();
        }
        self.at
    }

    fn question(&mut self, name: AnyLabels<'_>, asks: Asks) -> Result<(), Full> {
        let (begun, named) = (self.at, self.named);
        let asked = self
            .name(name, Shortened::Yes)
            .and_then(|()| self.write(&asks.to_bytes()));
        if asked.is_err() {
            (self.at, self.named) = (begun, named);
        } else {
            self.questions = self.questions.saturating_add(1);
        }
        asked
    }

    fn record(&mut self, section: Section, record: &Record<'_>, life: Life) -> Result<(), Full> {
        self.name(record.name.labels(), Shortened::Yes)?;
        let fields_at = self.at;
        self.write(&[0; FIELDS])?;
        let data_at = self.at;
        let host = match self.readers {
            Readers::Hosts => Shortened::Yes,
            Readers::OneWhoAsked(_) => Shortened::No,
        };
        match record.data {
            Data::Address(address) => self.write(address.as_octets())?,
            Data::There(name) => self.name(name.labels(), Shortened::Yes)?,
            Data::At { host: name, port } => {
                self.write(&at_port(port))?;
                self.name(LocalName::Host(name).labels(), host)?;
            }
            Data::Texts(texts) => {
                for text in texts.lie() {
                    self.write(length_of(text.as_bytes()))?;
                    self.write(text.as_bytes())?;
                }
            }
            Data::Only(only) => {
                self.name(record.name.labels(), Shortened::Yes)?;
                // The block of the first 256 kinds, without the zeroes behind its last.
                let none = Kinds::from_bytes([0; 5]);
                match only {
                    Only::Address => {
                        let [first, ..] = none.with_address(true).to_bytes();
                        self.write(&[0, 1, first])?;
                    }
                    Only::Service => {
                        self.write(&[0, 5])?;
                        self.write(&none.with_service(true).with_text(true).to_bytes())?;
                    }
                }
            }
        }
        let (own, life) = match self.readers {
            // Of what an asker knows, and of what it would like to say, none is told (RFC 6762, 10.2).
            Readers::Hosts => {
                let own = record.whose() == Whose::Own && section != Section::Authorities;
                (own, life)
            }
            Readers::OneWhoAsked(_) => (false, life.min(Life::OF_ONE_ANSWER)),
        };
        let fields = Fields::from_bytes([0; FIELDS])
            .with_kind(record.data.kind())
            .with_own(own)
            .with_class(INTERNET)
            .with_life(life.0)
            .with_length(u16::try_from(self.at.saturating_sub(data_at)).map_err(|_| Full)?);
        self.write_at(fields_at, &fields.to_bytes())?;
        let of_it = match section {
            Section::Answers => &mut self.answers,
            Section::Authorities => &mut self.authorities,
            Section::Additionals => &mut self.additionals,
        };
        *of_it = of_it.saturating_add(1);
        Ok(())
    }

    /// Write a name, and where the message has its end already, where that is.
    #[inline(never)]
    fn name(&mut self, mut labels: AnyLabels<'_>, shortened: Shortened) -> Result<(), Full> {
        // Each turn writes a label, or it is the last.
        loop {
            let rest = labels.clone();
            let Some(label) = labels.next() else {
                return self.write(&[0]);
            };
            if shortened == Shortened::Yes
                && let Some(at) = self.again(&rest)
            {
                let pointer = Pointer::from_bytes([0; 2])
                    .with_kind(POINTER_KIND)
                    .and_then(|pointer| pointer.with_offset(at))
                    .map_err(|_| Full)?;
                return self.write(&pointer.to_bytes());
            }
            if let Ok(at) = u16::try_from(self.at)
                && let Some(place) = self.names.get_mut(self.named.get())
            {
                *place = at;
                self.named = Length::clamped(self.named.get().saturating_add(1));
            }
            self.write(&[Length::<LABEL>::clamped(label.len()).to_u8()])?;
            self.write(label)?;
        }
    }

    /// Where the message has the name of these labels, octet for octet.
    fn again(&self, labels: &AnyLabels<'_>) -> Option<u16> {
        let message = self.into.get(..self.at)?;
        let known = self.named.prefix(&self.names);
        let found = known.iter().find(|at| {
            let name = PlacedName {
                message,
                at: usize::from(**at),
            };
            name.labels().eq(labels.clone())
        });
        found.copied()
    }

    fn write(&mut self, octets: &[u8]) -> Result<(), Full> {
        self.write_at(self.at, octets)?;
        self.at = self.at.saturating_add(octets.len());
        Ok(())
    }

    fn write_at(&mut self, at: usize, octets: &[u8]) -> Result<(), Full> {
        let place = self.into.get_mut(at..).ok_or(Full)?;
        Writer::new(place).write(octets).map_err(|_| Full)
    }
}

/// Whether a name may end in a word that says where it was before.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Shortened {
    Yes,
    No,
}

#[cfg(test)]
mod tests;
