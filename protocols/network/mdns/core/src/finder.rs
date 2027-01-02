//! Looking for others: where a host is, which services of a kind there are, and where one of them is.
//!
//! **One question at a time**, and nothing is kept behind it. What is asked and what was found lie in [`Notes`], which go to
//! the [`Finder`] with the question and come back with its end. It hears the messages of the responder's one reading, record by
//! record ([`Listens`]).

use core::ops::ControlFlow;

use oer_portable_time_chance::Chance;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::dns::multicast::{
    Asked, Data, Digest, KeptKind, KeptLabel, LONGEST, Label, Letter, Life, LocalName, LooksFor,
    More, Purpose, Readers, Record, Section, ServiceKind, Sought, There, Told,
};
use oer_protocols_network_wire::dns::{KeptName, Name};

use crate::responder::{Here, NoRoom, Out};

/// Before the first question of a series, the least and what chance adds. SOURCE: RFC 6762, 5.2.
const FIRST: (Duration, Duration) = (Duration::from_millis(20), Duration::from_millis(100));
/// From the first question to the second; from there to the third it is twice that. SOURCE: RFC 6762, 5.2.
const SECOND: Duration = Duration::from_secs(1);
const THIRD: Duration = Duration::from_secs(2);
/// How long the last question has for its answers.
const LAST: Duration = Duration::from_secs(1);

/// The addresses that are kept of a host.
const ADDRESSES: usize = 4;
/// A name of a list: its label, behind an octet that says how long it is.
const ENTRY: usize = 64;
/// The octets of texts that are kept of a service. SOURCE: RFC 6763, 6.2, which has no service say more.
const TEXTS: usize = 400;
/// As many names fit one message beside the question for them, as what its asker knows.
const MOST: usize = 18;

/// Whether all that was told is there.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rest {
    None,
    /// There was more than is kept.
    Some,
}

/// Why nothing was found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotFound {
    /// The host is there, and has no address of IPv4.
    NoAddress,
    /// Nobody answered, or not whole.
    Silent,
}

/// Where a service is.
#[derive(Clone, Copy, Debug)]
pub enum Host<'a> {
    /// On this host of the local network, its name without `.local`.
    Local(Label<'a>, Ipv4Address),
    /// On a host of another name, whose address a server of DNS is asked for.
    Elsewhere(Name<'a>),
}

/// A name of the list.
#[derive(Clone, Copy, Debug)]
struct Mark {
    digest: Digest,
    life: Life,
    compared: Compared,
}

/// Whether a name of the message that is read was compared with this one of the list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Compared {
    No,
    Yes,
}

/// The names of a list, which lie in the room in the same order.
#[derive(Debug)]
struct List<const FOUND: usize> {
    marks: [Mark; FOUND],
    held: Length<FOUND>,
    rest: Rest,
}

/// What is known of where a service is.
#[derive(Clone, Copy, Debug)]
enum Place {
    Nowhere,
    Local {
        host: KeptLabel,
        digest: Digest,
        port: u16,
    },
    /// By the name that lies in the notes.
    Elsewhere {
        port: u16,
    },
}

/// What is known of its texts, which lie in the room.
#[derive(Clone, Copy, Debug)]
enum TextsAre {
    Unsaid,
    Said(Length<TEXTS>, Rest),
}

/// What is sought, and what is known of it beside its addresses.
#[derive(Debug)]
enum Seeks<const FOUND: usize> {
    Host,
    Kind(List<FOUND>),
    Service(Place, TextsAre),
}

/// The memory of a question and of what was found, `FOUND` names of services at the most.
#[derive(Debug)]
pub struct Notes<'m, const FOUND: usize> {
    /// The host's or the service's name.
    label: KeptLabel,
    kind: KeptKind,
    seeks: Seeks<FOUND>,
    addresses: [Ipv4Address; ADDRESSES],
    count: Length<ADDRESSES>,
    elsewhere: KeptName,
    /// The names of a list, or the texts of a service.
    room: &'m mut [[u8; ENTRY]; FOUND],
}

/// The room of [`Notes`].
pub type Room<const FOUND: usize> = [[u8; ENTRY]; FOUND];

impl<'m, const FOUND: usize> Notes<'m, FOUND> {
    /// With no question, over `room`. So many names as `FOUND` go beside a question, and a service's texts have the same room:
    /// it is 7 to 18.
    pub const fn over(room: &'m mut Room<FOUND>, label: KeptLabel, kind: KeptKind) -> Self {
        const {
            if FOUND > MOST || FOUND.saturating_mul(ENTRY) < TEXTS {
                panic!("a list holds 7 to 18 names");
            }
        }
        Self {
            label,
            kind,
            seeks: Seeks::Host,
            addresses: [Ipv4Address::UNSPECIFIED; ADDRESSES],
            count: Length::ZERO,
            elsewhere: KeptName::NONE,
            room,
        }
    }

    /// Ask where `host` is.
    pub fn host_of(&mut self, host: Label<'_>) {
        self.label = KeptLabel::of(host);
        self.seeks = Seeks::Host;
    }

    /// Ask which services of `kind` there are.
    pub fn services_of(&mut self, kind: ServiceKind<'_>) {
        self.kind = KeptKind::of(kind);
        self.seeks = Seeks::Kind(List {
            marks: [Mark {
                digest: Digest::EMPTY,
                life: Life::GONE,
                compared: Compared::No,
            }; FOUND],
            held: Length::ZERO,
            rest: Rest::None,
        });
    }

    /// Ask where the service `instance` of `kind` is.
    pub fn service_of(&mut self, instance: Label<'_>, kind: ServiceKind<'_>) {
        self.label = KeptLabel::of(instance);
        self.kind = KeptKind::of(kind);
        self.seeks = Seeks::Service(Place::Nowhere, TextsAre::Unsaid);
    }

    /// Nothing is found yet.
    fn begins(&mut self) {
        self.count = Length::ZERO;
        match &mut self.seeks {
            Seeks::Host => {}
            Seeks::Kind(list) => (list.held, list.rest) = (Length::ZERO, Rest::None),
            Seeks::Service(place, texts) => {
                (*place, *texts) = (Place::Nowhere, TextsAre::Unsaid);
            }
        }
    }

    /// The name that is asked for first.
    fn name(&self) -> LocalName<'_> {
        match self.seeks {
            Seeks::Host => LocalName::Host(self.label.label()),
            Seeks::Kind(_) => LocalName::Kind(self.kind.kind()),
            Seeks::Service(..) => LocalName::Service(self.label.label(), self.kind.kind()),
        }
    }

    /// The addresses of the host that was asked for.
    #[must_use]
    pub fn addresses(&self) -> &[Ipv4Address] {
        self.count.prefix(&self.addresses)
    }

    /// The names of the services that were found, each without its kind, and whether there were more.
    pub fn services(&self) -> (impl Iterator<Item = Label<'_>> + Clone, Rest) {
        let (held, rest) = match &self.seeks {
            Seeks::Kind(list) => (list.held, list.rest),
            Seeks::Host | Seeks::Service(..) => (Length::ZERO, Rest::None),
        };
        (held.prefix(self.room).iter().filter_map(entry), rest)
    }

    /// Where the service is that was asked for, and its port. `None`: that is not known.
    #[must_use]
    pub fn place(&self) -> Option<(Host<'_>, u16)> {
        match &self.seeks {
            Seeks::Service(Place::Local { host, port, .. }, _) => {
                let address = self.addresses().first()?;
                Some((Host::Local(host.label(), *address), *port))
            }
            Seeks::Service(Place::Elsewhere { port }, _) => {
                Some((Host::Elsewhere(self.elsewhere.name()), *port))
            }
            _ => None,
        }
    }

    /// Its texts, and whether all of them are there.
    pub fn texts(&self) -> (impl Iterator<Item = &[u8]> + Clone, Rest) {
        let (length, rest) = match self.seeks {
            Seeks::Service(_, TextsAre::Said(length, rest)) => (length.get(), rest),
            _ => (0, Rest::None),
        };
        let texts = self.room.as_flattened().get(..length).unwrap_or(&[]);
        // One that is empty says nothing (RFC 6763, 6.1).
        let all = each(texts).map(|(text, _)| text);
        (all.filter(|text| !text.is_empty()), rest)
    }
}

/// Of `texts`, each behind its length, each with what is behind it. A last one that is cut is none.
fn each(mut texts: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> + Clone {
    core::iter::from_fn(move || {
        let (length, rest) = texts.split_first()?;
        let (text, behind) = rest.split_at_checked(usize::from(*length))?;
        texts = behind;
        Some((text, behind))
    })
}

fn entry(entry: &[u8; ENTRY]) -> Option<Label<'_>> {
    let [length, label @ ..] = entry;
    Label::new(label.get(..usize::from(*length))?)
}

/// How often a question went.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Times {
    Never,
    Once,
    Twice,
    Thrice,
}

/// What a question waits for.
#[derive(Clone, Copy, Debug)]
enum When {
    /// An address of our own.
    Here,
    /// At `at` it goes, or the last one had its time.
    At(Times, Instant),
    /// It has its end.
    Over(Result<(), NotFound>),
}

/// Whether another asked our question in the message that is read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Heard {
    No,
    Ours,
    /// He, or somebody, knows what we do not: some answers will not come for him.
    KnowsMore,
}

/// Whether a name of the message that is read was compared in whole with the one that is sought, and was it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Named {
    No,
    Yes,
}

/// Whether the message that is read said the host of the service that is sought.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HostIs {
    AsBefore,
    New,
}

/// A question that goes on.
#[derive(Debug)]
struct Look<'m, const FOUND: usize> {
    notes: &'m mut Notes<'m, FOUND>,
    /// Of the name that is asked for first.
    digest: Digest,
    when: When,
    heard: Heard,
    named: Named,
    host: HostIs,
}

#[derive(Debug)]
enum Stands<'m, const FOUND: usize> {
    Rests,
    Looks(Look<'m, FOUND>),
}

/// The machine that looks for others.
#[derive(Debug)]
pub struct Finder<'m, const FOUND: usize> {
    stands: Stands<'m, FOUND>,
    here: Option<Here>,
    chance: Chance,
}

/// What a step did.
#[derive(Debug)]
pub enum Does<'m, const FOUND: usize> {
    /// Nothing is due.
    Nothing,
    /// A message goes, to the group.
    Goes(Out),
    /// The question has its end, and its notes are given back with what was found.
    Ended(&'m mut Notes<'m, FOUND>, Result<(), NotFound>),
}

/// Who hears the messages that the responder reads, in the one pass over each. Nothing of it is called where a message is not
/// for this host's reading.
pub trait Listens {
    /// A message begins.
    fn begins(&mut self);
    /// A host told this record in an answer. `Break`: it was made to cost, and the message is read no further.
    fn told(&mut self, told: &Told<'_>) -> ControlFlow<()>;
    /// Another asks this.
    fn asked(&mut self, asked: &Asked<'_>);
    /// And knows this already.
    fn known(&mut self, told: &Told<'_>);
    /// The message was read. `more`: what its asker knows follows in another.
    fn over(&mut self, now: Instant, more: More);
}

/// Nobody: a host that looks for no others.
#[derive(Clone, Copy, Debug)]
pub struct Nobody;

impl Listens for Nobody {
    fn begins(&mut self) {}
    fn told(&mut self, _: &Told<'_>) -> ControlFlow<()> {
        ControlFlow::Continue(())
    }
    fn asked(&mut self, _: &Asked<'_>) {}
    fn known(&mut self, _: &Told<'_>) {}
    fn over(&mut self, _: Instant, _: More) {}
}

impl<'m, const FOUND: usize> Finder<'m, FOUND> {
    /// With no question. Two that begin with one `seed` ask at one time.
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self {
            stands: Stands::Rests,
            here: None,
            chance: Chance::of(seed),
        }
    }

    /// Whether it has no question.
    #[must_use]
    pub const fn rests(&self) -> bool {
        matches!(self.stands, Stands::Rests)
    }

    fn series(&mut self, now: Instant) -> When {
        let (least, more) = FIRST;
        let wait = least.saturating_add(self.chance.within(more));
        When::At(Times::Never, now.saturating_add(wait))
    }

    /// The host is `here` from `now` on, or nowhere. A question begins anew, for the neighbors may be others.
    pub fn here(&mut self, now: Instant, here: Option<Here>) {
        self.here = here;
        let when = if here.is_some() {
            self.series(now)
        } else {
            When::Here
        };
        if let Stands::Looks(look) = &mut self.stands {
            look.when = when;
            look.notes.begins();
        }
    }

    /// Ask what is in `notes`. They come back with the answer, or as they are [taken](Self::gives_up).
    ///
    /// # Errors
    /// It has a question, and the notes are their owner's.
    pub fn asks(
        &mut self,
        now: Instant,
        notes: &'m mut Notes<'m, FOUND>,
    ) -> Result<(), &'m mut Notes<'m, FOUND>> {
        if !self.rests() {
            return Err(notes);
        }
        notes.begins();
        let when = if self.here.is_some() {
            self.series(now)
        } else {
            When::Here
        };
        self.stands = Stands::Looks(Look {
            digest: Sought::of(notes.name()).digest(),
            notes,
            when,
            heard: Heard::No,
            named: Named::No,
            host: HostIs::AsBefore,
        });
        Ok(())
    }

    /// Nobody waits for the answer: the notes, if it had a question.
    pub fn gives_up(&mut self) -> Option<&'m mut Notes<'m, FOUND>> {
        match core::mem::replace(&mut self.stands, Stands::Rests) {
            Stands::Rests => None,
            Stands::Looks(look) => Some(look.notes),
        }
    }

    /// When [`Self::step`] has something to do, if nothing comes before.
    #[must_use]
    pub const fn deadline(&self) -> Option<Instant> {
        match &self.stands {
            Stands::Looks(Look {
                when: When::At(_, at),
                ..
            }) => Some(*at),
            _ => None,
        }
    }

    /// Do what is due at `now`, a message written to the front of `into`. `own` is this host's name: it is asked of nobody.
    ///
    /// # Errors
    /// [`NoRoom`]: nothing changed.
    pub fn step(
        &mut self,
        now: Instant,
        own: Label<'_>,
        into: &mut [u8],
    ) -> Result<Does<'m, FOUND>, NoRoom> {
        if into.len() < LONGEST {
            return Err(NoRoom);
        }
        let (Stands::Looks(look), Some(here)) = (&mut self.stands, self.here) else {
            return Ok(Does::Nothing);
        };
        if let When::At(times, at) = look.when
            && at <= now
        {
            let next = match times {
                Times::Never if look.is_for(own) => {
                    look.notes.found(here.address);
                    When::Over(Ok(()))
                }
                Times::Thrice => When::Over(look.ends()),
                Times::Never | Times::Once | Times::Twice => behind(times, now),
            };
            look.when = next;
            if let When::At(..) = next {
                // All that is asked at once fits, so the room was there.
                let length = look.notes.question(into).ok_or(NoRoom)?;
                return Ok(Does::Goes(Out { to: None, length }));
            }
        }
        let When::Over(end) = look.when else {
            return Ok(Does::Nothing);
        };
        Ok(match self.gives_up() {
            Some(notes) => Does::Ended(notes, end),
            None => Does::Nothing,
        })
    }
}

/// What follows a question that went for the `times` and first time at `at`.
const fn behind(times: Times, at: Instant) -> When {
    match times {
        Times::Never => When::At(Times::Once, at.saturating_add(SECOND)),
        Times::Once => When::At(Times::Twice, at.saturating_add(THIRD)),
        Times::Twice | Times::Thrice => When::At(Times::Thrice, at.saturating_add(LAST)),
    }
}

impl<const FOUND: usize> Notes<'_, FOUND> {
    /// What is not known yet, asked for, with what is known beside it.
    fn question(&self, into: &mut [u8]) -> Option<usize> {
        let mut letter = Letter::begin(into, Readers::Hosts).ok()?;
        let name = self.name();
        match &self.seeks {
            Seeks::Host => letter.look_for(name, LooksFor::Address).ok()?,
            Seeks::Kind(list) => {
                letter.look_for(name, LooksFor::There).ok()?;
                let marks = list.held.prefix(&list.marks);
                for (mark, label) in marks.iter().zip(self.services().0) {
                    let data = Data::There(LocalName::Service(label, self.kind.kind()));
                    letter
                        .tell(Section::Answers, &Record { name, data }, mark.life)
                        .ok()?;
                }
            }
            Seeks::Service(place, texts) => {
                match place {
                    Place::Nowhere => letter.look_for(name, LooksFor::Place).ok()?,
                    Place::Local { host, .. } if self.count == Length::ZERO => {
                        let host = LocalName::Host(host.label());
                        letter.look_for(host, LooksFor::Address).ok()?;
                    }
                    Place::Local { .. } | Place::Elsewhere { .. } => {}
                }
                if let TextsAre::Unsaid = texts {
                    letter.look_for(name, LooksFor::Texts).ok()?;
                }
            }
        }
        Some(letter.finish(Purpose::Asks))
    }

    /// An address of the host. What is beyond the room for them is not kept.
    fn found(&mut self, address: Ipv4Address) {
        if let Some(place) = self.addresses.get_mut(self.count.get()) {
            *place = address;
            self.count = self.count.increment();
        }
    }

    /// Whether `told` may say an address that is not known yet.
    fn is_news(&self, told: &Told<'_>) -> Option<Ipv4Address> {
        let address = told.address()?;
        let known = self.addresses();
        (known.len() < ADDRESSES && !known.contains(&address)).then_some(address)
    }

    /// Take the texts that a service says: those that are whole, as far as there is room.
    fn says(&mut self, texts: &[u8]) -> TextsAre {
        let fits = texts.get(..TEXTS).unwrap_or(texts);
        let left = each(fits).last().map_or(fits.len(), |(_, rest)| rest.len());
        let length = Length::<TEXTS>::clamped(fits.len().saturating_sub(left));
        let room = self.room.as_flattened_mut();
        for (place, octet) in room.iter_mut().zip(texts).take(length.get()) {
            *place = *octet;
        }
        let whole = length.get() == texts.len();
        TextsAre::Said(length, if whole { Rest::None } else { Rest::Some })
    }
}

impl<const FOUND: usize> Look<'_, FOUND> {
    /// Whether the question is where `own` is.
    fn is_for(&self, own: Label<'_>) -> bool {
        matches!(self.notes.seeks, Seeks::Host)
            && own
                .octets()
                .eq_ignore_ascii_case(self.notes.label.label().octets())
    }

    /// The last question had its time: a list has what it has, and anything else was not found.
    const fn ends(&self) -> Result<(), NotFound> {
        match self.notes.seeks {
            Seeks::Kind(_) => Ok(()),
            Seeks::Host | Seeks::Service(..) => Err(NotFound::Silent),
        }
    }

    /// Whether `told` is of the name that is asked for first. In whole it is compared once in a message: what comes to the same
    /// number behind that is believed, as who made it so could have said the name itself. `Break`: it is another, made so.
    fn names(&mut self, told: &Told<'_>) -> ControlFlow<(), bool> {
        if told.digest() != self.digest {
            return ControlFlow::Continue(false);
        }
        if self.named == Named::No {
            if !told.is_named(self.notes.name()) {
                return ControlFlow::Break(());
            }
            self.named = Named::Yes;
        }
        ControlFlow::Continue(true)
    }

    /// A record of a host that says an address of it, or that it has none.
    fn hears_of_host(&mut self, told: &Told<'_>) {
        if let Some(address) = self.notes.is_news(told) {
            self.notes.found(address);
            return;
        }
        if told.life != Life::GONE && self.notes.count == Length::ZERO && told.has_no_address() {
            self.when = When::Over(Err(NotFound::NoAddress));
        }
    }
}

/// A service that is there, or is no more, by what its name comes to.
impl<const FOUND: usize> Notes<'_, FOUND> {
    fn lists(&mut self, there: &There<'_>, life: Life) -> ControlFlow<()> {
        let Seeks::Kind(list) = &mut self.seeks else {
            return ControlFlow::Continue(());
        };
        let kind = self.kind.kind();
        // In an honest message each name stands once. So each of the list is compared in whole with one of a message, and a
        // further one of the same number is passed over.
        for at in Index::every().take(list.held.get()) {
            let mark = at.slot(&mut list.marks);
            if mark.digest != there.digest() {
                continue;
            }
            if mark.compared == Compared::Yes {
                return ControlFlow::Continue(());
            }
            mark.compared = Compared::Yes;
            let Some(label) = entry(at.entry(self.room)) else {
                continue;
            };
            if !there.is(LocalName::Service(label, kind)) {
                continue;
            }
            if life == Life::GONE {
                // DEPARTURE: RFC 6762, 10.1, has what is taken back stay for a second more, a SHOULD NOT, for another who
                // has it too. He says so by a record of his own, and then it is in the list again.
                list.held = list.held.decrement();
                if let Ok(last) = Index::new(list.held.get()) {
                    let (mark, row) = (last.read(&list.marks), last.read(self.room));
                    *at.slot(&mut list.marks) = mark;
                    *at.slot(self.room) = row;
                }
            } else {
                mark.life = life;
            }
            return ControlFlow::Continue(());
        }
        if life == Life::GONE {
            return ControlFlow::Continue(());
        }
        let Ok(at) = Index::<FOUND>::new(list.held.get()) else {
            list.rest = Rest::Some;
            return ControlFlow::Continue(());
        };
        // What a kind's name says is there is a service of that kind: another was made to be compared.
        let Some(label) = there.of_kind(kind) else {
            return ControlFlow::Break(());
        };
        let [length, octets @ ..] = at.slot(self.room);
        *length = Length::<ENTRY>::clamped(label.octets().len()).to_u8();
        for (place, octet) in octets.iter_mut().zip(label.octets()) {
            *place = *octet;
        }
        *at.slot(&mut list.marks) = Mark {
            digest: there.digest(),
            life,
            compared: Compared::Yes,
        };
        list.held = list.held.increment();
        ControlFlow::Continue(())
    }
}

impl<const FOUND: usize> Listens for Finder<'_, FOUND> {
    fn begins(&mut self) {
        let Stands::Looks(look) = &mut self.stands else {
            return;
        };
        (look.heard, look.named, look.host) = (Heard::No, Named::No, HostIs::AsBefore);
        if let Seeks::Kind(list) = &mut look.notes.seeks {
            for mark in list.held.prefix_mut(&mut list.marks) {
                mark.compared = Compared::No;
            }
        }
    }

    fn told(&mut self, told: &Told<'_>) -> ControlFlow<()> {
        let Stands::Looks(look) = &mut self.stands else {
            return ControlFlow::Continue(());
        };
        if let Seeks::Service(Place::Local { host, digest, .. }, _) = &look.notes.seeks
            && *digest == told.digest()
            && (look.notes.is_news(told).is_some() || told.has_no_address())
        {
            if !told.is_named(LocalName::Host(host.label())) {
                return ControlFlow::Break(());
            }
            look.hears_of_host(told);
            return ControlFlow::Continue(());
        }
        if !look.names(told)? {
            return ControlFlow::Continue(());
        }
        if let Seeks::Kind(_) = look.notes.seeks {
            return match told.there() {
                Some(there) => look.notes.lists(&there, told.life),
                None => ControlFlow::Continue(()),
            };
        }
        if told.life == Life::GONE {
            return ControlFlow::Continue(());
        }
        let (place, texts) = match look.notes.seeks {
            Seeks::Service(place, texts) => (place, texts),
            Seeks::Host | Seeks::Kind(_) => {
                look.hears_of_host(told);
                return ControlFlow::Continue(());
            }
        };
        // The first that says where it is, and the first that says its texts, are believed: both are one host's alone.
        if let (Place::Nowhere, Some((port, host))) = (place, told.place()) {
            let place = if let Some(label) = host.host() {
                look.host = HostIs::New;
                Place::Local {
                    host: KeptLabel::of(label),
                    digest: host.digest(),
                    port,
                }
            } else if host.keep(&mut look.notes.elsewhere).is_some() {
                Place::Elsewhere { port }
            } else {
                // It is no host's name, and nobody can be asked for it.
                return ControlFlow::Break(());
            };
            look.notes.seeks = Seeks::Service(place, texts);
            return ControlFlow::Continue(());
        }
        if let (TextsAre::Unsaid, Some(said)) = (texts, told.texts()) {
            let texts = look.notes.says(said);
            look.notes.seeks = Seeks::Service(place, texts);
        }
        ControlFlow::Continue(())
    }

    fn asked(&mut self, asked: &Asked<'_>) {
        let Stands::Looks(look) = &mut self.stands else {
            return;
        };
        let looks = match look.notes.seeks {
            Seeks::Host => LooksFor::Address,
            Seeks::Kind(_) => LooksFor::There,
            // Two questions, which depend on what is known: nobody else's are the same.
            Seeks::Service(..) => return,
        };
        if look.heard == Heard::No
            && asked.digest() == look.digest
            && asked.is(look.notes.name(), looks)
        {
            look.heard = Heard::Ours;
        }
    }

    fn known(&mut self, told: &Told<'_>) {
        if let Stands::Looks(look) = &mut self.stands
            && look.heard == Heard::Ours
            && told.digest() == look.digest
        {
            let there = told.there().map(|there| there.digest());
            let ours = match &look.notes.seeks {
                Seeks::Kind(list) => {
                    let mut marks = list.held.prefix(&list.marks).iter();
                    marks.any(|mark| Some(mark.digest) == there)
                }
                Seeks::Host | Seeks::Service(..) => false,
            };
            if !ours {
                look.heard = Heard::KnowsMore;
            }
        }
    }

    fn over(&mut self, now: Instant, more: More) {
        let Stands::Looks(look) = &mut self.stands else {
            return;
        };
        let When::At(times, at) = look.when else {
            return;
        };
        // SOURCE: RFC 6762, 7.3: another asked it for us. What comes behind it has the time that it would have had.
        if look.heard == Heard::Ours && more == More::Nothing && times != Times::Thrice {
            look.when = behind(times, at);
            return;
        }
        let has_address = look.notes.count != Length::ZERO;
        let is_found = match look.notes.seeks {
            Seeks::Host => has_address,
            // The list is open as long as it is asked for.
            Seeks::Kind(_) => false,
            Seeks::Service(place, texts) => {
                matches!(texts, TextsAre::Said(..))
                    && match place {
                        Place::Nowhere => false,
                        Place::Local { .. } => has_address,
                        Place::Elsewhere { .. } => true,
                    }
            }
        };
        if is_found {
            look.when = When::Over(Ok(()));
            return;
        }
        if look.host == HostIs::New && !has_address {
            // Its host's address is a question of its own, whose series begins now. A host is believed once, so this is once.
            let when = self.series(now);
            if let Stands::Looks(look) = &mut self.stands {
                look.when = when;
            }
        }
    }
}

#[cfg(test)]
mod tests;
