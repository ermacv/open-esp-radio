//! The machine: whose names are whose, and what is said of ours.
//!
//! **Each name is claimed by itself**, the host's and each service's: it is asked for three times, told twice, and then it
//! stands until another says that it is his. What a name has is told by its records, and each record remembers when the group
//! had it last and whether it is owed. So however many ask, a record goes to the group once a second (RFC 6762, 6).

use core::cmp::Ordering;
use core::mem::MaybeUninit;
use core::ops::ControlFlow;

use oer_portable_memory_placement::Occupied;
use oer_portable_time_chance::Chance;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Index;
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::dns::multicast::{
    Answer, Data, Full, KeptLabel, LONGEST, Letter, Life, LocalName, Message, More, Only, PORT,
    Purpose, Readers, Record, Section, Sought, Told, Whose,
};

use crate::finder::Listens;
use crate::found::{Found, Number};

/// Between two questions whether a name is anybody's, and the most that the first one waits. SOURCE: RFC 6762, 8.1.
const ASKS_EACH: Duration = Duration::from_millis(250);
/// Behind another's who asked for the name at the same time, and has it. SOURCE: RFC 6762, 8.2.
const GIVES_WAY: Duration = Duration::from_secs(1);
/// Behind a name that is another's: for a simple device, from the first on. SOURCE: RFC 6762, 8.1.
const TAKEN: Duration = Duration::from_secs(5);
/// Between two messages that have one record: of any kind, and of one that defends a name. SOURCE: RFC 6762, 6.
const TOLD_EACH: Duration = Duration::from_secs(1);
const DEFENDED_EACH: Duration = Duration::from_millis(250);
/// How long an answer waits that others may have too, the least and what chance adds; and where more of the question
/// follows. SOURCE: RFC 6762, 6 and 7.2.
const SHARED: (Duration, Duration) = (Duration::from_millis(20), Duration::from_millis(100));
const FOLLOWED: (Duration, Duration) = (Duration::from_millis(400), Duration::from_millis(100));
/// How long an answer to us alone is one to what we asked. SOURCE: RFC 6762, 6.
const ANSWERED_WITHIN: Duration = Duration::from_secs(2);

/// Where the host is: its address, and its network's mask.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Here {
    pub address: Ipv4Address,
    pub mask: Ipv4Address,
}

impl Here {
    /// Whether `other` is in this network. SOURCE: RFC 6762, 11.
    const fn has(self, other: Ipv4Address) -> bool {
        let mask = self.mask.bits();
        self.address.bits() & mask == other.bits() & mask
    }
}

/// To whom a message came.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Came {
    ToTheGroup,
    /// To our own address.
    ToUs,
}

/// An address and a port of another host.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct To {
    pub address: Ipv4Address,
    pub port: u16,
}

/// A message that goes now: so many octets of the room that was given for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Out {
    /// `None`: to the group, and its port.
    pub to: Option<To>,
    pub length: usize,
}

/// The room for a message is less than the longest one that is written ([`LONGEST`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoRoom;

/// How a name stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stands {
    /// Nobody was heard to have it, but it is asked for yet.
    Asked,
    /// It is ours.
    Ours,
}

/// How often a name was asked for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Times {
    Never,
    Once,
    Twice,
    Thrice,
}

/// How a name of ours is to be had. SOURCE: RFC 6762, 8 and 9.
#[derive(Clone, Copy, Debug)]
enum Claim {
    /// Whose is it? At `at` the next question goes, or the last one had its time.
    Asks {
        times: Times,
        at: Instant,
    },
    /// It is nobody else's. A service's waits so for the host's name, which its records say.
    Found,
    /// It was told once, and is at `again`.
    Tells {
        again: Instant,
    },
    Stands,
}

/// A name that we have or want.
#[derive(Clone, Copy, Debug)]
struct Named {
    number: Number,
    claim: Claim,
    /// When an asker was told last, and alone, that it is ours.
    defended: Option<Instant>,
}

impl Named {
    const fn is_ours(&self) -> bool {
        matches!(self.claim, Claim::Tells { .. } | Claim::Stands)
    }

    /// Whether another may say by an answer that it is his: what came before the first question says nothing (RFC 6762,
    /// 8.1).
    const fn is_asked_for(&self) -> bool {
        match self.claim {
            Claim::Asks { times, .. } => !matches!(times, Times::Never),
            Claim::Found => true,
            Claim::Tells { .. } | Claim::Stands => false,
        }
    }
}

/// Who waits for a record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Waits {
    /// One, who may say yet that he knows it.
    One(Ipv4Address),
    Several,
}

/// Why a record is owed to the group.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Why {
    Answers(Waits),
    /// Another wants its name.
    Defends,
}

/// What is known of a record of ours on its way to the group.
#[derive(Clone, Copy, Debug)]
struct Said {
    /// When the group had it last.
    last: Option<Instant>,
    owed: Option<(Instant, Why)>,
}

impl Said {
    const NOTHING: Self = Self {
        last: None,
        owed: None,
    };

    /// From when on the group may have it again, if it may `each` so often.
    fn again(&self, each: Duration) -> Option<Instant> {
        Some(self.last?.saturating_add(each))
    }

    /// When it goes.
    fn due(&self) -> Option<Instant> {
        let (at, why) = self.owed?;
        let each = match why {
            Why::Answers(_) => TOLD_EACH,
            Why::Defends => DEFENDED_EACH,
        };
        Some(self.again(each).map_or(at, |again| at.max(again)))
    }

    /// The group has it now.
    fn went(&mut self, now: Instant) {
        *self = Self {
            last: Some(now),
            owed: None,
        };
    }

    /// It is owed at `at`, or before if it was. To defend a name is the stronger reason.
    fn owe(&mut self, at: Instant, why: Why) {
        self.owed = Some(match (self.owed, why) {
            (None, why) => (at, why),
            (Some((before, _)), Why::Defends) | (Some((before, Why::Defends)), _) => {
                (at.min(before), Why::Defends)
            }
            (Some((before, Why::Answers(one))), Why::Answers(other)) => {
                let waits = if one == other { one } else { Waits::Several };
                (at.min(before), Why::Answers(waits))
            }
        });
    }
}

/// A record of ours, by what it is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Id<const SERVICES: usize> {
    /// The host's address.
    Address,
    /// That the host has nothing but that.
    HostOnly,
    /// That there is the service.
    There(Index<SERVICES>),
    /// Where it is.
    At(Index<SERVICES>),
    Texts(Index<SERVICES>),
    /// That it has nothing but these two.
    ServiceOnly(Index<SERVICES>),
    /// That there are services of its kind.
    Kind(Index<SERVICES>),
}

impl<const SERVICES: usize> Id<SERVICES> {
    fn every() -> impl Iterator<Item = Self> + Clone {
        core::iter::successors(Some(Self::Address), Self::next)
    }

    /// The one behind it: the host's first, and then each service's.
    #[inline(never)]
    fn next(&self) -> Option<Self> {
        match *self {
            Self::Address => Some(Self::HostOnly),
            Self::HostOnly => Index::new(0).ok().map(Self::There),
            Self::There(at) => Some(Self::At(at)),
            Self::At(at) => Some(Self::Texts(at)),
            Self::Texts(at) => Some(Self::ServiceOnly(at)),
            Self::ServiceOnly(at) => Some(Self::Kind(at)),
            Self::Kind(at) => at.next().map(Self::There),
        }
    }

    /// The service that it is of; `None`: the host.
    const fn service(self) -> Option<Index<SERVICES>> {
        match self {
            Self::Address | Self::HostOnly => None,
            Self::There(at)
            | Self::At(at)
            | Self::Texts(at)
            | Self::ServiceOnly(at)
            | Self::Kind(at) => Some(at),
        }
    }

    /// Whether it says what there is not: it answers alone where no other does.
    const fn is_of_nothing(self) -> bool {
        matches!(self, Self::HostOnly | Self::ServiceOnly(_))
    }

    /// Whether its name is not one host's alone.
    const fn is_shared(self) -> bool {
        matches!(self, Self::There(_) | Self::Kind(_))
    }

    /// Whether who is told `self` is likely to ask for `other` next. SOURCE: RFC 6763, 12; RFC 6762, 6.2.
    fn leads_to(self, other: Self) -> bool {
        match self {
            Self::There(at) => {
                other == Self::At(at)
                    || other == Self::Texts(at)
                    || matches!(other, Self::Address | Self::HostOnly)
            }
            Self::At(_) => matches!(other, Self::Address | Self::HostOnly),
            Self::Address => other == Self::HostOnly,
            Self::HostOnly | Self::Texts(_) | Self::ServiceOnly(_) | Self::Kind(_) => false,
        }
    }
}

/// Something for each record.
#[derive(Clone, Copy, Debug)]
struct Each<T, const SERVICES: usize> {
    address: T,
    host_only: T,
    services: [OfAService<T>; SERVICES],
}

#[derive(Clone, Copy, Debug)]
struct OfAService<T> {
    there: T,
    at: T,
    texts: T,
    only: T,
    kind: T,
}

impl<T: Copy, const SERVICES: usize> Each<T, SERVICES> {
    const fn of(one: T) -> Self {
        let service = OfAService {
            there: one,
            at: one,
            texts: one,
            only: one,
            kind: one,
        };
        Self {
            address: one,
            host_only: one,
            services: [service; SERVICES],
        }
    }

    #[inline(never)]
    fn get(&self, id: Id<SERVICES>) -> T {
        match id {
            Id::Address => self.address,
            Id::HostOnly => self.host_only,
            Id::There(at) => at.entry(&self.services).there,
            Id::At(at) => at.entry(&self.services).at,
            Id::Texts(at) => at.entry(&self.services).texts,
            Id::ServiceOnly(at) => at.entry(&self.services).only,
            Id::Kind(at) => at.entry(&self.services).kind,
        }
    }

    #[inline(never)]
    fn get_mut(&mut self, id: Id<SERVICES>) -> &mut T {
        match id {
            Id::Address => &mut self.address,
            Id::HostOnly => &mut self.host_only,
            Id::There(at) => &mut at.slot(&mut self.services).there,
            Id::At(at) => &mut at.slot(&mut self.services).at,
            Id::Texts(at) => &mut at.slot(&mut self.services).texts,
            Id::ServiceOnly(at) => &mut at.slot(&mut self.services).only,
            Id::Kind(at) => &mut at.slot(&mut self.services).kind,
        }
    }
}

/// One of our names, by what it is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Which<const SERVICES: usize> {
    Host,
    EveryKind,
    Service(Index<SERVICES>),
    /// Of the service here, which is the first of its kind.
    Kind(Index<SERVICES>),
}

impl<const SERVICES: usize> Which<SERVICES> {
    /// Whether it is one host's alone: its own, or a service's.
    const fn is_claimed(self) -> bool {
        matches!(self, Self::Host | Self::Service(_))
    }

    /// The service whose name alone it is.
    const fn service(self) -> Option<Index<SERVICES>> {
        match self {
            Self::Service(at) => Some(at),
            Self::Host | Self::EveryKind | Self::Kind(_) => None,
        }
    }
}

/// How the records that another would have of a name stand to ours, which are one or two: what of them was seen.
///
/// SOURCE: RFC 6762, 8.2.1.
#[derive(Clone, Copy, Debug, Default)]
struct Theirs {
    /// Before the first of ours, as it, and behind it but before our second.
    before: Seen,
    first: Seen,
    between: Seen,
    /// As our second, and behind our last.
    second: Seen,
    behind: Seen,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Seen {
    #[default]
    No,
    Yes,
}

impl Theirs {
    fn sees(&mut self, told: &Told<'_>, first: &Record<'_>, second: Option<&Record<'_>>) {
        let place = match (told.stands_to(first), second) {
            (Ordering::Less, _) => &mut self.before,
            (Ordering::Equal, _) => &mut self.first,
            (Ordering::Greater, None) => &mut self.behind,
            (Ordering::Greater, Some(second)) => match told.stands_to(second) {
                Ordering::Less => &mut self.between,
                Ordering::Equal => &mut self.second,
                Ordering::Greater => &mut self.behind,
            },
        };
        *place = Seen::Yes;
    }

    /// Whether any was seen: another would have the name.
    fn any(self) -> bool {
        [
            self.before,
            self.first,
            self.between,
            self.second,
            self.behind,
        ]
        .contains(&Seen::Yes)
    }

    /// Whether theirs are the later ones: the first pair that differs says it, and else who has one more.
    const fn are_later(self, ours: Ours) -> bool {
        let more = matches!(self.behind, Seen::Yes);
        match (self.before, self.first, ours) {
            (Seen::Yes, _, _) => false,
            (Seen::No, Seen::No, _) => {
                more || matches!(self.between, Seen::Yes) || matches!(self.second, Seen::Yes)
            }
            (Seen::No, Seen::Yes, Ours::One) => more,
            (Seen::No, Seen::Yes, Ours::Two) => matches!(self.between, Seen::No) && more,
        }
    }
}

/// How a name was lost that we asked for or had.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Lost {
    /// Another has it, whatever record of it he tells: the next name is asked for (RFC 6762, 8.1).
    Taken,
    /// Another tells it with other data: it is asked for again, and who has it then keeps it (RFC 6762, 9).
    Doubted,
}

/// How many records of a name are ours alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Ours {
    One,
    Two,
}

/// What a message that asks has for us, read once: however many questions and records it has, each of our records is asked
/// for or not, and known or not.
struct Gathered<const SERVICES: usize> {
    asked: Each<Option<Answer>, SERVICES>,
    known: Each<Seen, SERVICES>,
    host: Theirs,
    services: [Theirs; SERVICES],
}

impl<const SERVICES: usize> Gathered<SERVICES> {
    fn theirs(&self, service: Option<Index<SERVICES>>) -> Theirs {
        service.map_or(self.host, |at| *at.entry(&self.services))
    }
}

/// Whether a record is in a message that is written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum In {
    Not,
    /// As an answer.
    Answers,
    /// As what its asker is likely to ask next.
    Beside,
}

/// Whether the host speaks yet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Speaks {
    Yes,
    /// It says that it goes.
    Farewell,
    /// It went.
    No,
}

/// The labels of our names as they are now.
struct Names<const SERVICES: usize> {
    host: KeptLabel,
    services: [KeptLabel; SERVICES],
}

/// The name of a service's kind, which is compared once, however many services are of it.
enum KindSought<'n> {
    Of(Sought<'n>),
    /// That of a service before it.
    AsBefore,
}

impl<'n> KindSought<'n> {
    const fn name(&self) -> Option<&Sought<'n>> {
        match self {
            Self::Of(name) => Some(name),
            Self::AsBefore => None,
        }
    }
}

/// Our names as those of a message are compared with them.
struct AllSought<'n, const SERVICES: usize> {
    host: Sought<'n>,
    every_kind: Sought<'n>,
    services: [Sought<'n>; SERVICES],
    kinds: [KindSought<'n>; SERVICES],
}

impl<const SERVICES: usize> AllSought<'_, SERVICES> {
    /// The first that `is` says yes to.
    fn which(&self, is: impl Fn(&Sought<'_>) -> bool) -> Option<Which<SERVICES>> {
        if is(&self.host) {
            return Some(Which::Host);
        }
        if is(&self.every_kind) {
            return Some(Which::EveryKind);
        }
        for at in Index::every() {
            if is(at.entry(&self.services)) {
                return Some(Which::Service(at));
            }
            if at.entry(&self.kinds).name().is_some_and(&is) {
                return Some(Which::Kind(at));
            }
        }
        None
    }
}

/// A host that has a name and services in its local network.
#[derive(Debug)]
pub struct Responder<'a, const SERVICES: usize> {
    found: Found<'a, SERVICES>,
    host: Named,
    services: [Named; SERVICES],
    said: Each<Said, SERVICES>,
    here: Option<Here>,
    speaks: Speaks,
    /// When we asked last.
    asked: Option<Instant>,
    changes: u32,
    chance: Chance,
}

/// How an answer goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Goes {
    /// To the asker.
    Alone,
    /// The same, to one who wants the name.
    Defending,
    ToTheGroup(Instant, Why),
}

impl<'a, const SERVICES: usize> Responder<'a, SERVICES> {
    /// It in `place`, where it stays. It is silent until it is told where it is ([`Self::here`]). Two that begin with one
    /// `seed` ask at one time.
    pub fn place(
        place: &'a mut MaybeUninit<Self>,
        found: Found<'a, SERVICES>,
        seed: u64,
    ) -> Occupied<'a, Self> {
        let named = Named {
            number: Number::GIVEN,
            claim: Claim::Asks {
                times: Times::Never,
                at: Instant::from_micros(0),
            },
            defended: None,
        };
        Occupied::fill(
            place,
            Self {
                found,
                host: named,
                services: [named; SERVICES],
                said: Each::of(Said::NOTHING),
                here: None,
                speaks: Speaks::Yes,
                asked: None,
                changes: 0,
                chance: Chance::of(seed),
            },
        )
    }

    /// The host is `here` from `now` on, or nowhere. Its names are asked for anew, for its neighbors may be others: at a link
    /// that comes up, and at another address.
    ///
    /// SOURCE: RFC 6762, 8.
    pub fn here(&mut self, now: Instant, here: Option<Here>) {
        self.here = here;
        let at = now.saturating_add(self.chance.within(ASKS_EACH));
        self.said = Each::of(Said::NOTHING);
        self.host.claim = asks_at(at);
        for service in &mut self.services {
            service.claim = asks_at(at);
        }
        if here.is_none() && self.speaks == Speaks::Farewell {
            self.speaks = Speaks::No;
        }
        self.changed();
    }

    /// The host goes: what it told is taken back, as far as the group had it, and then it is silent for good.
    ///
    /// SOURCE: RFC 6762, 10.1.
    pub fn end(&mut self, now: Instant) {
        if self.speaks != Speaks::Yes {
            return;
        }
        self.speaks = if self.here.is_some() {
            Speaks::Farewell
        } else {
            Speaks::No
        };
        for id in Id::every() {
            let said = self.said.get_mut(id);
            said.owed = said.last.map(|_| (now, Why::Answers(Waits::Several)));
        }
        self.changed();
    }

    /// Whether its end was asked for: it says its farewell, or has.
    #[must_use]
    pub const fn is_ending(&self) -> bool {
        !matches!(self.speaks, Speaks::Yes)
    }

    /// Whether it went: nothing follows.
    #[must_use]
    pub const fn is_over(&self) -> bool {
        matches!(self.speaks, Speaks::No)
    }

    /// The host's name now, without `.local`, and how it stands.
    #[must_use]
    pub fn host(&self) -> (KeptLabel, Stands) {
        (self.found.host(self.host.number), self.stands(&self.host))
    }

    /// The name of the service at `at` now, and how it stands.
    #[must_use]
    pub fn service(&self, at: Index<SERVICES>) -> (KeptLabel, Stands) {
        let named = at.entry(&self.services);
        (self.found.service(at, named.number), self.stands(named))
    }

    /// Moves, and wraps, as a name or how it stands may have changed.
    #[must_use]
    pub const fn changes(&self) -> u32 {
        self.changes
    }

    const fn stands(&self, named: &Named) -> Stands {
        match self.speaks {
            Speaks::Yes if named.is_ours() => Stands::Ours,
            _ => Stands::Asked,
        }
    }

    const fn changed(&mut self) {
        self.changes = self.changes.wrapping_add(1);
    }

    /// When [`Self::step`] has something to do, if nothing comes before.
    #[must_use]
    pub fn deadline(&self) -> Option<Instant> {
        self.here?;
        let of_names = core::iter::once(&self.host)
            .chain(&self.services)
            .filter_map(|named| match named.claim {
                Claim::Asks { at, .. } => Some(at),
                Claim::Tells { again } => Some(again),
                Claim::Found | Claim::Stands => None,
            });
        let of_records = Id::every().filter_map(|id| self.said.get(id).due());
        match self.speaks {
            Speaks::Yes => of_names.chain(of_records).min(),
            Speaks::Farewell => of_records.min(),
            Speaks::No => None,
        }
    }

    /// Do what is due at `now`: a message that goes, written to the front of `into`, or nothing. It is called until there is
    /// none.
    ///
    /// # Errors
    /// [`NoRoom`]: nothing changed.
    pub fn step(&mut self, now: Instant, into: &mut [u8]) -> Result<Option<Out>, NoRoom> {
        if into.len() < LONGEST {
            return Err(NoRoom);
        }
        let Some(here) = self.here else {
            return Ok(None);
        };
        if self.speaks == Speaks::Yes {
            // Each turn moves a name on, or finds none that is due.
            while let Some(asks) = self.claims(now) {
                if let Asks::For(service) = asks {
                    self.asked = Some(now);
                    return Ok(self.probe(here, service, into));
                }
            }
        }
        let told = self.tell(now, here, into);
        if told.is_none() && self.speaks == Speaks::Farewell && self.owes_nothing() {
            self.speaks = Speaks::No;
            self.changed();
        }
        Ok(told)
    }

    fn owes_nothing(&self) -> bool {
        Id::<SERVICES>::every().all(|id| self.said.get(id).owed.is_none())
    }

    /// Move on one name that is due at `now`, the host's first.
    fn claims(&mut self, now: Instant) -> Option<Asks<SERVICES>> {
        let host_is_ours = self.host.is_ours();
        let (service, named) = core::iter::once((None, &mut self.host))
            .chain(Index::every().map(Some).zip(&mut self.services))
            .find(|(service, named)| match named.claim {
                Claim::Asks { at, .. } => at <= now,
                Claim::Tells { again } => again <= now,
                Claim::Found => service.is_none() || host_is_ours,
                Claim::Stands => false,
            })?;
        let next = |times| Claim::Asks {
            times,
            at: now.saturating_add(ASKS_EACH),
        };
        let claim = match named.claim {
            Claim::Asks { times, .. } => match times {
                Times::Never => next(Times::Once),
                Times::Once => next(Times::Twice),
                Times::Twice => next(Times::Thrice),
                Times::Thrice => Claim::Found,
            },
            Claim::Found => Claim::Tells {
                again: now.saturating_add(TOLD_EACH),
            },
            Claim::Tells { .. } | Claim::Stands => Claim::Stands,
        };
        let was_found = matches!(named.claim, Claim::Found);
        named.claim = claim;
        match claim {
            Claim::Asks { .. } => return Some(Asks::For(service)),
            Claim::Found => return Some(Asks::Nothing),
            Claim::Tells { .. } | Claim::Stands => {}
        }
        // SOURCE: RFC 6762, 8.3: all that the name has, twice.
        for id in Id::every() {
            if id.service() == service && !id.is_of_nothing() && self.has(id) {
                let said = self.said.get_mut(id);
                said.owe(now, Why::Answers(Waits::Several));
            }
        }
        if was_found {
            self.changed();
            if service.is_none() {
                // The services say the host's name: theirs are told anew with it (RFC 6762, 8.4).
                for service in &mut self.services {
                    if service.is_ours() {
                        service.claim = Claim::Found;
                    }
                }
            }
        }
        Some(Asks::Nothing)
    }

    /// Ask whose the name of `service` is, or the host's: three times the same, what we would say of it beside the question.
    ///
    /// SOURCE: RFC 6762, 8.1 and 8.2.
    fn probe(&self, here: Here, service: Option<Index<SERVICES>>, into: &mut [u8]) -> Option<Out> {
        let names = self.names();
        let mut letter = Letter::begin(into, Readers::Hosts).ok()?;
        letter
            .ask(self.name(&names, service), Answer::ToTheAsker)
            .ok()?;
        for id in wanted(service) {
            let record = self.record(&names, here, id);
            letter
                .tell(Section::Authorities, &record, record.life())
                .ok()?;
        }
        Some(Out {
            to: None,
            length: letter.finish(Purpose::Asks),
        })
    }

    /// Tell the group what is owed to it and due, as much as one message has.
    fn tell(&mut self, now: Instant, here: Here, into: &mut [u8]) -> Option<Out> {
        let names = self.names();
        let mut letter = Letter::begin(into, Readers::Hosts).ok()?;
        let mut parts = Each::of(In::Not);
        for id in Id::every() {
            if self.said.get(id).due().is_none_or(|due| due > now) {
                continue;
            }
            let record = self.record(&names, here, id);
            let life = match self.speaks {
                Speaks::Farewell => Life::GONE,
                Speaks::Yes | Speaks::No => record.life(),
            };
            match letter.tell(Section::Answers, &record, life) {
                Ok(()) => *parts.get_mut(id) = In::Answers,
                // The next message has it: each record fits one (a service's texts have a bound of their own).
                Err(Full) => break,
            }
        }
        if Id::every().all(|id| parts.get(id) == In::Not) {
            return None;
        }
        if self.speaks == Speaks::Yes {
            let may = |said: Said| said.again(TOLD_EACH).is_none_or(|again| again <= now);
            self.beside(&names, here, &mut parts, &mut letter, may);
        }
        let length = letter.finish(Purpose::Tells);
        for id in Id::every().filter(|id| parts.get(*id) != In::Not) {
            self.said.get_mut(id).went(now);
        }
        Some(Out { to: None, length })
    }

    /// What an asker is likely to ask next goes beside the answers, where there is room, and where `may` says so.
    fn beside(
        &self,
        names: &Names<SERVICES>,
        here: Here,
        parts: &mut Each<In, SERVICES>,
        letter: &mut Letter<'_>,
        may: impl Fn(Said) -> bool,
    ) {
        for id in Id::every() {
            let asked = Id::every().any(|of| parts.get(of) == In::Answers && of.leads_to(id));
            if !asked || parts.get(id) != In::Not || !self.has(id) || !may(self.said.get(id)) {
                continue;
            }
            let record = self.record(names, here, id);
            if letter
                .tell(Section::Additionals, &record, record.life())
                .is_ok()
            {
                *parts.get_mut(id) = In::Beside;
            }
        }
    }

    /// Take the message `octets`, which came at `now` from `from`. Its answer may go to the asker alone: it is written to the
    /// front of `into`. `listens` hears what the message says of others.
    ///
    /// # Errors
    /// [`NoRoom`]: nothing changed.
    pub fn input(
        &mut self,
        now: Instant,
        (from, came): (To, Came),
        octets: &[u8],
        (into, listens): (&mut [u8], &mut impl Listens),
    ) -> Result<Option<Out>, NoRoom> {
        if into.len() < LONGEST {
            return Err(NoRoom);
        }
        let Some(here) = self.here.filter(|_| self.speaks == Speaks::Yes) else {
            return Ok(None);
        };
        let Ok(message) = Message::parse(octets) else {
            return Ok(None);
        };
        // SOURCE: RFC 6762, 5.5 and 11: what came to us alone is of our own network, and what came to the group is of this
        // link, whatever its source says. What we said ourselves may come back by an access point or a switch.
        let is_near = here.has(from.address);
        if from.address == here.address || (came == Came::ToUs && !is_near) {
            return Ok(None);
        }
        match message.purpose() {
            Purpose::Tells => {
                // SOURCE: RFC 6762, 6: what comes from another port is no answer, and one to us alone is one to what we
                // asked just now.
                let asked = self
                    .asked
                    .is_some_and(|asked| now <= asked.saturating_add(ANSWERED_WITHIN));
                if from.port == PORT && (came == Came::ToTheGroup || asked) {
                    self.hears(now, here, &message, listens);
                }
                Ok(None)
            }
            Purpose::Asks => {
                let names = self.names();
                let gathered = self.gather(&names, here, &message, listens);
                listens.over(now, message.more());
                self.gives_way(now, &gathered);
                if message.questions().next().is_none() {
                    self.knows(from.address, &gathered);
                    return Ok(None);
                }
                let alone = match (is_near, came) {
                    (true, Came::ToUs) => Alone::Each,
                    (true, Came::ToTheGroup) => Alone::WhereAsked,
                    (false, _) => Alone::Never,
                };
                Ok(self.answers(
                    now,
                    here,
                    (from, alone),
                    (&message, &names, &gathered),
                    into,
                ))
            }
        }
    }

    /// Another says what it has.
    fn hears(
        &mut self,
        now: Instant,
        here: Here,
        message: &Message<'_>,
        listens: &mut impl Listens,
    ) {
        let names = self.names();
        let sought = self.sought(&names);
        let (mut lost, mut told_for_us) = (None, Each::of(Seen::No));
        let mut left = Self::MEANT;
        listens.begins();
        for told in message.records() {
            if listens.told(&told).is_break() {
                break;
            }
            // Behind a name that is another's now, its records are of the one before.
            if told.life == Life::GONE || lost.is_some() {
                continue;
            }
            let Some(which) = sought.which(|name| told.is_of(name)) else {
                continue;
            };
            if !which.is_claimed() {
                let lasts = |life| told.life >= life;
                match self.sees_shared((&sought, which), &told, &mut told_for_us, lasts) {
                    ControlFlow::Continue(()) => continue,
                    ControlFlow::Break(()) => break,
                }
            }
            let Some(rest) = left.checked_sub(1) else {
                continue;
            };
            left = rest;
            let service = which.service();
            if let Some(how) = self.loses(here, &names, service, &told) {
                lost = Some((service, how));
                continue;
            }
            // SOURCE: RFC 6762, 7.4: another said it for us.
            for id in Id::every().filter(|id| self.is_of(*id, which)) {
                let record = self.record(&names, here, id);
                if self.has(id) && told.life >= record.life() && told.says(&record) {
                    *told_for_us.get_mut(id) = Seen::Yes;
                }
            }
        }
        listens.over(now, More::Nothing);
        for id in Id::every().filter(|id| told_for_us.get(*id) == Seen::Yes) {
            self.said.get_mut(id).went(now);
        }
        let Some((service, how)) = lost else { return };
        let wait = match how {
            Lost::Taken => TAKEN,
            Lost::Doubted => self.chance.within(ASKS_EACH),
        };
        let named = self.named_mut(service);
        if how == Lost::Taken {
            named.number = named.number.next();
        }
        named.claim = asks_at(now.saturating_add(wait));
        for id in Id::every().filter(|id| id.service() == service) {
            self.said.get_mut(id).owed = None;
        }
        self.changed();
    }

    /// Whether the name of `service`, or the host's, is not to be kept as it is, since another has `told` a record of it.
    fn loses(
        &self,
        here: Here,
        names: &Names<SERVICES>,
        service: Option<Index<SERVICES>>,
        told: &Told<'_>,
    ) -> Option<Lost> {
        let of_it = || Id::every().filter(move |id| id.service() == service && !id.is_shared());
        if of_it().any(|id| told.says(&self.record(names, here, id))) {
            return None;
        }
        let another = of_it()
            .any(|id| !id.is_of_nothing() && told.is_of_its_kind(&self.record(names, here, id)));
        let named = self.named(service);
        if named.is_asked_for() {
            Some(Lost::Taken)
        } else if named.is_ours() && another {
            Some(Lost::Doubted)
        } else {
            None
        }
    }

    /// Mark those of our shared records that `told`, a record of the shared name `which`, says too, and for as long as `lasts`
    /// wants. Many hosts have records of such a name, so each is read, by what the name in it comes to. One that comes to ours
    /// and is another was made so, to have each such record compared in whole: then the message is read no further.
    fn sees_shared(
        &self,
        (sought, which): (&AllSought<'_, SERVICES>, Which<SERVICES>),
        told: &Told<'_>,
        seen: &mut Each<Seen, SERVICES>,
        lasts: impl Fn(Life) -> bool,
    ) -> ControlFlow<()> {
        for at in Index::every() {
            let (id, name) = match which {
                Which::EveryKind => (Id::Kind(at), at.entry(&sought.kinds).name()),
                Which::Kind(_) => (Id::There(at), Some(at.entry(&sought.services))),
                Which::Host | Which::Service(_) => return ControlFlow::Continue(()),
            };
            let Some(name) = name else { continue };
            if seen.get(id) == Seen::Yes || !lasts(Life::OF_ANOTHER) || !told.comes_to(name) {
                continue;
            }
            if !told.leads_to(name) {
                return ControlFlow::Break(());
            }
            if self.is_of(id, which) && self.has(id) {
                *seen.get_mut(id) = Seen::Yes;
            }
        }
        ControlFlow::Continue(())
    }

    /// How many questions for our names one message has that somebody means, and how many records of those that are ours alone:
    /// as many as we have records. The rest of these is not read, so that the dearest message costs less than a millisecond.
    const MEANT: usize = SERVICES.saturating_mul(5).saturating_add(2);

    /// Read a message that asks, its questions and its records each once.
    fn gather(
        &self,
        names: &Names<SERVICES>,
        here: Here,
        message: &Message<'_>,
        listens: &mut impl Listens,
    ) -> Gathered<SERVICES> {
        let sought = self.sought(names);
        listens.begins();
        let mut all = Gathered {
            asked: Each::of(None),
            known: Each::of(Seen::No),
            host: Theirs::default(),
            services: [Theirs::default(); SERVICES],
        };
        let mut left = Self::MEANT;
        for asked in message.questions() {
            listens.asked(&asked);
            let Some(which) = sought.which(|name| asked.names(name)) else {
                continue;
            };
            let Some(rest) = left.checked_sub(1) else {
                break;
            };
            left = rest;
            let ours = || Id::every().filter(|id| self.is_of(*id, which) && self.has(*id));
            let mut answered = Seen::No;
            for id in ours().filter(|id| !id.is_of_nothing()) {
                if asked.asks_for(&self.record(names, here, id)) {
                    answered = Seen::Yes;
                    // The first question for it says how it is answered.
                    let asks = all.asked.get_mut(id);
                    *asks = asks.or(Some(asked.answer));
                }
            }
            // SOURCE: RFC 6762, 6.1: what says that there is nothing answers where no other record of ours does.
            if answered == Seen::No {
                for id in ours().filter(|id| id.is_of_nothing()) {
                    // The first question for it says how it is answered.
                    let asks = all.asked.get_mut(id);
                    *asks = asks.or(Some(asked.answer));
                }
            }
        }
        let mut left = Self::MEANT;
        for told in message.records() {
            if told.section == Section::Answers {
                listens.known(&told);
            }
            let Some(which) = sought.which(|name| told.is_of(name)) else {
                continue;
            };
            if !which.is_claimed() {
                // SOURCE: RFC 6762, 7.1.
                let lasts = |life| told.section == Section::Answers && told.life.is_half_of(life);
                match self.sees_shared((&sought, which), &told, &mut all.known, lasts) {
                    ControlFlow::Continue(()) => continue,
                    ControlFlow::Break(()) => break,
                }
            }
            let Some(rest) = left.checked_sub(1) else {
                continue;
            };
            left = rest;
            match told.section {
                // SOURCE: RFC 6762, 7.1.
                Section::Answers => {
                    for id in Id::every().filter(|id| self.is_of(*id, which)) {
                        let record = self.record(names, here, id);
                        if told.life.is_half_of(record.life()) && told.says(&record) {
                            *all.known.get_mut(id) = Seen::Yes;
                        }
                    }
                }
                // SOURCE: RFC 6762, 6: it is what the asker would say, if the name were his.
                Section::Authorities => match which {
                    Which::Host => {
                        let ours = self.record(names, here, Id::Address);
                        all.host.sees(&told, &ours, None);
                    }
                    Which::Service(at) => at.slot(&mut all.services).sees(
                        &told,
                        &self.record(names, here, Id::Texts(at)),
                        Some(&self.record(names, here, Id::At(at))),
                    ),
                    Which::EveryKind | Which::Kind(_) => {}
                },
                Section::Additionals => {}
            }
        }
        all
    }

    /// Another asks for a name that we ask for at this time. Whose records are the later ones has it.
    ///
    /// SOURCE: RFC 6762, 8.2 and 8.2.1.
    fn gives_way(&mut self, now: Instant, gathered: &Gathered<SERVICES>) {
        for service in every_name() {
            let ours = match service {
                Some(_) => Ours::Two,
                None => Ours::One,
            };
            if self.named(service).is_asked_for() && gathered.theirs(service).are_later(ours) {
                self.named_mut(service).claim = asks_at(now.saturating_add(GIVES_WAY));
            }
        }
    }

    /// One who waits for records says that he knows some, behind his question.
    ///
    /// SOURCE: RFC 6762, 7.2.
    fn knows(&mut self, from: Ipv4Address, gathered: &Gathered<SERVICES>) {
        for id in Id::every().filter(|id| gathered.known.get(*id) == Seen::Yes) {
            let said = self.said.get_mut(id);
            if matches!(said.owed, Some((_, Why::Answers(Waits::One(who)))) if who == from) {
                said.owed = None;
            }
        }
    }

    /// Answer the questions of `message`: some to the group and later, and some to the asker at once.
    ///
    /// DEPARTURE: RFC 6762, 6 with 5.4, has an answer wait by chance to one asker too where others may answer him, a SHOULD.
    /// Here one to him alone goes at once: what waits is a record for the group, and nothing is kept of who asked what.
    ///
    /// DEPARTURE: RFC 6762, 6.7, a MUST, has who asks from another port answered at his address. Here he is not where that is
    /// of another network: whoever is on the link could have us send to any address. The owner's word, 2027-01-02.
    fn answers(
        &mut self,
        now: Instant,
        here: Here,
        (from, alone): (To, Alone),
        (message, names, gathered): (&Message<'_>, &Names<SERVICES>, &Gathered<SERVICES>),
        into: &mut [u8],
    ) -> Option<Out> {
        if from.port != PORT && alone == Alone::Never {
            return None;
        }
        let waits = self.waits(message);
        let (mut parts, mut defends) = (Each::of(In::Not), false);
        for id in Id::every() {
            let Some(asked) = gathered.asked.get(id) else {
                continue;
            };
            if gathered.known.get(id) == Seen::Yes {
                continue;
            }
            let record = self.record(names, here, id);
            let said = self.said.get(id);
            let goes = if from.port != PORT {
                // SOURCE: RFC 6762, 6.7: who asks from another port is no host of multicast DNS.
                Goes::Alone
            } else if record.whose() == Whose::Own && gathered.theirs(id.service()).any() {
                // SOURCE: RFC 6762, 6 and 8.1: at once, as the other has the name in 750 ms; and so that our defending is no
                // louder than each 250 ms, whoever asks.
                let last = self.named(id.service()).defended;
                let again = last.map(|last| last.saturating_add(DEFENDED_EACH));
                if alone.may(asked) && again.is_none_or(|again| again <= now) {
                    Goes::Defending
                } else {
                    Goes::ToTheGroup(now, Why::Defends)
                }
            } else {
                // SOURCE: RFC 6762, 5.4: where the group had it of late.
                let quarter = record.life().span().divided::<4>();
                let of_late = said.again(quarter).is_some_and(|until| now < until);
                if alone.may(asked) && of_late && message.more() == More::Nothing {
                    Goes::Alone
                } else {
                    let wait = match record.whose() {
                        Whose::Own => waits.own,
                        Whose::Shared => waits.shared,
                    };
                    let why = Why::Answers(Waits::One(from.address));
                    Goes::ToTheGroup(now.saturating_add(wait), why)
                }
            };
            match goes {
                Goes::Alone | Goes::Defending => *parts.get_mut(id) = In::Answers,
                Goes::ToTheGroup(at, why) => self.said.get_mut(id).owe(at, why),
            }
            defends = defends || goes == Goes::Defending;
        }
        if Id::every().all(|id| parts.get(id) == In::Not) {
            return None;
        }
        if defends {
            for service in every_name() {
                let of_it = Id::every().filter(|id| id.service() == service);
                let mut own =
                    of_it.filter(|id| matches!(id, Id::Address | Id::At(_) | Id::Texts(_)));
                if gathered.theirs(service).any() && own.any(|id| parts.get(id) == In::Answers) {
                    self.named_mut(service).defended = Some(now);
                }
            }
        }
        self.to_one(here, names, from, message, &mut parts, into)
    }

    /// Write the answers of `parts` to the one who asked by `message`, and what he is likely to ask next. One who is no host of
    /// multicast DNS has his questions again.
    fn to_one(
        &self,
        here: Here,
        names: &Names<SERVICES>,
        to: To,
        message: &Message<'_>,
        parts: &mut Each<In, SERVICES>,
        into: &mut [u8],
    ) -> Option<Out> {
        let readers = if to.port == PORT {
            Readers::Hosts
        } else {
            Readers::OneWhoAsked(message.id())
        };
        let mut letter = Letter::begin(into, readers).ok()?;
        if to.port != PORT {
            for asked in message.questions() {
                letter.repeat(&asked).ok()?;
            }
        }
        for id in Id::every().filter(|id| parts.get(*id) == In::Answers) {
            let record = self.record(names, here, id);
            // What has no room he asks for again.
            if letter
                .tell(Section::Answers, &record, record.life())
                .is_err()
            {
                break;
            }
        }
        self.beside(names, here, parts, &mut letter, |_| true);
        let length = letter.finish(Purpose::Tells);
        Some(Out {
            to: Some(to),
            length,
        })
    }

    /// How long the answers to `message` wait. All that wait by chance have one time, so that they go in one message.
    ///
    /// SOURCE: RFC 6762, 6, 6.3 and 7.2.
    fn waits(&mut self, message: &Message<'_>) -> AnswersWait {
        let mut by_chance = |(least, more): (Duration, Duration)| {
            Duration::saturating_add(least, self.chance.within(more))
        };
        if message.more() == More::Follows {
            let wait = by_chance(FOLLOWED);
            return AnswersWait {
                own: wait,
                shared: wait,
            };
        }
        let shared = by_chance(SHARED);
        let own = match message.questions().nth(1) {
            Some(_) => shared,
            None => Duration::ZERO,
        };
        AnswersWait { own, shared }
    }

    /// Whether the record `id` is one that we may tell now: its name is ours, and it speaks for its kind alone.
    #[inline(never)]
    fn has(&self, id: Id<SERVICES>) -> bool {
        let speaks = match id {
            Id::Kind(at) => self.found.is_first(at),
            _ => true,
        };
        speaks && self.named(id.service()).is_ours()
    }

    fn named(&self, service: Option<Index<SERVICES>>) -> &Named {
        service.map_or(&self.host, |at| at.entry(&self.services))
    }

    fn named_mut(&mut self, service: Option<Index<SERVICES>>) -> &mut Named {
        match service {
            Some(at) => at.slot(&mut self.services),
            None => &mut self.host,
        }
    }

    fn names(&self) -> Names<SERVICES> {
        Names {
            host: self.found.host(self.host.number),
            services: Index::array()
                .map(|at: Index<SERVICES>| self.found.service(at, at.entry(&self.services).number)),
        }
    }

    /// All our names, to be compared with.
    fn sought<'n>(&'n self, names: &'n Names<SERVICES>) -> AllSought<'n, SERVICES> {
        AllSought {
            host: Sought::of(self.name(names, None)),
            every_kind: Sought::of(LocalName::EveryKind),
            services: Index::array().map(|at| Sought::of(self.name(names, Some(at)))),
            kinds: Index::array().map(|at: Index<SERVICES>| {
                let kind = LocalName::Kind(at.entry(&self.found.services).kind);
                if self.found.is_first(at) {
                    KindSought::Of(Sought::of(kind))
                } else {
                    KindSought::AsBefore
                }
            }),
        }
    }

    /// Whether the record `id` is of the name `which`.
    #[inline(never)]
    fn is_of(&self, id: Id<SERVICES>, which: Which<SERVICES>) -> bool {
        let kind = |at: Index<SERVICES>| at.entry(&self.found.services).kind;
        match which {
            Which::Host => id.service().is_none(),
            Which::EveryKind => matches!(id, Id::Kind(_)),
            Which::Service(at) => id.service() == Some(at) && !id.is_shared(),
            Which::Kind(at) => matches!(id, Id::There(of) if kind(of).is(kind(at))),
        }
    }

    /// The name of `service`, or the host's.
    fn name<'n>(
        &'n self,
        names: &'n Names<SERVICES>,
        service: Option<Index<SERVICES>>,
    ) -> LocalName<'n> {
        match service {
            Some(at) => {
                let label = at.entry(&names.services).label();
                LocalName::Service(label, at.entry(&self.found.services).kind)
            }
            None => LocalName::Host(names.host.label()),
        }
    }

    /// The record `id` as it is now.
    #[inline(never)]
    fn record<'n>(
        &'n self,
        names: &'n Names<SERVICES>,
        here: Here,
        id: Id<SERVICES>,
    ) -> Record<'n> {
        let name = self.name(names, id.service());
        let of = |at: Index<SERVICES>| at.entry(&self.found.services);
        let (name, data) = match id {
            Id::Address => (name, Data::Address(here.address)),
            Id::HostOnly => (name, Data::Only(Only::Address)),
            Id::There(at) => (LocalName::Kind(of(at).kind), Data::There(name)),
            Id::At(at) => {
                let host = names.host.label();
                let port = of(at).port;
                (name, Data::At { host, port })
            }
            Id::Texts(at) => (name, Data::Texts(of(at).texts)),
            Id::ServiceOnly(_) => (name, Data::Only(Only::Service)),
            Id::Kind(at) => {
                let kind = LocalName::Kind(of(at).kind);
                (LocalName::EveryKind, Data::There(kind))
            }
        };
        Record { name, data }
    }
}

/// How long answers wait: of records that are ours alone, and of those that others have too.
#[derive(Clone, Copy, Debug)]
struct AnswersWait {
    own: Duration,
    shared: Duration,
}

/// What moving a name on leaves to be asked.
enum Asks<const SERVICES: usize> {
    /// Whose the name of this service is, or the host's.
    For(Option<Index<SERVICES>>),
    Nothing,
}

/// Which questions of a message may be answered to the asker alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Alone {
    Never,
    /// Those that ask for it.
    WhereAsked,
    /// Each: they came to us alone (RFC 6762, 5.5).
    Each,
}

impl Alone {
    const fn may(self, asked: Answer) -> bool {
        match self {
            Self::Never => false,
            Self::WhereAsked => matches!(asked, Answer::ToTheAsker),
            Self::Each => true,
        }
    }
}

/// A claim that asks from the first on, at `at`.
const fn asks_at(at: Instant) -> Claim {
    Claim::Asks {
        times: Times::Never,
        at,
    }
}

/// The host's name, and then each service's.
fn every_name<const SERVICES: usize>() -> impl Iterator<Item = Option<Index<SERVICES>>> {
    core::iter::once(None).chain(Index::every().map(Some))
}

/// What is ours alone of a name, by its kind: what stands beside the question for it (RFC 6762, 8.2.1).
fn wanted<const SERVICES: usize>(
    service: Option<Index<SERVICES>>,
) -> impl Iterator<Item = Id<SERVICES>> {
    let of_it = match service {
        Some(at) => [Some(Id::Texts(at)), Some(Id::At(at))],
        None => [Some(Id::Address), None],
    };
    of_it.into_iter().flatten()
}

#[cfg(test)]
mod tests;
