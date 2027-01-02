//! The addresses of a name, asked of the servers that the interface knows: a stub resolver.
//!
//! SOURCE: RFC 1034, 5.3.1 (Stub resolvers) and 3.6.2 (Aliases); RFC 1035, 4.2.1 and 7; RFC 1123, 6.1.3; RFC 5452, 9
//! (Forgery Countermeasures).
//!
//! DEPARTURE: RFC 1123, 6.1.3.3 (4), recommends that what a server refused is kept for a while. Nothing is kept here, and no
//! answer either, which 6.1.3.1 leaves free: an answer says for how long it holds, and the program that has it is the one
//! that would ask again. The owner's word, 2027-01-02, for now.
//!
//! DEPARTURE: RFC 7766, 5, has a resolver ask over TCP too, for an answer that was cut short. Such an answer is another
//! server's to give, and [`NoAddresses::TooLong`] if none does: an answer over UDP has some seventy addresses here. The
//! owner's word, 2027-01-02, for now.

use core::marker::PhantomData;
use core::mem::MaybeUninit;

use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::{Entries, Filled, Index, Length, Row, RowIndex};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::dns::{
    KeptName, Name, NoAnswer, PlacedName, Question, Response, ResponseCode, SERVER_PORT, Says,
};
use oer_protocols_network_wire::transport::Ports;

use crate::block::{CoreBrand, Tag};
use crate::dhcp::{DNS_SERVERS, Servers};
use crate::interface::{Ipv4, is_unicast};
use crate::serial::{Serial, Serials};
use crate::tcp::Secret;

/// How long a server has for its answer the first time; each round has twice as long.
///
/// DEPARTURE: RFC 1123, 6.1.3.3 (5), has five seconds at the least where nothing was measured. Two are the least of RFC
/// 1035, 4.2.1: a frame that the air lost costs a program no more than that.
const FIRST: Duration = Duration::from_secs(2);
/// How often each server is asked: for two, four and eight seconds.
const ROUNDS: u8 = 3;
/// How many aliases lead from a name to its addresses at most. No document has a number; the walk is once over the message
/// for each.
const ALIASES: u8 = 8;
/// The addresses that one answer keeps.
pub const ADDRESSES: usize = 4;
/// A question's port is one from here on: RFC 5452, 9.2, "53, or 1024 and above".
const PORTS_FROM: u16 = 1024;
/// How often a port that somebody has is drawn anew.
const DRAWS: u8 = 16;

/// The IPv4 addresses of a name, in the server's order, and for how long they are its.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Addresses {
    addresses: [Ipv4Address; ADDRESSES],
    /// One at least.
    count: Length<ADDRESSES>,
    holds: Duration,
}

impl Addresses {
    /// One at least.
    pub fn as_slice(&self) -> &[Ipv4Address] {
        self.count.prefix(&self.addresses)
    }

    /// For how long they hold from the answer on: the least life of the records that led to them.
    pub const fn holds(&self) -> Duration {
        self.holds
    }
}

/// Why there are none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoAddresses {
    /// There is no such name.
    NoSuchName,
    /// The name is there, and has no address of this kind.
    NoAddress,
    /// Servers answered, and each that did with a failure of its own. A later question may meet another answer.
    Failed,
    /// No server answered. The same.
    Silent,
    /// The answer was cut short, by each server that had one.
    TooLong,
    /// The interface has its address, and knows no server.
    NoServers,
    /// A name of the local link or of the device itself, which no server is asked for (RFC 6762, 3; RFC 6761, 6.3).
    Local,
    /// The network ended.
    Retired,
}

/// What a question ended with.
pub type Looked = Result<Addresses, NoAddresses>;

/// A place for one question at a time, its holder's for the network's life.
///
/// It is no copy, so nobody else's question meets its own:
///
/// ```compile_fail,E0599
/// fn two<B>(asker: oer_protocols_network_core::Asker<B>) {
///     let other = asker.clone();
/// }
/// ```
#[derive(Debug)]
pub struct Asker<B> {
    place: RowIndex,
    brand: Tag<B>,
}

/// A question's place: the memory of its name, and what it is at.
#[derive(Debug)]
struct Place {
    /// The question's while there is one. It lies beside the state and not in it, so that a change of that moves no name.
    name: KeptName,
    stands: Stands,
}

/// What a question is at.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stands {
    /// There is none.
    Free,
    /// The interface has no address yet.
    Waits,
    Asks(Try),
    /// Until its asker takes it.
    Ended(Looked),
}

/// One question to one server.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Try {
    /// Among the interface's.
    nth: Index<DNS_SERVERS>,
    server: Ipv4Address,
    /// The neighbor that it goes through.
    hop: Ipv4Address,
    /// Our port and its identifier, both drawn for this one.
    port: u16,
    id: u16,
    serial: Serial,
    sent: Sent,
    /// Another server's turn comes then.
    until: Instant,
    so_far: SoFar,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Sent {
    Owed,
    Went,
}

/// What the servers said until now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct SoFar {
    round: u8,
    /// Those that answered with a failure or cut short are not asked again.
    servers: [Server; DNS_SERVERS],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Server {
    Asked,
    Failed,
    Cut,
}

impl SoFar {
    const NOTHING: Self = Self {
        round: 0,
        servers: [Server::Asked; DNS_SERVERS],
    };

    /// What the question ends with, when nobody is left to ask.
    fn end(self) -> NoAddresses {
        if self.servers.contains(&Server::Cut) {
            NoAddresses::TooLong
        } else if self.servers.contains(&Server::Failed) {
            NoAddresses::Failed
        } else {
            NoAddresses::Silent
        }
    }

    /// How long a server has in this round.
    fn patience(self) -> Duration {
        FIRST.saturating_mul(1_u64.wrapping_shl(u32::from(self.round)))
    }
}

/// What is around the questions.
pub struct Around<'a> {
    /// The interface's address, if it has one.
    pub(crate) ipv4: Option<Ipv4>,
    /// Its lease's servers; `None`: no server leases its address.
    pub(crate) leased: Option<Servers>,
    pub(crate) serials: &'a mut Serials,
}

/// A question that is owed to the port.
#[derive(Clone, Copy, Debug)]
pub struct Owed {
    pub(crate) serial: Serial,
    pub(crate) hop: Ipv4Address,
}

/// A question as it goes.
#[derive(Clone, Copy, Debug)]
pub struct Goes<'a> {
    pub(crate) question: Question<'a>,
    pub(crate) server: Ipv4Address,
    pub(crate) hop: Ipv4Address,
    pub(crate) ports: Ports,
}

/// The memory of the questions that `PLACES` askers have: it holds nothing until [`CoreBrand::with_names`] makes each of
/// its parts where it lies.
#[derive(Debug, bytemuck::Zeroable)]
#[zeroable(bound = "")]
pub struct NameStorage<'m, B, const PLACES: usize> {
    places: [MaybeUninit<Place>; PLACES],
    row: MaybeUninit<[&'m mut Place; PLACES]>,
    table: MaybeUninit<Names<'m, B>>,
}

/// The questions of one network's askers.
#[derive(Debug)]
pub struct Names<'m, B> {
    places: Row<'m, &'m mut Place>,
    secret: Secret,
    /// How many numbers were drawn: none is drawn twice.
    drawn: u64,
    /// Whom a network asks whose address nobody leases.
    by_hand: Servers,
    brand: Tag<B>,
}

impl<B, const PLACES: usize> NameStorage<'_, B, PLACES> {
    /// Nothing yet.
    #[must_use]
    pub const fn uninit() -> Self {
        Self {
            places: [const { MaybeUninit::uninit() }; PLACES],
            row: MaybeUninit::uninit(),
            table: MaybeUninit::uninit(),
        }
    }
}

impl<B> CoreBrand<B> {
    /// The right to a core that looks names up, and an asker for each of `storage`'s places. The ports and identifiers of
    /// its questions are hidden by `secret`. An interface whose address nobody leases asks `by_hand`, and one that has a
    /// lease its lease's servers alone.
    ///
    /// A brand has one table of them, as it has one core:
    ///
    /// ```compile_fail,E0599
    /// # use oer_protocols_network_core::{Brand, CoreBrand, NameStorage, Secret, Servers};
    /// fn twice<B: Brand>(brand: CoreBrand<B>, secret: Secret) {
    ///     let one = Box::leak(Box::new(NameStorage::<B, 1>::uninit()));
    ///     let (brand, _) = brand.with_names(one, secret.clone(), Servers::default());
    ///     let other = Box::leak(Box::new(NameStorage::<B, 1>::uninit()));
    ///     let _ = brand.with_names(other, secret, Servers::default());
    /// }
    /// ```
    pub fn with_names<'m, const PLACES: usize>(
        self,
        storage: &'m mut NameStorage<'m, B, PLACES>,
        secret: Secret,
        by_hand: Servers,
    ) -> (CoreBrand<B, &'m mut Names<'m, B>>, [Asker<B>; PLACES])
    where
        Entries<PLACES>: Filled<PLACES>,
    {
        let NameStorage { places, row, table } = storage;
        let row = row.write(places.each_mut().map(|place| {
            place.write(Place {
                name: KeptName::NONE,
                stands: Stands::Free,
            })
        }));
        let names = table.write(Names {
            places: Row::new(row),
            secret,
            drawn: 0,
            by_hand,
            brand: PhantomData,
        });
        let Self { brand, serial, .. } = self;
        let askers = core::array::from_fn(Index::<PLACES>::clamped).map(|place| Asker {
            place: place.erased(),
            brand,
        });
        (
            CoreBrand {
                brand,
                serial,
                names,
            },
            askers,
        )
    }
}

impl<B> Names<'_, B> {
    /// A question of `asker`'s for `name`: one that it had before is given up.
    pub(crate) fn ask(&mut self, asker: &Asker<B>, name: Name<'_>) {
        let place = self.places.slot(asker.place);
        place.stands = if name.ends_in("local") || name.ends_in("localhost") {
            Stands::Ended(Err(NoAddresses::Local))
        } else {
            place.name.keep(name);
            Stands::Waits
        };
    }

    /// How `asker`'s question ended, once.
    pub(crate) fn take(&mut self, asker: &Asker<B>) -> Option<Looked> {
        let place = self.places.slot(asker.place);
        let Stands::Ended(looked) = place.stands else {
            return None;
        };
        place.stands = Stands::Free;
        Some(looked)
    }

    /// Nobody waits for what `asker` asked.
    pub(crate) fn give_up(&mut self, asker: &Asker<B>) {
        self.places.slot(asker.place).stands = Stands::Free;
    }

    /// A port and an identifier that nobody else can tell (RFC 5452, 9.2). `held` says of a port that somebody of ours has
    /// it.
    fn port_and_id(&mut self, held: &impl Fn(u16) -> bool) -> (u16, u16) {
        let mut port_and_id = (PORTS_FROM, 0);
        for _ in 0..DRAWS {
            self.drawn = self.drawn.wrapping_add(1);
            let (port, id) = self.secret.question(self.drawn);
            // The few that are too low lie as far behind the first.
            let port = if port < PORTS_FROM {
                port.wrapping_add(PORTS_FROM)
            } else {
                port
            };
            port_and_id = (port, id);
            let mut others = self.places.iter().filter_map(|place| place.tried());
            if !others.any(|other| other.port == port) && !held(port) {
                break;
            }
        }
        port_and_id
    }

    /// Begin what may begin at `now`, and go on to the next server where one had its time.
    pub(crate) fn go_on(
        &mut self,
        now: Instant,
        around: &mut Around<'_>,
        held: impl Fn(u16) -> bool,
    ) {
        let Some(ipv4) = around.ipv4 else {
            return;
        };
        let servers = around.leased.unwrap_or(self.by_hand);
        let mut from = self.places.index(0);
        while let Some(at) = from {
            from = self.places.index(self.places.before(at).saturating_add(1));
            let next = match self.places.entry(at).stands {
                Stands::Waits => follows(&ipv4, &servers, Index::FIRST, SoFar::NOTHING),
                Stands::Asks(tried) if now >= tried.until => match tried.nth.next() {
                    Some(nth) => follows(&ipv4, &servers, nth, tried.so_far),
                    None => around_again(&ipv4, &servers, tried.so_far),
                },
                Stands::Asks(_) | Stands::Free | Stands::Ended(_) => continue,
            };
            let (port, id) = self.port_and_id(&held);
            self.places.slot(at).stands = match next {
                Ok(next) => Stands::Asks(Try {
                    nth: next.nth,
                    server: next.server,
                    hop: next.hop,
                    port,
                    id,
                    serial: around.serials.next(),
                    sent: Sent::Owed,
                    until: now.saturating_add(next.so_far.patience()),
                    so_far: next.so_far,
                }),
                Err(why) => Stands::Ended(Err(why)),
            };
        }
    }

    fn of_serial(&mut self, serial: Serial) -> Option<&mut Try> {
        let mut tried = self.places.iter_mut().filter_map(|place| place.tried_mut());
        tried.find(|tried| tried.serial == serial)
    }
}

/// Whose turn it is.
struct Next {
    nth: Index<DNS_SERVERS>,
    server: Ipv4Address,
    hop: Ipv4Address,
    so_far: SoFar,
}

/// The first server from `nth` on that may be asked, in this round or the next one.
fn follows(
    ipv4: &Ipv4,
    servers: &Servers,
    nth: Index<DNS_SERVERS>,
    so_far: SoFar,
) -> Result<Next, NoAddresses> {
    if servers.as_slice().is_empty() {
        return Err(NoAddresses::NoServers);
    }
    let mut nth = Some(nth);
    while let Some(at) = nth {
        if let Some(server) = servers.as_slice().get(at.get())
            && *at.entry(&so_far.servers) == Server::Asked
            && let Some(hop) = ipv4.next_hop(*server)
        {
            return Ok(Next {
                nth: at,
                server: *server,
                hop,
                so_far,
            });
        }
        nth = at.next();
    }
    around_again(ipv4, servers, so_far)
}

/// The next round, if there is one and somebody is left to ask.
fn around_again(ipv4: &Ipv4, servers: &Servers, so_far: SoFar) -> Result<Next, NoAddresses> {
    let round = so_far.round.saturating_add(1);
    let left = servers
        .as_slice()
        .iter()
        .zip(&so_far.servers)
        .any(|(server, said)| *said == Server::Asked && ipv4.next_hop(*server).is_some());
    if round >= ROUNDS || !left {
        return Err(so_far.end());
    }
    follows(ipv4, servers, Index::FIRST, SoFar { round, ..so_far })
}

impl Place {
    const fn tried(&self) -> Option<&Try> {
        match &self.stands {
            Stands::Asks(tried) => Some(tried),
            Stands::Free | Stands::Waits | Stands::Ended(_) => None,
        }
    }

    const fn tried_mut(&mut self) -> Option<&mut Try> {
        match &mut self.stands {
            Stands::Asks(tried) => Some(tried),
            Stands::Free | Stands::Waits | Stands::Ended(_) => None,
        }
    }

    /// What goes, while it is owed.
    const fn owed(&self) -> Option<&Try> {
        match self.tried() {
            Some(tried) if matches!(tried.sent, Sent::Owed) => Some(tried),
            _ => None,
        }
    }
}

/// What an answer's records say of `name`, by its aliases: RFC 1034, 3.6.2. They may lie in any order, and a record that is
/// not on the way from the name says nothing (RFC 2181, 5.4.1). `None`: one of them is broken.
fn looked(response: &Response<'_>, name: Name<'_>) -> Result<Looked, NoAnswer> {
    let mut at: Option<PlacedName<'_>> = None;
    let mut life = u32::MAX;
    for _ in 0..=ALIASES {
        let mut found = Addresses {
            addresses: [Ipv4Address::UNSPECIFIED; ADDRESSES],
            count: Length::ZERO,
            holds: Duration::ZERO,
        };
        let mut alias = None;
        for answer in response.answers() {
            let answer = answer?;
            let of_it = match &at {
                None => answer.owner.is(name),
                Some(at) => answer.owner.is_that(at),
            };
            match answer.says {
                // One that is nobody's is no address to go to.
                Says::Address(address) if of_it && is_unicast(address) => {
                    if let Some(slot) = found.addresses.get_mut(found.count.get()) {
                        *slot = address;
                        found.count = found.count.increment();
                        life = life.min(answer.life);
                    }
                }
                Says::Alias(to) if of_it && alias.is_none() => alias = Some((to, answer.life)),
                Says::Address(_) | Says::Alias(_) | Says::Another => {}
            }
        }
        if found.count != Length::ZERO {
            found.holds = Duration::from_secs(life);
            return Ok(Ok(found));
        }
        let Some((to, its)) = alias else {
            break;
        };
        life = life.min(its);
        at = Some(to);
    }
    Ok(Err(NoAddresses::NoAddress))
}

/// A core without an asker.
#[derive(Clone, Copy, Debug)]
pub struct NoNames;

/// The questions of a core: [`NoNames`], or the table that it is lent ([`CoreBrand::with_names`]).
pub trait Looks: sealed::Looks {}

impl Looks for NoNames {}
impl<B> Looks for &mut Names<'_, B> {}

pub(crate) mod sealed {
    use super::{
        Around, Goes, Instant, Ipv4Address, NoAddresses, NoAnswer, Owed, Ports, Question, Response,
        ResponseCode, SERVER_PORT, Sent, Serial, Server, Stands, looked,
    };

    use crate::tcp::noted::Has;

    /// What the core asks of them. The names in it are public in private modules, so nobody outside this crate can call
    /// it.
    pub trait Looks {
        /// The places there may be: with none nothing around them is asked for.
        const PLACES: Has;
        /// See [`Names::go_on`](super::Names::go_on).
        fn go_on(&mut self, now: Instant, around: &mut Around<'_>, held: impl Fn(u16) -> bool);
        /// The first question that is owed after `after`'s, with `None` the first.
        fn owed_after(&self, after: Option<Serial>) -> Option<Owed>;
        /// What waits to go through `hop`.
        fn needs(&self, hop: Ipv4Address) -> Has;
        /// The question of `serial`, while it is owed.
        fn goes(&self, serial: Serial) -> Option<Goes<'_>>;
        /// The port took it.
        fn went(&mut self, now: Instant, serial: Serial);
        /// It cannot go: another server's turn comes at `now`.
        fn refused(&mut self, now: Instant, serial: Serial);
        /// No neighbor answers at `hop`.
        fn unreachable(&mut self, now: Instant, hop: Ipv4Address);
        /// What a datagram from `source` to one of our ports may be an answer to.
        fn awaits(&self, source: Ipv4Address, ports: Ports) -> Has;
        /// Take it, if it is one. The next server's turn may have come with it.
        fn input(
            &mut self,
            now: Instant,
            source: Ipv4Address,
            ports: Ports,
            message: &[u8],
        ) -> Result<(), NoAnswer>;
        /// When another server's turn comes.
        fn deadline(&self) -> Option<Instant>;
        /// The interface has another address, or none: each question begins anew.
        fn readdressed(&mut self);
        /// The core ends, and every question with it.
        fn retire(&mut self);
    }

    fn something(found: Option<&super::Try>) -> Has {
        found.map_or(Has::Nothing, |_| Has::Something)
    }

    impl Looks for super::NoNames {
        const PLACES: Has = Has::Nothing;

        fn go_on(&mut self, _: Instant, _: &mut Around<'_>, _: impl Fn(u16) -> bool) {}
        fn owed_after(&self, _: Option<Serial>) -> Option<Owed> {
            None
        }
        fn needs(&self, _: Ipv4Address) -> Has {
            Has::Nothing
        }
        fn goes(&self, _: Serial) -> Option<Goes<'_>> {
            None
        }
        fn went(&mut self, _: Instant, _: Serial) {}
        fn refused(&mut self, _: Instant, _: Serial) {}
        fn unreachable(&mut self, _: Instant, _: Ipv4Address) {}
        fn awaits(&self, _: Ipv4Address, _: Ports) -> Has {
            Has::Nothing
        }
        fn input(
            &mut self,
            _: Instant,
            _: Ipv4Address,
            _: Ports,
            _: &[u8],
        ) -> Result<(), NoAnswer> {
            Err(NoAnswer::Another)
        }
        fn deadline(&self) -> Option<Instant> {
            None
        }
        fn readdressed(&mut self) {}
        fn retire(&mut self) {}
    }

    impl<B> Looks for &mut super::Names<'_, B> {
        const PLACES: Has = Has::Something;

        fn go_on(&mut self, now: Instant, around: &mut Around<'_>, held: impl Fn(u16) -> bool) {
            super::Names::go_on(self, now, around, held);
        }

        fn owed_after(&self, after: Option<Serial>) -> Option<Owed> {
            let owed = self.places.iter().filter_map(|place| place.owed());
            owed.filter(|tried| after.is_none_or(|after| tried.serial > after))
                .min_by_key(|tried| tried.serial)
                .map(|tried| Owed {
                    serial: tried.serial,
                    hop: tried.hop,
                })
        }

        fn needs(&self, hop: Ipv4Address) -> Has {
            let mut owed = self.places.iter().filter_map(|place| place.owed());
            something(owed.find(|tried| tried.hop == hop))
        }

        fn goes(&self, serial: Serial) -> Option<Goes<'_>> {
            let place = self
                .places
                .iter()
                .find(|place| place.owed().is_some_and(|tried| tried.serial == serial))?;
            let tried = place.owed()?;
            Some(Goes {
                question: Question {
                    id: tried.id,
                    name: place.name.name(),
                },
                server: tried.server,
                hop: tried.hop,
                ports: Ports {
                    source: tried.port,
                    destination: SERVER_PORT,
                },
            })
        }

        fn went(&mut self, now: Instant, serial: Serial) {
            if let Some(tried) = self.of_serial(serial) {
                tried.sent = Sent::Went;
                tried.until = now.saturating_add(tried.so_far.patience());
            }
        }

        fn refused(&mut self, now: Instant, serial: Serial) {
            if let Some(tried) = self.of_serial(serial) {
                tried.until = now;
            }
        }

        fn unreachable(&mut self, now: Instant, hop: Ipv4Address) {
            for tried in self.places.iter_mut().filter_map(|place| place.tried_mut()) {
                if tried.hop == hop && tried.sent == Sent::Owed {
                    tried.until = now;
                }
            }
        }

        fn awaits(&self, source: Ipv4Address, ports: Ports) -> Has {
            if ports.source != SERVER_PORT {
                return Has::Nothing;
            }
            let mut tried = self.places.iter().filter_map(|place| place.tried());
            something(tried.find(|tried| tried.server == source && tried.port == ports.destination))
        }

        fn input(
            &mut self,
            now: Instant,
            source: Ipv4Address,
            ports: Ports,
            message: &[u8],
        ) -> Result<(), NoAnswer> {
            for place in self.places.iter_mut() {
                let Stands::Asks(tried) = &mut place.stands else {
                    continue;
                };
                if tried.server != source || tried.port != ports.destination {
                    continue;
                }
                let name = place.name.name();
                let question = Question { id: tried.id, name };
                let response = Response::parse(message, &question)?;
                let said = match response.code() {
                    _ if response.is_truncated() => Err(Server::Cut),
                    ResponseCode::NoError => Ok(looked(&response, name)?),
                    ResponseCode::NameError => Ok(Err(NoAddresses::NoSuchName)),
                    _ => Err(Server::Failed),
                };
                match said {
                    Ok(looked) => place.stands = Stands::Ended(looked),
                    Err(server) => {
                        *tried.nth.slot(&mut tried.so_far.servers) = server;
                        tried.until = now;
                    }
                }
                return Ok(());
            }
            Err(NoAnswer::Another)
        }

        fn deadline(&self) -> Option<Instant> {
            let tried = self.places.iter().filter_map(|place| place.tried());
            tried.map(|tried| tried.until).min()
        }

        fn readdressed(&mut self) {
            for tried in self.places.iter_mut() {
                if let Stands::Asks(_) = tried.stands {
                    tried.stands = Stands::Waits;
                }
            }
        }

        fn retire(&mut self) {
            for place in self.places.iter_mut() {
                if let Stands::Asks(_) | Stands::Waits = place.stands {
                    place.stands = Stands::Ended(Err(NoAddresses::Retired));
                }
            }
        }
    }
}
