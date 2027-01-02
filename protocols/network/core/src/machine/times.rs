//! What time brings: the next deadline, and what is over by then.

use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_network_wire::address::Ipv4Address;

use oer_portable_records_contracts_events::{EventSink, report};
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Index;

use crate::block::Pool;
use crate::dhcp::Client;
use crate::dhcp::server::Serves;
use crate::dns::Looks;
use crate::echo::IcmpDrop;
use crate::groups::Hears;
use crate::places::{Protection, Verdict, Waits};
use crate::tcp::connection::Works;
use crate::tcp::table::Streams;

use super::needs::{DataNeeds, end_waiting};
use super::sockets::Outcome;
use super::{Core, NetEvent};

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
    /// Advance to `now`: ask again for neighbors that expired under a waiting
    /// datagram, and end what waited for one that never answered. This comes
    /// first at every time [`Self::poll_deadline`] names, and before
    /// [`Self::demands`] at a later `now`: an address past its life is no work
    /// until this has asked for it again.
    ///
    /// The DHCP client's times come here too: a lease past its end goes, and
    /// the work that waited on its address ends [`Outcome::Readdressed`].
    pub fn tick(
        &mut self,
        now: Instant,
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        let due = self.address.client().and_then(Client::deadline);
        if due.is_some_and(|due| now >= due) {
            self.tick_dhcp(now, pool, events);
        }
        if let Some(server) = self.address.server_mut() {
            server.tick(now, &mut self.serial, |event| {
                report(events, || NetEvent::Leasing(event));
            });
        }
        let segment_size = self.segment_size();
        let ends = self.tcp.ends();
        self.tcp.tick(now, segment_size, pool);
        if self.tcp.ends() != ends {
            self.neighbors_moved();
            self.forget_unneeded();
        }
        let mut changes = self.neighbor_changes;
        let dhcp = self.address.dhcp_hop();
        // Most of the time nobody's time came, which one walk of the table says.
        let is_due = self.neighbors.is_due(now);
        // An expired neighbor some work still needs is asked again.
        let needs = DataNeeds {
            sockets: [&self.sockets, &[]],
            apart: None,
            echoes: &self.echoes,
            connections: &self.tcp,
            names: &self.names,
        };
        for at in Index::every().take_while(|_| is_due) {
            if let Some(address) = self.neighbors.expired(now, at)
                && (needs.asks(Some(at), address) || dhcp == Some(address))
            {
                self.neighbors.reask(now, at, address, self.serial.next());
                changes = changes.wrapping_add(1);
            }
        }
        // A renewal's neighbor that is neither known nor asked for is asked
        // for: the reserve keeps an entry for it. So is a connection's, whose
        // last question nobody answered: its own patience ends it, no
        // neighbor's.
        let streams = (0..self.tcp.places()).filter_map(|nth| {
            let place = needs.connections.place(nth)?;
            let (hop, works) = needs.connections.hop(place)?;
            (works == Works::Now).then_some(hop)
        });
        for hop in dhcp.into_iter().chain(streams) {
            if !self.neighbors.holds(hop) {
                let serial = self.serial.next();
                self.neighbors.ask(now, hop, serial, |at, address| {
                    needs.keeps(Some(at), address) || address == hop
                });
            }
        }
        let sockets = &mut self.sockets;
        let echoes = &mut self.echoes;
        let tcp = &mut self.tcp;
        let names = &mut self.names;
        let mut client = self.address.client_mut();
        if is_due {
            self.neighbors.tick(now, |address| {
                end_waiting(sockets, address, Outcome::Unreachable, pool);
                tcp.unreachable(address, pool);
                names.unreachable(now, address);
                echoes.take_through(address, |owed| {
                    pool.give(owed.block);
                    report(events, || NetEvent::Icmp(IcmpDrop::Unreachable));
                });
                // The server's neighbor never answered: the renewal never went,
                // so it counts as refused, and its next try comes at its time.
                if dhcp == Some(address)
                    && let Some(client) = client.as_deref_mut()
                    && let Some(owed) = client.owed()
                {
                    client.refused(now, owed);
                }
                changes = changes.wrapping_add(1);
            });
        }
        self.neighbor_changes = changes;
        self.groups.tick(now);
        self.names_go_on(now);
    }

    /// The DHCP client's part of [`Self::tick`], once a time of its own has come: rare, and
    /// apart from the turn's own path. Whatever else moves the client (a server's message, the
    /// link, what became of its own) settles what follows where it is heard.
    #[cold]
    #[inline(never)]
    fn tick_dhcp(
        &mut self,
        now: Instant,
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        let address = self.address.ipv4();
        let Some(client) = self.address.client_mut() else {
            return;
        };
        let before = client.state();
        client.tick(now, &mut self.serial);
        let moved = client.state() != before;
        if moved {
            self.configured();
        }
        self.readdressed(address, pool, events);
        self.forget_unneeded();
    }

    /// End what waited too long ([`Age`](crate::Age)) at `now`. `sleeps` says of a station for how
    /// long it may sleep before it takes a frame ([`FramePort::sleeps`]), and is asked of a work
    /// alone whose age is over.
    ///
    /// Rare, and apart from the turn's own path.
    ///
    /// [`FramePort::sleeps`]: oer_protocols_network_contracts_ethernet::FramePort::sleeps
    #[cold]
    #[inline(never)]
    pub(crate) fn expire(
        &mut self,
        now: Instant,
        sleeps: impl Fn(Eui48) -> Duration,
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        let age = self.station.age.get();
        let neighbors = &self.neighbors;
        // The age begins as a sleeper wakes: what was accepted right behind its last beacon would
        // else end with the beacon that tells it. A broadcast, and a neighbor that is not known,
        // wait for nobody who sleeps.
        let patience = |hop: Option<Ipv4Address>| {
            let known = hop.and_then(|hop| neighbors.find(now, hop));
            known.map_or(age, |found| {
                age.saturating_add(sleeps(found.hardware.get()))
            })
        };
        let mut ended = Protection::NoneHeld;
        for socket in &mut self.sockets {
            let swept = socket.places.each(|command| {
                let waits = command.waits();
                if waits.until() > now {
                    // Every work behind one that waits for nobody was accepted later.
                    return if waits.patience == age {
                        Verdict::Last
                    } else {
                        Verdict::Stays
                    };
                }
                let patience = patience(command.hop());
                if (Waits { patience, ..waits }).until() > now {
                    command.be_patient(patience);
                    return Verdict::Stays;
                }
                Verdict::Ends(Outcome::Expired)
            });
            if swept.ended != 0 {
                pool.take_home();
            }
            if swept.protection == Protection::Ended {
                ended = Protection::Ended;
            }
        }
        self.echoes.expire(
            now,
            |hop| patience(Some(hop)),
            |owed| {
                pool.give(owed.block);
                report(events, || NetEvent::Icmp(IcmpDrop::Expired));
            },
        );
        if ended == Protection::Ended {
            self.neighbors_moved();
        }
        self.forget_unneeded();
    }

    /// When the first work's time is over, as far as it is known ([`Self::expire`]).
    ///
    /// A socket's works run in the order they were accepted, so the first of them that waits for
    /// nobody who sleeps is the first of those: the look ends there.
    pub(crate) fn oldest(&self) -> Option<Instant> {
        let age = self.station.age.get();
        let works = self.sockets.iter().filter_map(|socket| {
            let mut first = None;
            for (_, running) in socket.places.running() {
                let waits = running.command.waits();
                let until = waits.until();
                first = Some(first.map_or(until, |first: Instant| first.min(until)));
                if waits.patience == age {
                    break;
                }
            }
            first
        });
        works.chain(self.echoes.deadline()).min()
    }

    /// When [`Self::tick`] or [`Self::expire`] has work: a work's age, a request's time, the end of the life
    /// of a neighbor a datagram, a reply or a connection's segment needs, a
    /// DHCP time, or a connection's. Nothing else
    /// makes demand appear.
    pub fn poll_deadline(&self) -> Option<Instant> {
        let needs = self.data_needs();
        let dhcp = self.address.dhcp_hop();
        let neighbors = self
            .neighbors
            .deadline(|at, address| needs.asks(Some(at), address) || dhcp == Some(address));
        let client = self.address.client().and_then(Client::deadline);
        let server = self.address.server().and_then(|server| server.deadline());
        let tcp = self.tcp.deadline();
        let names = self.names.deadline();
        let groups = self.groups.deadline();
        [neighbors, client, server, tcp, names, groups, self.oldest()]
            .into_iter()
            .flatten()
            .min()
    }
}
