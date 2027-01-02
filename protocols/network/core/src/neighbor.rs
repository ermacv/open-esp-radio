//! The neighbor table: IPv4 addresses to Ethernet addresses.
//!
//! SOURCE: RFC 826 (Packet Reception); RFC 1122, 2.3.2.1 for the one request
//! per second per destination.

use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::{Index, RowIndex};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_network_wire::address::Ipv4Address;

use crate::serial::Serial;

/// Requests before a neighbor counts as unreachable.
pub(crate) const REQUESTS: u8 = 3;

/// RFC 1122, 2.3.2.1: at most one request per second per destination.
const RETRY: Duration = Duration::from_secs(1);

/// How long a link's door may yet be shut: an access point takes a station's data only once it opened its port, up to
/// 119 ms behind the handshake's last message as seen on the stand, and the station cannot see that. A question whose
/// first went so soon behind the link is repeated after as long, once.
///
/// DEPARTURE: RFC 1122, 2.3.2.1, recommends one question a second for each destination at the most, and has it that a
/// flood of them MUST be prevented. Here two go in the first second of a link, the second only where the first had no
/// answer: what waits for a neighbor as the link comes up would wait a second more for a question that nobody heard. The
/// owner's word, 2027-01-01.
const DOOR: Duration = Duration::from_millis(250);
const LIFETIME: Duration = Duration::from_secs(60);

// `Free` is a zero octet: an empty table is one stretch of zeroes then, and is written where the core stays. One that is
// not is moved into it whole, whatever its length.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Entry {
    Free,
    Asking {
        address: Ipv4Address,
        /// This resolution's: a grant names it and no later one.
        serial: Serial,
        /// Those that the port took, but for one at the door.
        requests: u8,
        door: Door,
        next: Instant,
        /// A request is owed to the port.
        owed: bool,
    },
    Known {
        address: Ipv4Address,
        hardware: IndividualAddress,
        expires: Instant,
    },
}

/// The question that goes while the link's door may be shut ([`DOOR`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Door {
    /// None went.
    Untried,
    /// One did, and counts for none of the [`REQUESTS`].
    Knocked,
}

/// What a look for an address found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Look<const N: usize> {
    /// In this entry.
    Known(Index<N>),
    /// It is asked for already, in this entry.
    Asking(Index<N>),
    /// Nothing, and this entry is the one to ask for it in.
    Room(Index<N>),
    /// Every entry holds a neighbor a datagram needs, so this one cannot be.
    Full,
}
/// A request the table owes the port.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Owed<const N: usize> {
    pub(crate) index: Index<N>,
    pub(crate) address: Ipv4Address,
    /// Its resolution's.
    pub(crate) serial: Serial,
}

impl<const N: usize> Owed<N> {
    /// What the `entry` at `index` owes.
    const fn of(index: Index<N>, entry: &Entry) -> Option<Self> {
        match *entry {
            Entry::Asking {
                address,
                serial,
                owed: true,
                ..
            } => Some(Self {
                index,
                address,
                serial,
            }),
            _ => None,
        }
    }
}

/// What a packet taught the table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Learned {
    /// Where its sender is.
    Neighbor,
    /// Nothing: a stranger's packet was for another, or no entry is free.
    Nothing,
}

/// The count of known-entry changes past which a finding never holds again.
const EXHAUSTED: u32 = u32::MAX;

/// How often a neighbor was written until a moment: found, moved, or known for longer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NeighborWrites(u32);

impl NeighborWrites {
    /// Whether none was written from `then` until this: every datagram that waited for its neighbor waits still.
    /// Past the last write that is counted it says so of no two moments.
    pub const fn none_since(self, then: Self) -> bool {
        self.0 != EXHAUSTED && self.0 == then.0
    }
}

/// What a look at the table found of an address, and while it holds: until
/// its entry expires, as long as no known entry changed meanwhile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Found {
    pub(crate) hardware: IndividualAddress,
    known: u32,
    expires: Instant,
}

/// While what a look found holds: its station address goes apart, with
/// the work it was found for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Holds {
    known: u32,
    expires: Instant,
}

impl Found {
    /// While it holds.
    pub(crate) const fn holds(&self) -> Holds {
        Holds {
            known: self.known,
            expires: self.expires,
        }
    }
}

/// The table.
#[derive(Debug)]
pub(crate) struct Neighbors<const N: usize> {
    entries: [Entry; N],
    /// Moves with every write of a known entry and every replacement of one:
    /// while it stands, the known entries are as they were. It never comes
    /// back to a value it had: at [`EXHAUSTED`] it stops, and from then on
    /// nothing found holds, so every frame looks again.
    known: u32,
    /// When the link came up, if one did.
    linked: Option<Instant>,
}

/// Whom an ARP packet was for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ArpTarget {
    Us,
    Other,
}

impl<const N: usize> Neighbors<N> {
    pub(crate) const fn new() -> Self {
        Self {
            entries: [Entry::Free; N],
            known: 0,
            linked: None,
        }
    }

    #[cfg(test)]
    pub(crate) const fn entries(&self) -> &impl core::fmt::Debug {
        &self.entries
    }

    /// Forget every entry, as a new network's table: what was found in it
    /// holds no more.
    pub(crate) fn forget(&mut self) {
        self.entries = [Entry::Free; N];
        self.moved();
    }

    /// The link is another one at `now`, and may be another network's: nobody is known to be where they were. What
    /// was known is past its life, so work that needs it asks for it again, and what was asked for is asked for
    /// from the first request on.
    pub(crate) fn on_another_link(&mut self, now: Instant) {
        self.linked = Some(now);
        for entry in &mut self.entries {
            match entry {
                Entry::Known { expires, .. } => *expires = now,
                Entry::Asking {
                    requests,
                    door,
                    next,
                    owed,
                    ..
                } => (*requests, *door, *next, *owed) = (0, Door::Untried, now, true),
                Entry::Free => {}
            }
        }
        self.moved();
    }

    fn moved(&mut self) {
        // Saturating, never wrapping: a count that came back would make an
        // old finding hold again for an address now elsewhere.
        self.known = self.known.saturating_add(1);
    }

    /// Where `address` is, while that is known.
    pub(crate) fn hardware(&self, now: Instant, address: Ipv4Address) -> Option<IndividualAddress> {
        self.find(now, address).map(|found| found.hardware)
    }

    /// What is known of the one in the entry `at`, as [`Self::find`] would find it: for work that protects the entry,
    /// which so is its neighbor's.
    pub(crate) fn at(&self, now: Instant, at: Index<N>) -> Option<Found> {
        match at.read(&self.entries) {
            Entry::Known {
                hardware, expires, ..
            } if now < expires => Some(Found {
                hardware,
                known: self.known,
                expires,
            }),
            _ => None,
        }
    }

    /// The entry of `address`: known, alive or expired, or asked for.
    pub(crate) fn place_of(&self, address: Ipv4Address) -> Option<Index<N>> {
        Index::every().find(|at| match at.read(&self.entries) {
            Entry::Known { address: held, .. } | Entry::Asking { address: held, .. } => {
                held == address
            }
            Entry::Free => false,
        })
    }

    /// The first entry from `from` on by which `station` is known now.
    pub(crate) fn of_station(
        &self,
        now: Instant,
        station: Eui48,
        from: Index<N>,
    ) -> Option<Index<N>> {
        core::iter::successors(Some(from), |at| at.next()).find(|at| {
            self.at(now, *at)
                .is_some_and(|found| found.hardware.get() == station)
        })
    }

    /// Where `address` is, while that is known, and while that holds.
    pub(crate) fn find(&self, now: Instant, address: Ipv4Address) -> Option<Found> {
        self.entries.iter().find_map(|entry| match *entry {
            Entry::Known {
                address: known,
                hardware,
                expires,
            } if known == address && now < expires => Some(Found {
                hardware,
                known: self.known,
                expires,
            }),
            _ => None,
        })
    }

    /// The writes of known entries until now.
    pub(crate) const fn writes(&self) -> NeighborWrites {
        NeighborWrites(self.known)
    }

    /// Whether a look that found `holds` still holds at `now`: no known
    /// entry changed since, and its entry has not expired. A look then would
    /// find the same. Once
    /// the count is exhausted nothing holds.
    pub(crate) fn holds_still(&self, holds: &Holds, now: Instant) -> bool {
        self.known != EXHAUSTED && holds.known == self.known && now < holds.expires
    }

    /// Find `address`, or begin asking for it, as [`Self::look`] says.
    pub(crate) fn resolve(
        &mut self,
        now: Instant,
        address: Ipv4Address,
        serial: Serial,
        needed: impl Fn(Index<N>, Ipv4Address) -> bool,
    ) -> Look<N> {
        let look = self.look(now, address, needed);
        if let Look::Room(index) = look {
            self.ask_in(index, now, address, serial);
        }
        look
    }

    /// What is known of `address`, or the entry to ask for it in: its own
    /// expired one, a free one, or the known one that expires first among those
    /// `needed` says no datagram holds. An accepted datagram's neighbor is never
    /// evicted, so one datagram never asks another's neighbor away.
    pub(crate) fn look(
        &self,
        now: Instant,
        address: Ipv4Address,
        needed: impl Fn(Index<N>, Ipv4Address) -> bool,
    ) -> Look<N> {
        for (at, entry) in Index::every().zip(&self.entries) {
            match *entry {
                Entry::Known {
                    address: known,
                    expires,
                    ..
                } if known == address && now < expires => return Look::Known(at),
                Entry::Asking { address: asked, .. } if asked == address => {
                    return Look::Asking(at);
                }
                Entry::Known { .. } | Entry::Asking { .. } | Entry::Free => {}
            }
        }
        self.room_for(address, needed)
            .map_or(Look::Full, Look::Room)
    }

    /// Begin asking for `address`, which has no entry, where
    /// [`Self::resolve`] would. With every entry needed nothing is asked: a
    /// later tick comes to it again.
    pub(crate) fn ask(
        &mut self,
        now: Instant,
        address: Ipv4Address,
        serial: Serial,
        needed: impl Fn(Index<N>, Ipv4Address) -> bool,
    ) {
        if let Some(index) = self.room_for(address, needed) {
            self.ask_in(index, now, address, serial);
        }
    }

    /// The entry to ask for `address` in, if there is one.
    fn room_for(
        &self,
        address: Ipv4Address,
        needed: impl Fn(Index<N>, Ipv4Address) -> bool,
    ) -> Option<Index<N>> {
        let mut oldest: Option<(Index<N>, Instant)> = None;
        let mut free = None;
        let mut own = None;
        for (index, entry) in Index::every().zip(&self.entries) {
            match *entry {
                Entry::Known {
                    address: known,
                    expires,
                    ..
                } => {
                    if known == address {
                        own = Some(index);
                    }
                    if !needed(index, known) && oldest.is_none_or(|(_, at)| expires < at) {
                        oldest = Some((index, expires));
                    }
                }
                Entry::Asking { .. } => {}
                Entry::Free => free = free.or(Some(index)),
            }
        }
        own.or(free).or(oldest.map(|(index, _)| index))
    }

    /// Ask for `address` in the entry `index`, whatever it held.
    fn ask_in(&mut self, index: Index<N>, now: Instant, address: Ipv4Address, serial: Serial) {
        let entry = index.slot(&mut self.entries);
        let replaced = matches!(entry, Entry::Known { .. });
        *entry = Self::asking(now, address, serial);
        if replaced {
            self.moved();
        }
    }

    const fn asking(now: Instant, address: Ipv4Address, serial: Serial) -> Entry {
        Entry::Asking {
            address,
            serial,
            requests: 0,
            door: Door::Untried,
            next: now,
            owed: true,
        }
    }

    /// Whether `address` has an entry of its own: known, alive or expired
    /// (which [`Self::resolve`] asks for again in place), or asked for.
    pub(crate) fn holds(&self, address: Ipv4Address) -> bool {
        self.place_of(address).is_some()
    }

    /// The entries whose address `needed` names.
    pub(crate) fn count(&self, needed: impl Fn(Index<N>, Ipv4Address) -> bool) -> usize {
        Index::every()
            .zip(&self.entries)
            .filter(|(at, entry)| match **entry {
                Entry::Known { address, .. } | Entry::Asking { address, .. } => {
                    needed(*at, address)
                }
                Entry::Free => false,
            })
            .count()
    }

    /// Forget requests nothing needs any more. An entry is asked for only
    /// while something does, so a refused port holds no entry for a closed socket.
    pub(crate) fn forget_unneeded(&mut self, needed: impl Fn(Index<N>, Ipv4Address) -> bool) {
        for (at, entry) in Index::every().zip(&mut self.entries) {
            if let Entry::Asking { address, .. } = *entry
                && !needed(at, address)
            {
                *entry = Entry::Free;
            }
        }
    }

    /// Whether an entry expired by `now`, or the time of a question came: [`Self::expired`] or [`Self::tick`] has work.
    pub(crate) fn is_due(&self, now: Instant) -> bool {
        self.entries.iter().any(|entry| match *entry {
            Entry::Known { expires, .. } => now >= expires,
            Entry::Asking { next, owed, .. } => !owed && now >= next,
            Entry::Free => false,
        })
    }

    /// The address of the known entry `at`, if it expired by `now`: what [`Self::reask`] asks again for.
    pub(crate) fn expired(&self, now: Instant, at: Index<N>) -> Option<Ipv4Address> {
        match at.read(&self.entries) {
            Entry::Known {
                address, expires, ..
            } if now >= expires => Some(address),
            _ => None,
        }
    }

    /// Ask again for `address` in its expired entry `at`.
    pub(crate) fn reask(
        &mut self,
        now: Instant,
        at: Index<N>,
        address: Ipv4Address,
        serial: Serial,
    ) {
        self.ask_in(at, now, address, serial);
    }

    /// Note `address` at `hardware`. RFC 826 merges what it knows, and adds
    /// an entry only when the packet was for us ([`ArpTarget::Us`]).
    pub(crate) fn learn(
        &mut self,
        now: Instant,
        address: Ipv4Address,
        hardware: IndividualAddress,
        target: ArpTarget,
    ) -> Learned {
        let known = Entry::Known {
            address,
            hardware,
            expires: now.saturating_add(LIFETIME),
        };
        let held = self.entries.iter_mut().find(|entry| match **entry {
            Entry::Asking { address: held, .. } | Entry::Known { address: held, .. } => {
                held == address
            }
            Entry::Free => false,
        });
        let entry = match held {
            Some(entry) => entry,
            None if target == ArpTarget::Us => {
                match self.entries.iter_mut().find(|entry| **entry == Entry::Free) {
                    Some(entry) => entry,
                    None => return Learned::Nothing,
                }
            }
            None => return Learned::Nothing,
        };
        *entry = known;
        self.moved();
        Learned::Neighbor
    }

    /// The first request owed from `from` on, in the table's order.
    pub(crate) fn owed_request_from(&self, from: Index<N>) -> Option<Owed<N>> {
        core::iter::successors(Some(from), |index| index.next())
            .find_map(|index| Owed::of(index, index.entry(&self.entries)))
    }

    /// The requests owed.
    #[cfg(test)]
    pub(crate) fn owed_requests(&self) -> impl Iterator<Item = Owed<N>> + Clone + '_ {
        Index::every()
            .zip(&self.entries)
            .filter_map(|(index, entry)| Owed::of(index, entry))
    }

    /// Whether any request is owed: a look at each entry, as
    /// [`Self::owed_requests`] makes.
    pub(crate) fn owes_request(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| matches!(entry, Entry::Asking { owed: true, .. }))
    }

    /// The port took the request of `resolution` at `at`.
    pub(crate) fn request_accepted(&mut self, at: RowIndex, resolution: Serial, now: Instant) {
        let may_be_shut = self
            .linked
            .is_some_and(|linked| now < linked.saturating_add(DOOR));
        if let Entry::Asking {
            serial,
            requests,
            door,
            next,
            owed,
            ..
        } = at.within().slot(&mut self.entries)
            && *serial == resolution
        {
            if may_be_shut && *requests == 0 && *door == Door::Untried {
                *door = Door::Knocked;
                *next = now.saturating_add(DOOR);
            } else {
                *requests = requests.saturating_add(1);
                *next = now.saturating_add(RETRY);
            }
            *owed = false;
        }
    }

    /// The port refused the request of `resolution` at `at` for good: this resolution
    /// ends here, and its address comes back. Nothing asks in its name, so a
    /// later resolution of that address is a new one.
    pub(crate) fn request_refused(
        &mut self,
        at: RowIndex,
        resolution: Serial,
    ) -> Option<Ipv4Address> {
        let entry = at.within().slot(&mut self.entries);
        match *entry {
            Entry::Asking {
                address, serial, ..
            } if serial == resolution => {
                *entry = Entry::Free;
                Some(address)
            }
            _ => None,
        }
    }

    /// Ask again where the time came. Each address given up goes to `gave_up`.
    pub(crate) fn tick(&mut self, now: Instant, mut gave_up: impl FnMut(Ipv4Address)) {
        for entry in &mut self.entries {
            if let Entry::Asking {
                address,
                requests,
                next,
                owed,
                ..
            } = entry
                && !*owed
                && now >= *next
            {
                if *requests >= REQUESTS {
                    gave_up(*address);
                    *entry = Entry::Free;
                } else {
                    *owed = true;
                }
            }
        }
    }

    /// When the next request, end, or expiry of a neighbor `needed` falls
    /// due.
    pub(crate) fn deadline(
        &self,
        needed: impl Fn(Index<N>, Ipv4Address) -> bool,
    ) -> Option<Instant> {
        Index::every()
            .zip(&self.entries)
            .filter_map(|(at, entry)| match *entry {
                Entry::Asking {
                    next, owed: false, ..
                } => Some(next),
                Entry::Known {
                    address, expires, ..
                } if needed(at, address) => Some(expires),
                _ => None,
            })
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_protocols_ieee802_wire::Eui48;

    const PEER: [u8; 4] = [192, 0, 2, 2];
    const FIRST: [u8; 6] = [2, 0, 0, 0, 0, 2];
    const MOVED: [u8; 6] = [2, 0, 0, 0, 0, 3];

    fn station(octets: [u8; 6]) -> IndividualAddress {
        IndividualAddress::for_interface(Eui48::new(octets)).unwrap()
    }

    fn at(seconds: u64) -> Instant {
        Instant::from_micros(seconds * 1_000_000)
    }

    /// An expired neighbor is asked for in the entry it had: the others stay
    /// as they are.
    #[test]
    fn an_expired_neighbor_is_asked_for_in_its_own_entry() {
        let (peer, other) = (Ipv4Address::new(PEER), Ipv4Address::new([192, 0, 2, 3]));
        let mut table = Neighbors::<2>::new();
        for (address, hardware) in [(peer, FIRST), (other, MOVED)] {
            let learned = table.learn(at(0), address, station(hardware), ArpTarget::Us);
            assert_eq!(learned, Learned::Neighbor);
        }
        // The first is heard again, so the second expires alone.
        table.learn(at(30), peer, station(FIRST), ArpTarget::Us);
        let now = at(60);
        assert!(!table.is_due(at(59)) && table.is_due(now));
        let second = Index::constant::<1>();
        let expired = [Index::FIRST, second].map(|entry| table.expired(now, entry));
        assert_eq!(expired, [None, Some(other)]);
        table.reask(now, second, other, crate::serial::Serials::new().next());
        // The request is owed already, so nothing is due until it went and its time came.
        assert!(!table.is_due(now));
        assert_eq!(
            table.look(now, peer, |_, _| true),
            Look::Known(Index::FIRST)
        );
        assert_eq!(
            table.look(now, other, |_, _| true),
            Look::Asking(Index::constant::<1>())
        );
    }

    /// A finding taken at a count of 0, then the count driven to its end
    /// and the peer moved: with a wrapping count the move would bring it
    /// back to 0 and the old finding would hold for the old station. It
    /// does not: the move is seen, and a look finds the new station.
    #[test]
    fn a_finding_never_holds_again_once_the_count_is_exhausted() {
        let mut table = Neighbors::<2>::new();
        assert_eq!(
            table.learn(at(0), Ipv4Address::new(PEER), station(FIRST), ArpTarget::Us),
            Learned::Neighbor
        );
        table.known = 0;
        let found = table.find(at(1), Ipv4Address::new(PEER)).unwrap();
        assert!(table.holds_still(&found.holds(), at(1)));
        table.known = EXHAUSTED - 1;
        assert_eq!(
            table.learn(at(1), Ipv4Address::new(PEER), station(MOVED), ArpTarget::Us),
            Learned::Neighbor
        );
        assert_eq!(
            table.learn(at(1), Ipv4Address::new(PEER), station(MOVED), ArpTarget::Us),
            Learned::Neighbor,
            "a write past the end"
        );
        assert!(
            !table.holds_still(&found.holds(), at(1)),
            "the old station's finding holds no more"
        );
        assert_eq!(
            table.hardware(at(1), Ipv4Address::new(PEER)),
            Some(station(MOVED))
        );
        assert_eq!(table.known, EXHAUSTED, "the count stays at its end");
    }

    /// At the end of the count a fresh finding holds neither: every frame
    /// looks again, and a look is always right.
    #[test]
    fn at_the_end_of_the_count_nothing_found_holds() {
        let mut table = Neighbors::<2>::new();
        table.known = EXHAUSTED;
        assert_eq!(
            table.learn(at(0), Ipv4Address::new(PEER), station(FIRST), ArpTarget::Us),
            Learned::Neighbor
        );
        let found = table.find(at(1), Ipv4Address::new(PEER)).unwrap();
        assert_eq!(found.hardware, station(FIRST));
        assert!(!table.holds_still(&found.holds(), at(1)));
    }

    /// An entry that asks for another by now keeps what it owes, whatever is said of the resolution
    /// that had it before.
    #[test]
    fn what_became_of_an_earlier_resolution_is_nothing_to_the_entrys_next() {
        let mut table = Neighbors::<1>::new();
        let mut serials = crate::serial::Serials::new();
        let (first, second) = (serials.next(), serials.next());
        table.ask(at(0), Ipv4Address::new(PEER), first, |_, _| true);
        let asked = table.owed_request_from(Index::FIRST).unwrap();
        assert_eq!(asked.serial, first);
        table.forget_unneeded(|_, _| false);
        let other = Ipv4Address::new([192, 0, 2, 3]);
        table.ask(at(0), other, second, |_, _| true);
        table.request_accepted(asked.index.erased(), first, at(0));
        assert_eq!(table.request_refused(asked.index.erased(), first), None);
        let owed = table.owed_request_from(Index::FIRST).unwrap();
        assert_eq!((owed.address, owed.serial), (other, second));
        table.request_accepted(owed.index.erased(), second, at(0));
        assert_eq!(table.owed_request_from(Index::FIRST), None);
    }
}
