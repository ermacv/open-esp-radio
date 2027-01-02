//! The walk over all that may go now, and the first of it for a buffer.

use oer_protocols_ieee802_wire::Eui48;

use oer_portable_time_values::Instant;
use oer_portable_values_bounded::{Index, RowIndex};
use oer_protocols_network_contracts_ethernet::Reaches;

use crate::dhcp::server::{Due, DueFrame, Serves};
use crate::dhcp::{Client, Destination};
use crate::diagnostics::{Count, counted};
use crate::dns::Looks;
use crate::groups::Hears;
use crate::places::{By, Running};
use crate::serial::Serial;
use crate::tcp::noted::Has;
use crate::tcp::table::{Carries, Streams};

use super::groups::station_of_all;
use super::sockets::{Flow, Socket, SocketId};
use super::work::{Demand, Grant, Work, WorkId};
use super::{BEST_EFFORT, Core, INTERNETWORK_CONTROL};

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T: Copy,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    N: Looks,
    G: Hears,
> Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>
{
    /// Whether certainly no work is ready, as [`Self::demands`] would find
    /// none: no ARP reply, echo reply or DHCP message is owed, no socket's
    /// running chain has a head, and no neighbor entry owes a request. Those
    /// are every source the list takes its work from, each read in its own
    /// state; the walk of the running chains visits no place for it. The
    /// neighbor table comes last, a look at each of its `NEIGHBORS` entries.
    /// `false` says only that work may be ready.
    pub fn idle(&self) -> bool {
        self.control() == Has::Nothing && self.sockets.iter().all(|socket| !socket.places.runs())
    }

    /// Whether control work may be there: whose sources hold nothing has certainly none. A connection's
    /// acknowledgement is control and its text is not, so one that has something may have it.
    fn control(&self) -> Has {
        let none = self.replies.is_empty()
            && self.echoes.none()
            && self.groups.owed().is_none()
            && self.names.owed_after(None).is_none()
            && self.address.client().and_then(Client::owed).is_none()
            && self
                .address
                .server()
                .is_none_or(|server| server.due_after(None).is_none())
            && self.tcp.any() == Has::Nothing
            && self.tcp.answer(0).is_none()
            && !self.neighbors.owes_request();
        if none { Has::Nothing } else { Has::Something }
    }

    /// Every piece of work ready now, with no frame built: control first,
    /// then datagrams from the socket whose turn it is. Publishing takes the
    /// first; a direct interface takes [`Self::poll_demand`]. `count`
    /// hears each running place the walk of the sockets' running chains
    /// visits ([`Count::walked`]), ready or not, on every pass a caller makes.
    pub fn demands<'s, C: Count + ?Sized>(
        &'s self,
        now: Instant,
        count: &'s C,
    ) -> Demands<'s, 'm, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, C, S, X, N, G> {
        Demands {
            core: self,
            now,
            count,
            // Asked once, and not source by source: a run of datagrams has none before each of its frames.
            at: match self.control() {
                Has::Something => DemandAt::Replies(0),
                Has::Nothing => DemandAt::DATAGRAMS,
            },
            whom: Whom::Anybody,
        }
    }

    /// [`Self::demands`] by a walk of every source whatever its notes say, each connection asked for its segment:
    /// the reference a test compares it with.
    #[cfg(test)]
    pub(crate) fn demands_chain<'s, C: Count + ?Sized>(
        &'s self,
        now: Instant,
        count: &'s C,
    ) -> impl Iterator<Item = Demand<B>> + 's {
        let brand = self.brand;
        let replies = self.replies.iter().map(move |reply| Demand {
            peer: reply.hardware.get(),
            dscp: BEST_EFFORT,
            work: Work::Reply {
                serial: reply.serial,
            },
            brand,
        });
        let requests = self.neighbors.owed_requests().map(move |owed| Demand {
            peer: Eui48::BROADCAST,
            dscp: BEST_EFFORT,
            work: Work::Request {
                neighbor: owed.index.erased(),
                serial: owed.serial,
            },
            brand,
        });
        let dhcp = self
            .address
            .client()
            .and_then(|client| {
                let serial = client.owed()?;
                let peer = self.dhcp_peer(now, client)?;
                client.message(now, serial)?;
                Some((serial, peer))
            })
            .into_iter()
            .map(move |(serial, peer)| Demand {
                peer,
                dscp: BEST_EFFORT,
                work: Work::Dhcp { serial },
                brand,
            });
        let leasing = self
            .address
            .server()
            .into_iter()
            .flat_map(|server| {
                core::iter::successors(server.due_after(None), |due| {
                    server.due_after(Some(due.serial))
                })
            })
            .map(move |due| Demand {
                peer: leasing_peer(&due),
                dscp: BEST_EFFORT,
                work: Work::Leasing { serial: due.serial },
                brand,
            });
        let echoes = self.echoes.iter().filter_map(move |owed| {
            let found = self.neighbors.find(now, owed.hop)?;
            let peer = found.hardware.get();
            Some(Demand {
                peer,
                dscp: BEST_EFFORT,
                work: Work::Echo {
                    serial: owed.serial,
                    found: found.holds(),
                },
                brand,
            })
        });
        let questions = core::iter::successors(self.names.owed_after(None), |owed| {
            self.names.owed_after(Some(owed.serial))
        })
        .filter_map(move |owed| {
            let found = self.neighbors.find(now, owed.hop)?;
            Some(Demand {
                peer: found.hardware.get(),
                dscp: BEST_EFFORT,
                work: Work::Question {
                    serial: owed.serial,
                    found: found.holds(),
                },
                brand,
            })
        });
        let answers = (0..)
            .map_while(|nth| self.tcp.answer(nth))
            .map(move |(which, peer)| Demand {
                peer: peer.get(),
                dscp: BEST_EFFORT,
                work: Work::Segment { which, found: None },
                brand,
            });
        let connections = self.connections();
        let of = move |nth, carries| {
            self.tcp
                .place(nth)
                .and_then(|place| self.segment_demand(now, place, carries))
        };
        let acknowledgements = (0..connections).filter_map(move |nth| of(nth, Carries::Control));
        let flows = SOCKETS + connections;
        let datagrams = (0..flows)
            .map(move |offset| (self.cursor.wrapping_add(offset)) % flows)
            .flat_map(move |flow| {
                let text = flow
                    .checked_sub(SOCKETS)
                    .and_then(|nth| of(nth, Carries::Text));
                let socket = Index::<SOCKETS>::new(flow).ok();
                let of_the_socket = socket.into_iter().flat_map(move |index| {
                    let socket = index.entry(&self.sockets);
                    socket
                        .places
                        .running()
                        .filter_map(move |(number, running)| {
                            counted(count, Count::walked);
                            {
                                let through = socket.places.way(number.erased())?;
                                self.datagram_demand(now, index, socket, (number, through), running)
                            }
                        })
                });
                text.into_iter().chain(of_the_socket)
            });
        replies
            .chain(requests)
            .chain(dhcp)
            .chain(leasing)
            .chain(echoes)
            .chain(self.membership_demand(now))
            .chain(questions)
            .chain(answers)
            .chain(acknowledgements)
            .chain(datagrams)
    }

    /// Whether [`Self::demands`] lists what the walk of every source does, in its order.
    #[cfg(test)]
    pub(crate) fn walks_alike(&self, now: Instant) -> bool {
        let of = |demand: Demand<B>| (demand.ready(), demand.work);
        self.demands(now, &())
            .map(of)
            .eq(self.demands_chain(now, &()).map(of))
    }

    /// The station address the client's owed message goes to.
    pub(super) fn dhcp_peer(&self, now: Instant, client: &Client) -> Option<Eui48> {
        match client.destination() {
            Destination::Broadcast => Some(Eui48::BROADCAST),
            Destination::Server(server) => {
                let hop = self.address.ipv4()?.next_hop(server)?;
                Some(self.neighbors.hardware(now, hop)?.get())
            }
        }
    }

    /// What the routers are told of groups, once the interface has an address: with its precedence (RFC 9776, 4).
    fn membership_demand(&self, now: Instant) -> Option<Demand<B>> {
        let (serial, report) = self.groups.owed()?;
        self.usable(now)?;
        Some(Demand {
            peer: report.to().station().get(),
            dscp: INTERNETWORK_CONTROL,
            work: Work::Membership { serial },
            brand: self.brand,
        })
    }

    fn datagram_demand(
        &self,
        now: Instant,
        index: Index<SOCKETS>,
        socket: &Socket<'m, B, SIZE, CREDITS, RECEIVED, NEIGHBORS, T>,
        (number, through): (Index<CREDITS>, By<NEIGHBORS>),
        running: &Running<'m, B, SIZE, CREDITS, T>,
    ) -> Option<Demand<B>> {
        let Running { serial, command } = running;
        let remote = command.remote();
        let found = match (through, socket.remembered.of(remote)) {
            (By::Broadcast, _) => None,
            // What its socket prepared still holds: no look at the table.
            (By::Neighbor(_), Some(prepared))
                if prepared.serves(remote, self.version, &self.neighbors, now) =>
            {
                prepared.found
            }
            (By::Neighbor(at), _) => {
                let found = self.neighbors.at(now, at)?;
                Some((found.holds(), found.hardware.get()))
            }
        };
        let peer = found.map_or_else(|| station_of_all(remote.address), |(_, peer)| peer);
        Some(Demand {
            peer,
            dscp: socket.dscp,
            work: Work::Datagram {
                socket: index.erased(),
                place: number.erased(),
                serial: *serial,
                found: found.map(|(holds, _)| holds),
            },
            brand: self.brand,
        })
    }

    /// The work `work` of `socket` among [`Self::demands`]; `None`: it is not ready, or no more.
    pub(crate) fn demand_of(
        &self,
        now: Instant,
        socket: &SocketId<B>,
        work: WorkId,
    ) -> Option<Demand<B>> {
        let index: Index<SOCKETS> = socket.index.within();
        let of = index.entry(&self.sockets);
        let (number, running) = of.places.of(work.place, work.serial)?;
        let through = of.places.way(work.place)?;
        self.datagram_demand(now, index, of, (number, through), running)
    }

    /// How many places the connections have.
    pub(super) fn connections(&self) -> usize {
        self.tcp.places()
    }

    /// What the connection at `place` would send, if it carries `carries`,
    /// its neighbor is known and our address is its own.
    fn segment_demand(&self, now: Instant, place: RowIndex, carries: Carries) -> Option<Demand<B>> {
        let due = self.tcp.due(place, carries)?;
        if self.usable(now)?.address() != due.local {
            return None;
        }
        let found = self.neighbors.find(now, due.hop)?;
        Some(Demand {
            peer: found.hardware.get(),
            dscp: due.dscp,
            work: Work::Segment {
                which: due.which,
                found: Some(found.holds()),
            },
            brand: self.brand,
        })
    }

    /// How many frames the source of `grant`'s work has, that one among them: the commands that run in
    /// its socket, the segments that its connection could send. The other sources are not counted, nor
    /// is it looked whom each goes to: it is a hint ([`More`](oer_protocols_network_contracts_ethernet::More)).
    pub(crate) fn source_of(&self, grant: &Grant<B>) -> u8 {
        match grant.0.work {
            Work::Datagram { socket, .. } => {
                let runs = socket
                    .within::<SOCKETS>()
                    .entry(&self.sockets)
                    .places
                    .count_running();
                u8::try_from(runs).unwrap_or(u8::MAX)
            }
            Work::Segment { which, .. } => self.tcp.segments(which),
            Work::Reply { .. }
            | Work::Request { .. }
            | Work::Dhcp { .. }
            | Work::Leasing { .. }
            | Work::Echo { .. }
            | Work::Membership { .. }
            | Work::Question { .. } => 1,
        }
    }

    /// [`Self::source_of`] for a buffer that reaches the one station that `grant` goes to, or groups alone: of a socket's
    /// commands those through the same neighbor's entry, or the broadcasts. And whether all that the source has goes there.
    pub(crate) fn waits_as(&self, grant: &Grant<B>) -> (u8, Alike) {
        let Some((socket, place)) = grant.datagram() else {
            return (self.source_of(grant), Alike::All);
        };
        let places = &socket.within::<SOCKETS>().entry(&self.sockets).places;
        let runs = places.count_running();
        // One that ended between two of them is counted in both.
        let waits = places.waits(place).min(runs);
        let alike = if waits == runs {
            Alike::All
        } else {
            Alike::Some
        };
        (u8::try_from(waits).unwrap_or(u8::MAX), alike)
    }

    /// Whether `flow`'s socket has nothing that runs, so that what comes to it next may be for anybody.
    pub(crate) fn rests(&self, flow: Flow) -> Alike {
        let socket = self.sockets.iter().zip(Index::<SOCKETS>::every());
        let runs = socket
            .filter(|(_, at)| Flow::socket(at.erased()) == flow)
            .any(|(socket, _)| socket.places.runs());
        if runs { Alike::Some } else { Alike::All }
    }

    /// The neighbor's entry that `grant`'s datagram goes through, if it is one.
    pub(crate) fn way(&self, grant: &Grant<B>) -> Option<Index<NEIGHBORS>> {
        let (socket, place) = grant.datagram()?;
        let socket = socket.within::<SOCKETS>().entry(&self.sockets);
        match socket.places.way(place)? {
            By::Neighbor(at) => Some(at),
            By::Broadcast => None,
        }
    }

    /// Leave in `next` the first of [`Self::demands`] that `goes`, or nothing: of a socket's datagrams those alone are
    /// walked that a buffer that `reaches` one station may take, `near` by, the neighbor's entry that the last went
    /// through. It is written where it stays: a grant is the longest of what goes round here. The walk has a frame of its
    /// own, which whoever writes a frame beside it does not carry.
    #[inline(never)]
    pub(crate) fn first<C: Count + ?Sized>(
        &self,
        now: Instant,
        (reaches, near): (Reaches, Option<Index<NEIGHBORS>>),
        goes: impl Fn(&Demand<B>) -> bool,
        count: &C,
        next: &mut Option<Grant<B>>,
    ) {
        // That says too that no connection has anything.
        if self.control() == Has::Nothing
            && self.first_datagram(now, (reaches, near), &goes, count, next) == Walked::Whole
        {
            return;
        }
        let mut walk = self.demands(now, count);
        if let Reaches::Station(station) = reaches {
            walk.only_to(station, near);
        }
        loop {
            walk.step(next);
            if next.as_ref().is_none_or(|next| goes(next.demand())) {
                return;
            }
        }
    }

    /// [`Self::first`] where nothing but datagrams can be ready: no source is asked that has nothing. Without an entry `near`
    /// by which a buffer's one station is known, or with nothing of its there, it is no whole walk: another entry may be
    /// that station's.
    fn first_datagram<C: Count + ?Sized>(
        &self,
        now: Instant,
        (reaches, near): (Reaches, Option<Index<NEIGHBORS>>),
        goes: impl Fn(&Demand<B>) -> bool,
        count: &C,
        next: &mut Option<Grant<B>>,
    ) -> Walked {
        let through = match reaches {
            Reaches::Everyone => None,
            // The broadcasts.
            Reaches::Groups => Some(By::Broadcast),
            Reaches::Station(station) => {
                let is_its = |at: &Index<NEIGHBORS>| {
                    let found = self.neighbors.at(now, *at);
                    found.is_some_and(|found| found.hardware.get() == station)
                };
                let Some(at) = near.filter(is_its) else {
                    return Walked::InPart;
                };
                Some(By::Neighbor(at))
            }
        };
        // The cursor's turn among the sockets; one that stands at a connection is at the first of them.
        let flows = SOCKETS.saturating_add(self.connections());
        let turn = self.cursor.checked_rem(flows).unwrap_or(0);
        let first = Index::<SOCKETS>::new(turn).unwrap_or(Index::FIRST);
        let mut index = first;
        loop {
            let socket = index.entry(&self.sockets);
            let mut at = None;
            loop {
                let here = match through {
                    Some(through) => socket.places.through(through, at),
                    None => socket.places.running_at(at),
                };
                let Some((place, running, behind)) = here else {
                    break;
                };
                counted(count, Count::walked);
                if let Some(demand) = self.datagram_demand(now, index, socket, place, running)
                    && goes(&demand)
                {
                    *next = Some(Grant(demand));
                    return Walked::Whole;
                }
                if behind.is_none() {
                    break;
                }
                at = behind;
            }
            index = index.next().unwrap_or(Index::FIRST);
            if index == first {
                break;
            }
        }
        if let Some(By::Neighbor(_)) = through {
            return Walked::InPart;
        }
        *next = None;
        Walked::Whole
    }

    /// The next ready work, and the next socket's turn. A direct interface
    /// grants this at once; a port without a buffer leaves it ready.
    pub fn poll_demand(&self, now: Instant) -> Option<Demand<B>> {
        self.demands(now, &()).next()
    }
}

/// The station that the frame of `due` goes to.
const fn leasing_peer(due: &Due) -> Eui48 {
    match due.frame {
        DueFrame::Reply { peer } => peer,
        DueFrame::Probe => Eui48::BROADCAST,
    }
}

/// Where a walk of the ready work stands: each source in turn, each read in
/// its own state, so the walk holds a few indices and no adapters.
#[derive(Clone, Copy, Debug)]
enum DemandAt<const CREDITS: usize, const NEIGHBORS: usize> {
    /// The next ARP reply owed, by its place in the list.
    Replies(usize),
    /// The next neighbor entry to look at for an owed request.
    Requests(Option<Index<NEIGHBORS>>),
    /// The DHCP client's owed message.
    Dhcp,
    /// The DHCP server's next reply owed after this serial (`None`: the
    /// oldest).
    Leasing(Option<Serial>),
    /// The next echo reply owed after this serial (`None`: the oldest).
    Echoes(Option<Serial>),
    /// What the routers are told of groups.
    Membership,
    /// The questions of names, from behind this serial on.
    Questions(Option<Serial>),
    /// The next answer to a stranger, by its place in the list.
    Answers(usize),
    /// The next connection to look at for a handshake or an acknowledgement.
    Acknowledgements(Option<RowIndex>),
    /// The `offset`-th from the core's cursor among the sockets and, behind
    /// them, the connections: a socket at running place `at` (`None`: its
    /// chain's head is next), or a connection's next text.
    Datagrams {
        offset: usize,
        at: Option<Index<CREDITS>>,
    },
    /// The first of each neighbor's in the socket `offset`, from the entry `from` on and then the first broadcast, but
    /// for those through `but`, of which one was told.
    Ways {
        offset: usize,
        from: By<NEIGHBORS>,
        but: By<NEIGHBORS>,
    },
    Done,
}

/// Whose datagrams a walk visits in a socket.
#[derive(Clone, Copy, Debug)]
enum Whom<const NEIGHBORS: usize> {
    /// Everybody's, the oldest first.
    Anybody,
    /// One station's: those through its entry of the neighbor table `at`, in every socket, and then those through the
    /// next entry by which it is known, until that is `first` again.
    Station {
        station: Eui48,
        first: Index<NEIGHBORS>,
        at: Index<NEIGHBORS>,
    },
    /// Of a station that no entry knows: nobody's.
    Nobody,
}

/// How much of the ready work a look went over.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Walked {
    /// All that there may be, or up to what it found.
    Whole,
    InPart,
}

/// Whether what comes to a source next is for the same buffer as what it has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Alike {
    /// All that it has is.
    All,
    /// It has something for another.
    Some,
}

impl<const CREDITS: usize, const NEIGHBORS: usize> DemandAt<CREDITS, NEIGHBORS> {
    /// The first of the sockets and the connections.
    const DATAGRAMS: Self = Self::Datagrams {
        offset: 0,
        at: None,
    };
}

/// Every piece of work ready now, as [`Core::demands`] walks it: control
/// first (ARP replies, requests, the DHCP client's message, the DHCP
/// server's replies, echo replies, what the routers are told of groups,
/// questions of names), then
/// datagrams from the socket whose turn it is.
pub struct Demands<
    's,
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T,
    C: ?Sized,
    S,
    X,
    N,
    G,
> {
    core: &'s Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>,
    now: Instant,
    count: &'s C,
    at: DemandAt<CREDITS, NEIGHBORS>,
    whom: Whom<NEIGHBORS>,
}

// A walk holds references and indices: a copy of one goes on from where it
// stood, with no bound on what it walks.
impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T,
    C: ?Sized,
    S,
    X,
    N,
    G,
> Clone for Demands<'_, 'm, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, C, S, X, N, G>
{
    fn clone(&self) -> Self {
        Self {
            core: self.core,
            now: self.now,
            count: self.count,
            at: self.at,
            whom: self.whom,
        }
    }
}

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T: Copy,
    C: Count + ?Sized,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    N: Looks,
    G: Hears,
> Demands<'_, 'm, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, C, S, X, N, G>
{
    /// Walk of each socket the datagrams to `station` alone, `near` first: an entry that may be its.
    fn only_to(&mut self, station: Eui48, near: Option<Index<NEIGHBORS>>) {
        let neighbors = &self.core.neighbors;
        let is_its = |at: &Index<NEIGHBORS>| {
            let found = neighbors.at(self.now, *at);
            found.is_some_and(|found| found.hardware.get() == station)
        };
        let first = near
            .filter(is_its)
            .or_else(|| neighbors.of_station(self.now, station, Index::FIRST));
        self.whom = first.map_or(Whom::Nobody, |first| Whom::Station {
            station,
            first,
            at: first,
        });
    }

    /// Every socket and connection was visited: on to the next entry of the station that is walked for.
    fn around(&mut self) {
        self.at = DemandAt::Done;
        if let Whom::Station { station, first, at } = self.whom {
            let neighbors = &self.core.neighbors;
            let behind = at
                .next()
                .and_then(|from| neighbors.of_station(self.now, station, from))
                .or_else(|| neighbors.of_station(self.now, station, Index::FIRST));
            if let Some(next) = behind
                && next != first
            {
                self.whom = Whom::Station {
                    station,
                    first,
                    at: next,
                };
                self.at = DemandAt::DATAGRAMS;
            }
        }
    }

    /// Behind the datagram `last` go on with the first of each other neighbor's in its socket.
    pub(crate) fn next_way(&mut self, last: Option<(RowIndex, RowIndex)>) {
        if let DemandAt::Datagrams {
            offset,
            at: Some(_),
        } = self.at
            && let Some((socket, place)) = last
        {
            let places = &socket.within::<SOCKETS>().entry(&self.core.sockets).places;
            if let Some(but) = places.way(place) {
                let from = By::Neighbor(Index::FIRST);
                self.at = DemandAt::Ways { offset, from, but };
            }
        }
    }

    /// Leave out what else waits in the socket whose datagram came last.
    pub(crate) fn next_source(&mut self) {
        if let DemandAt::Datagrams {
            offset,
            at: Some(_),
        } = self.at
        {
            self.at = DemandAt::Datagrams {
                offset: offset.saturating_add(1),
                at: None,
            };
        }
    }
}

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T: Copy,
    C: Count + ?Sized,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    N: Looks,
    G: Hears,
> Iterator for Demands<'_, 'm, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, C, S, X, N, G>
{
    type Item = Demand<B>;

    fn next(&mut self) -> Option<Demand<B>> {
        let mut next = None;
        self.step(&mut next);
        next.map(|Grant(demand)| demand)
    }
}

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T: Copy,
    C: Count + ?Sized,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    N: Looks,
    G: Hears,
> Demands<'_, 'm, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, C, S, X, N, G>
{
    /// Leave the next in `into`, or nothing. It is written where it stays.
    pub(crate) fn step(&mut self, into: &mut Option<Grant<B>>) {
        let core = self.core;
        let brand = core.brand;
        let control = |peer: Eui48, work: Work| Demand {
            peer,
            dscp: BEST_EFFORT,
            work,
            brand,
        };
        // Each step takes one source's next work or moves to the next
        // source: at most every source and every place once a call.
        loop {
            match self.at {
                DemandAt::Replies(index) => match core.replies.get(index) {
                    Some(reply) => {
                        self.at = DemandAt::Replies(index.saturating_add(1));
                        *into = Some(Grant(control(
                            reply.hardware.get(),
                            Work::Reply {
                                serial: reply.serial,
                            },
                        )));
                        return;
                    }
                    None => self.at = DemandAt::Requests(Some(Index::FIRST)),
                },
                DemandAt::Requests(from) => {
                    match from.and_then(|from| core.neighbors.owed_request_from(from)) {
                        Some(owed) => {
                            self.at = DemandAt::Requests(owed.index.next());
                            *into = Some(Grant(control(
                                Eui48::BROADCAST,
                                Work::Request {
                                    neighbor: owed.index.erased(),
                                    serial: owed.serial,
                                },
                            )));
                            return;
                        }
                        None => self.at = DemandAt::Dhcp,
                    }
                }
                DemandAt::Dhcp => {
                    self.at = DemandAt::Leasing(None);
                    let owed = core.address.client().and_then(|client| {
                        let serial = client.owed()?;
                        let peer = core.dhcp_peer(self.now, client)?;
                        client.message(self.now, serial)?;
                        Some((serial, peer))
                    });
                    if let Some((serial, peer)) = owed {
                        *into = Some(Grant(control(peer, Work::Dhcp { serial })));
                        return;
                    }
                }
                DemandAt::Leasing(after) => {
                    match core
                        .address
                        .server()
                        .and_then(|server| server.due_after(after))
                    {
                        Some(due) => {
                            self.at = DemandAt::Leasing(Some(due.serial));
                            *into = Some(Grant(control(
                                leasing_peer(&due),
                                Work::Leasing { serial: due.serial },
                            )));
                            return;
                        }
                        None => self.at = DemandAt::Echoes(None),
                    }
                }
                DemandAt::Echoes(after) => match core.echoes.next_after(after) {
                    Some(owed) => {
                        self.at = DemandAt::Echoes(Some(owed.serial));
                        // An echo whose neighbor is not known waits, as a
                        // datagram does.
                        if let Some(found) = core.neighbors.find(self.now, owed.hop) {
                            *into = Some(Grant(control(
                                found.hardware.get(),
                                Work::Echo {
                                    serial: owed.serial,
                                    found: found.holds(),
                                },
                            )));
                            return;
                        }
                    }
                    None => self.at = DemandAt::Membership,
                },
                DemandAt::Membership => {
                    self.at = DemandAt::Questions(None);
                    if let Some(demand) = core.membership_demand(self.now) {
                        *into = Some(Grant(demand));
                        return;
                    }
                }
                DemandAt::Questions(after) => match core.names.owed_after(after) {
                    Some(owed) => {
                        self.at = DemandAt::Questions(Some(owed.serial));
                        if let Some(found) = core.neighbors.find(self.now, owed.hop) {
                            *into = Some(Grant(control(
                                found.hardware.get(),
                                Work::Question {
                                    serial: owed.serial,
                                    found: found.holds(),
                                },
                            )));
                            return;
                        }
                    }
                    None => self.at = DemandAt::Answers(0),
                },
                DemandAt::Answers(nth) => match core.tcp.answer(nth) {
                    Some((which, peer)) => {
                        self.at = DemandAt::Answers(nth.saturating_add(1));
                        *into = Some(Grant(control(
                            peer.get(),
                            Work::Segment { which, found: None },
                        )));
                        return;
                    }
                    None => self.at = DemandAt::Acknowledgements(core.tcp.place(0)),
                },
                DemandAt::Acknowledgements(place) => {
                    let Some(place) = place else {
                        self.at = DemandAt::DATAGRAMS;
                        continue;
                    };
                    let next = core.tcp.before(place).saturating_add(1);
                    self.at = DemandAt::Acknowledgements(core.tcp.place(next));
                    if core.tcp.has(place) == Has::Something
                        && let Some(demand) = core.segment_demand(self.now, place, Carries::Control)
                    {
                        *into = Some(Grant(demand));
                        return;
                    }
                }
                DemandAt::Datagrams { offset, at } => {
                    let flows = SOCKETS.saturating_add(core.connections());
                    if offset >= flows {
                        self.around();
                        continue;
                    }
                    let index = core.cursor.wrapping_add(offset).checked_rem(flows);
                    let nth = index.and_then(|index| index.checked_sub(SOCKETS));
                    if let Some(nth) = nth
                        && core.tcp.any() == Has::Nothing
                    {
                        // None of the connections: on to the first socket behind them.
                        let behind = core.connections().saturating_sub(nth).max(1);
                        self.at = DemandAt::Datagrams {
                            offset: offset.saturating_add(behind),
                            at: None,
                        };
                        continue;
                    }
                    let place = nth.and_then(|nth| core.tcp.place(nth));
                    if let Some(place) = place {
                        self.at = DemandAt::Datagrams {
                            offset: offset.saturating_add(1),
                            at: None,
                        };
                        if core.tcp.has(place) == Has::Something
                            && let Some(demand) =
                                core.segment_demand(self.now, place, Carries::Text)
                        {
                            *into = Some(Grant(demand));
                            return;
                        }
                        continue;
                    }
                    let index = index.and_then(|index| Index::<SOCKETS>::new(index).ok());
                    let Some(index) = index else {
                        self.at = DemandAt::Datagrams {
                            offset: offset.saturating_add(1),
                            at: None,
                        };
                        continue;
                    };
                    let socket = index.entry(&core.sockets);
                    let here = match self.whom {
                        Whom::Anybody => socket.places.running_at(at),
                        Whom::Station { at: through, .. } => {
                            socket.places.through(By::Neighbor(through), at)
                        }
                        Whom::Nobody => None,
                    };
                    let Some((number, running, next)) = here else {
                        self.at = DemandAt::Datagrams {
                            offset: offset.saturating_add(1),
                            at: None,
                        };
                        continue;
                    };
                    self.at = match next {
                        Some(next) => DemandAt::Datagrams {
                            offset,
                            at: Some(next),
                        },
                        None => DemandAt::Datagrams {
                            offset: offset.saturating_add(1),
                            at: None,
                        },
                    };
                    counted(self.count, Count::walked);
                    if let Some(demand) =
                        core.datagram_demand(self.now, index, socket, number, running)
                    {
                        *into = Some(Grant(demand));
                        return;
                    }
                }
                DemandAt::Ways { offset, from, but } => {
                    let flows = SOCKETS.saturating_add(core.connections());
                    let index = core.cursor.wrapping_add(offset).checked_rem(flows);
                    let index = index.and_then(|index| Index::<SOCKETS>::new(index).ok());
                    let behind = DemandAt::Datagrams {
                        offset: offset.saturating_add(1),
                        at: None,
                    };
                    let Some(index) = index else {
                        self.at = behind;
                        continue;
                    };
                    // The entries in their order, and the broadcasts last.
                    self.at = match from {
                        By::Neighbor(from) => DemandAt::Ways {
                            offset,
                            from: from.next().map_or(By::Broadcast, By::Neighbor),
                            but,
                        },
                        By::Broadcast => behind,
                    };
                    if from == but {
                        continue;
                    }
                    let socket = index.entry(&core.sockets);
                    let Some((place, running, _)) = socket.places.through(from, None) else {
                        continue;
                    };
                    counted(self.count, Count::walked);
                    if let Some(demand) =
                        core.datagram_demand(self.now, index, socket, place, running)
                    {
                        *into = Some(Grant(demand));
                        return;
                    }
                }
                DemandAt::Done => {
                    *into = None;
                    return;
                }
            }
        }
    }
}
