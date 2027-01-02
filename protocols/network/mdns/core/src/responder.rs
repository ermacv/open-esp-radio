//! The machine: whose names are whose, and what is said of ours.
//!
//! **Each name is claimed by itself**, the host's and each service's: it is asked for three times, told twice, and then it
//! stands until another says that it is his. What a name has is told by its records, and each record remembers when the group
//! had it last and whether it is owed. So however many ask, a record goes to the group once a second (RFC 6762, 6).

use core::cmp::Ordering;
use core::mem::MaybeUninit;

use oer_portable_memory_placement::Occupied;
use oer_portable_time_chance::Chance;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Index;
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::dns::multicast::{
    Answer, Asked, Data, Full, KeptLabel, LONGEST, Letter, Life, LocalName, Message, More, Only,
    PORT, Purpose, Readers, Record, Section, Told, Whose,
};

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
        let of = |at| {
            [
                Self::There(at),
                Self::At(at),
                Self::Texts(at),
                Self::ServiceOnly(at),
                Self::Kind(at),
            ]
        };
        [Self::Address, Self::HostOnly]
            .into_iter()
            .chain(Index::every().flat_map(of))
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
    /// front of `into`.
    ///
    /// # Errors
    /// [`NoRoom`]: nothing changed.
    pub fn input(
        &mut self,
        now: Instant,
        (from, came): (To, Came),
        octets: &[u8],
        into: &mut [u8],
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
                    self.hears(now, here, &message);
                }
                Ok(None)
            }
            Purpose::Asks => {
                self.gives_way(now, here, &message);
                self.knows(here, from.address, &message);
                let alone = match (is_near, came) {
                    (true, Came::ToUs) => Alone::Each,
                    (true, Came::ToTheGroup) => Alone::WhereAsked,
                    (false, _) => Alone::Never,
                };
                Ok(self.answers(now, here, (from, alone), &message, into))
            }
        }
    }

    /// Another says what it has.
    fn hears(&mut self, now: Instant, here: Here, message: &Message<'_>) {
        let names = self.names();
        for told in message.records().filter(|told| told.life != Life::GONE) {
            for service in every_name() {
                if !told.is_of(self.name(&names, service)) {
                    continue;
                }
                let of_it = || Id::every().filter(move |id| id.service() == service);
                let as_ours = of_it().any(|id| told.says(&self.record(&names, here, id)));
                let another = of_it().any(|id| {
                    let record = self.record(&names, here, id);
                    !id.is_of_nothing() && record.whose() == Whose::Own && told.is_about(&record)
                });
                let named = self.named(service);
                let claim = if as_ours {
                    continue;
                } else if named.is_asked_for() {
                    // SOURCE: RFC 6762, 8.1: any record of the name, of whatever kind, is another's who has it.
                    let next = named.number.next();
                    self.named_mut(service).number = next;
                    asks_at(now.saturating_add(TAKEN))
                } else if named.is_ours() && another {
                    // SOURCE: RFC 6762, 9: the name is asked for again, and who has it then keeps it.
                    asks_at(now.saturating_add(self.chance.within(ASKS_EACH)))
                } else {
                    continue;
                };
                self.named_mut(service).claim = claim;
                for id in Id::every().filter(|id| id.service() == service) {
                    self.said.get_mut(id).owed = None;
                }
                self.changed();
                // Its name is another now, or its records are no answer: the rest of the message is of the one before.
                return;
            }
            // SOURCE: RFC 6762, 7.4: another said it for us.
            for id in Id::every() {
                let record = self.record(&names, here, id);
                if self.has(id) && told.life >= record.life() && told.says(&record) {
                    self.said.get_mut(id).went(now);
                }
            }
        }
    }

    /// Another asks for a name that we ask for at this time. Whose records are the later ones has it.
    ///
    /// SOURCE: RFC 6762, 8.2 and 8.2.1.
    fn gives_way(&mut self, now: Instant, here: Here, message: &Message<'_>) {
        let names = self.names();
        for service in every_name() {
            if !self.named(service).is_asked_for() {
                continue;
            }
            let name = self.name(&names, service);
            let wants = || {
                let records = message.records();
                records.filter(|told| told.section == Section::Authorities && told.is_of(name))
            };
            let ours = wanted(service).map(|id| self.record(&names, here, id));
            if stand(wants, ours) == Ordering::Greater {
                self.named_mut(service).claim = asks_at(now.saturating_add(GIVES_WAY));
            }
        }
    }

    /// One who waits for a record says that he knows it, behind his question.
    ///
    /// SOURCE: RFC 6762, 7.2.
    fn knows(&mut self, here: Here, from: Ipv4Address, message: &Message<'_>) {
        if message.questions().next().is_some() {
            return;
        }
        let names = self.names();
        for id in Id::every() {
            let waits = matches!(self.said.get(id).owed, Some((_, Why::Answers(Waits::One(who)))) if who == from);
            if waits && is_known(message, &self.record(&names, here, id)) {
                self.said.get_mut(id).owed = None;
            }
        }
    }

    /// Answer the questions of `message`: some to the group and later, and some to the asker at once.
    ///
    /// DEPARTURE: RFC 6762, 6 with 5.4, has an answer wait by chance to one asker too where others may answer him, a SHOULD.
    /// Here one to him alone goes at once: what waits is a record for the group, and nothing is kept of who asked what.
    fn answers(
        &mut self,
        now: Instant,
        here: Here,
        (from, alone): (To, Alone),
        message: &Message<'_>,
        into: &mut [u8],
    ) -> Option<Out> {
        let names = self.names();
        let waits = self.waits(message);
        let (mut parts, mut defends) = (Each::of(In::Not), false);
        for id in Id::every() {
            let Some(asked) = self.asks_for(&names, here, id, message) else {
                continue;
            };
            let record = self.record(&names, here, id);
            if is_known(message, &record) {
                continue;
            }
            let said = self.said.get(id);
            let goes = if from.port != PORT {
                // SOURCE: RFC 6762, 6.7: who asks from another port is no host of multicast DNS.
                Goes::Alone
            } else if record.whose() == Whose::Own
                && is_wanted(message, self.name(&names, id.service()))
            {
                // SOURCE: RFC 6762, 6 and 8.1: at once, as the other has the name in 750 ms; and so that our defending is no
                // louder than each 250 ms, whoever asks.
                let last = self.named(id.service()).defended;
                let again = last.map(|last| last.saturating_add(DEFENDED_EACH));
                if alone.may(asked.answer) && again.is_none_or(|again| again <= now) {
                    Goes::Defending
                } else {
                    Goes::ToTheGroup(now, Why::Defends)
                }
            } else {
                // SOURCE: RFC 6762, 5.4: where the group had it of late.
                let quarter = record.life().span().divided::<4>();
                let of_late = said.again(quarter).is_some_and(|until| now < until);
                if alone.may(asked.answer) && of_late && message.more() == More::Nothing {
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
                if is_wanted(message, self.name(&names, service))
                    && own.any(|id| parts.get(id) == In::Answers)
                {
                    self.named_mut(service).defended = Some(now);
                }
            }
        }
        self.to_one(here, &names, from, message, &mut parts, into)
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

    /// The question of `message` that the record `id` answers, if its name is ours. What says that there is nothing answers
    /// where no other record does.
    ///
    /// SOURCE: RFC 6762, 6 and 6.1.
    fn asks_for<'m>(
        &self,
        names: &Names<SERVICES>,
        here: Here,
        id: Id<SERVICES>,
        message: &Message<'m>,
    ) -> Option<Asked<'m>> {
        if !self.has(id) {
            return None;
        }
        let answers = |asked: &Asked<'_>, id| asked.is_answered_by(&self.record(names, here, id));
        message.questions().find(|asked| {
            if !id.is_of_nothing() {
                return answers(asked, id);
            }
            let mut others = Id::every().filter(|other| other.service() == id.service());
            asked.names(self.name(names, id.service()))
                && !others.any(|other| !other.is_of_nothing() && answers(asked, other))
        })
    }

    /// Whether the record `id` is one that we may tell now: its name is ours, and it speaks for its kind alone.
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

/// Whether the asker of `message` would have `name`: it says what it would tell of it. SOURCE: RFC 6762, 6.
fn is_wanted(message: &Message<'_>, name: LocalName<'_>) -> bool {
    message
        .records()
        .any(|told| told.section == Section::Authorities && told.is_of(name))
}

/// Whether the asker of `message` knows `record`. SOURCE: RFC 6762, 7.1.
fn is_known(message: &Message<'_>, record: &Record<'_>) -> bool {
    message.records().any(|told| {
        told.section == Section::Answers && told.life.is_half_of(record.life()) && told.says(record)
    })
}

/// How the records of another, `theirs`, stand to `ours`, both by their order: the first that differ say it, and else who
/// has one more. Of another who says none there is nothing to compare.
///
/// SOURCE: RFC 6762, 8.2.1.
fn stand<'o, 't, I: Iterator<Item = Told<'t>>>(
    theirs: impl Fn() -> I,
    ours: impl Iterator<Item = Record<'o>>,
) -> Ordering {
    if theirs().next().is_none() {
        return Ordering::Less;
    }
    let mut last: Option<Record<'o>> = None;
    for record in ours {
        // Of theirs that are behind the last one of ours the first.
        let behind = || {
            theirs()
                .filter(|told| last.is_none_or(|last| told.stands_to(&last) == Ordering::Greater))
        };
        if behind().any(|told| told.stands_to(&record) == Ordering::Less) {
            return Ordering::Less;
        }
        if !behind().any(|told| told.stands_to(&record) == Ordering::Equal) {
            return match behind().next() {
                Some(_) => Ordering::Greater,
                None => Ordering::Less,
            };
        }
        last = Some(record);
    }
    let more =
        theirs().any(|told| last.is_some_and(|last| told.stands_to(&last) == Ordering::Greater));
    if more {
        Ordering::Greater
    } else {
        Ordering::Equal
    }
}

#[cfg(test)]
mod tests;
