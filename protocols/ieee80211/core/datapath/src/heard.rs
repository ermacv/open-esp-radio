//! What a controller reads of a received unit that it was lent: a management frame or EAPOL, with
//! the ticket that brings the word back that it was read.
//!
//! A unit holds one of the port's staging places until it is dropped, and a controller reads it on
//! another level. So few are out at once ([`UnitDesk`]), and what anybody can forge never takes
//! the last of them. Nothing that was lent is taken back for a frame that comes later: the later
//! one is dropped, and counted. The MAC acknowledged it, so nobody sends it again.

use oer_portable_values_bounded::Index;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{Received, RxHead, VifRole};

use crate::engine::FrameOf;

/// What a frame for a controller proves, and so which tickets it may take.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Class {
    /// Nothing, not even whom it is from: of somebody who joins, or overheard.
    Stranger,
    /// The same, the word alone that an address without a link sends as one that has it ([`Stranger`]). One is out at a
    /// time, whoever sent it: so a flood of forged addresses leaves a ticket to who joins.
    Lost,
    /// Nothing, but it is in the name of a linked peer, or of the access point that the station
    /// joins.
    Open,
    /// The same, a beacon: the next one says it again.
    Beacon,
    /// Nothing, but it is EAPOL in the open, in the name of a peer whose handshake is not over, or of the access
    /// point that the station joins: its key comes of such messages.
    Handshake,
    /// It was verified under its peer's key.
    Proven,
}

/// How many units a controller holds unread at the most, of which kinds. Each number holds the ones
/// before it: with `strangers` at two and `all` at four, two frames of strangers leave two
/// tickets to those who are known.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Shares {
    strangers: u8,
    known: u8,
    all: u8,
}

impl Shares {
    /// `STRANGERS` of strangers, `KNOWN` with the open frames in a peer's name, `ALL` with a
    /// handshake's and what is proven.
    pub const fn constant<const STRANGERS: u8, const KNOWN: u8, const ALL: u8>() -> Self {
        const {
            if STRANGERS == 0 || STRANGERS > KNOWN || KNOWN > ALL {
                panic!("a share holds the one before it, and each has a unit");
            }
        }
        Self {
            strangers: STRANGERS,
            known: KNOWN,
            all: ALL,
        }
    }

    /// The most that are out behind one of `class`.
    const fn of(self, class: Class) -> u8 {
        match class {
            Class::Stranger | Class::Lost => self.strangers,
            Class::Open | Class::Beacon => self.known,
            Class::Handshake | Class::Proven => self.all,
        }
    }
}

/// Whose an unread unit is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Whose {
    address: Eui48,
    class: Class,
}

/// Where a ticket is.
#[derive(Debug)]
enum Place<T> {
    Home(T),
    /// With a unit that the controller has.
    Out(Whose),
}

/// The frames that found no ticket, each count saturating.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Unheard {
    pub strangers: u16,
    pub open: u16,
    pub beacons: u16,
    pub handshakes: u16,
    pub proven: u16,
}

impl Unheard {
    /// One more of `class`.
    const fn count(&mut self, class: Class) {
        let count = match class {
            Class::Stranger | Class::Lost => &mut self.strangers,
            Class::Open => &mut self.open,
            Class::Beacon => &mut self.beacons,
            Class::Handshake => &mut self.handshakes,
            Class::Proven => &mut self.proven,
        };
        *count = count.saturating_add(1);
    }
}

/// The tickets of the units that a controller is lent, `UNITS` of them, by the radio's end of its
/// lane. They are the installation's: the frames of both roles take them.
#[derive(Debug)]
pub struct UnitDesk<T, const UNITS: usize> {
    places: [Place<T>; UNITS],
    shares: Shares,
    unheard: Unheard,
}

impl<T, const UNITS: usize> UnitDesk<T, UNITS> {
    /// All `tickets` home, for a port of `STAGING` places whose peers' receive windows are
    /// `WINDOW` long: with a window retained and every unit out a place stays free, through which
    /// the ring is read.
    pub fn new<const WINDOW: usize, const STAGING: usize>(
        tickets: [T; UNITS],
        shares: Shares,
    ) -> Self {
        const {
            if WINDOW.saturating_add(UNITS) >= STAGING {
                panic!("a window and the units of a controller leave the ring a place");
            }
        }
        Self {
            places: tickets.map(Place::Home),
            shares,
            unheard: Unheard::default(),
        }
    }

    /// The unit of `read` is home.
    pub fn back(&mut self, UnitRead { ticket, place }: UnitRead<T, UNITS>) {
        *place.slot(&mut self.places) = Place::Home(ticket);
    }

    /// Whether none is unread: a run begins so.
    pub fn is_whole(&self) -> bool {
        self.out().next().is_none()
    }

    /// The frames that found no ticket.
    pub const fn unheard(&self) -> Unheard {
        self.unheard
    }

    #[optimize(speed)] fn out(&self) -> impl Iterator<Item = Whose> {
        self.places.iter().filter_map(|place| match place {
            Place::Home(_) => None,
            Place::Out(whose) => Some(*whose),
        })
    }

    /// Whether a frame of `whose`, for the interface of `role`, may wait beside those that are out.
    fn admits(&self, whose: Whose, role: VifRole) -> bool {
        let out = self.out().count();
        if out >= usize::from(self.shares.of(whose.class)) {
            return false;
        }
        let same = |classes: &[Class]| {
            self.out()
                .filter(|other| other.address == whose.address && classes.contains(&other.class))
                .count()
        };
        // A station has one peer, whose name is the one that is forged.
        let open = match role {
            VifRole::Station => 2,
            VifRole::AccessPoint => 1,
        };
        match whose.class {
            Class::Stranger => same(&[Class::Stranger]) == 0,
            Class::Lost => !self.out().any(|other| other.class == Class::Lost),
            Class::Open => same(&[Class::Open, Class::Beacon]) < open,
            Class::Beacon => same(&[Class::Beacon]) == 0 && same(&[Class::Open]) < open,
            // Apart: a forged message holds no verified frame of the peer up.
            Class::Handshake => same(&[Class::Handshake]) == 0,
            Class::Proven => same(&[Class::Proven]) == 0,
        }
    }
}

/// The desk as the engine asks it.
pub trait Units {
    /// What goes with a unit.
    type Ticket;

    /// The tickets that are home: each may still take a place of the port's.
    fn home(&self) -> usize;

    /// The ticket of a frame of `class` from `address`, for the interface of `role`; `None`, and
    /// the frame is counted, when it has none.
    fn take(&mut self, class: Class, address: Eui48, role: VifRole) -> Option<Self::Ticket>;

    /// A frame of `class` is dropped for a reason of its own.
    fn dropped(&mut self, class: Class);
}

impl<T, const UNITS: usize> Units for UnitDesk<T, UNITS> {
    type Ticket = UnitTicket<T, UNITS>;

    #[optimize(speed)] fn home(&self) -> usize {
        UNITS.saturating_sub(self.out().count())
    }

    fn take(&mut self, class: Class, address: Eui48, role: VifRole) -> Option<Self::Ticket> {
        let whose = Whose { address, class };
        if self.admits(whose, role) {
            for place in Index::<UNITS>::every() {
                let slot = place.slot(&mut self.places);
                match core::mem::replace(slot, Place::Out(whose)) {
                    Place::Home(ticket) => return Some(UnitTicket { ticket, place }),
                    out @ Place::Out(_) => *slot = out,
                }
            }
        }
        self.unheard.count(class);
        None
    }

    fn dropped(&mut self, class: Class) {
        self.unheard.count(class);
    }
}

/// The ticket of one unit, with its place at the desk.
#[derive(Debug)]
#[must_use = "a ticket that is let go is a unit fewer for the installation's time"]
pub struct UnitTicket<T, const UNITS: usize> {
    ticket: T,
    place: Index<UNITS>,
}

/// The word that a unit was read, which went home.
#[derive(Debug)]
#[must_use = "a ticket that is let go is a unit fewer for the installation's time"]
pub struct UnitRead<T, const UNITS: usize> {
    ticket: T,
    place: Index<UNITS>,
}

impl<T, const UNITS: usize> UnitRead<T, UNITS> {
    /// The ticket by itself, and the rest, for a lane that joins them again.
    pub fn part(self) -> (T, Index<UNITS>) {
        (self.ticket, self.place)
    }

    /// A word that was parted.
    pub fn join((ticket, place): (T, Index<UNITS>)) -> Self {
        Self { ticket, place }
    }
}

/// A received frame on loan to a controller, whole, with what the hardware observed of it.
#[derive(Debug)]
#[must_use = "a unit is read, or its ticket never comes back"]
pub struct Heard<L, M, T, const PEERS: usize> {
    of: FrameOf<PEERS>,
    class: Class,
    head: RxHead,
    meta: M,
    unit: L,
    ticket: T,
}

impl<L: AsRef<[u8]>, M, T, const PEERS: usize> Heard<L, M, T, PEERS> {
    /// The frame of `unit`, which is `of` whom and proves `class`, with its header and evidence. The
    /// engine makes one of each that it lends.
    pub fn new(
        (of, class): (FrameOf<PEERS>, Class),
        (head, meta): (RxHead, M),
        unit: L,
        ticket: T,
    ) -> Self {
        Self {
            of,
            class,
            head,
            meta,
            unit,
            ticket,
        }
    }

    /// Whose it is, and who reads it.
    pub const fn of(&self) -> FrameOf<PEERS> {
        self.of
    }

    /// What it proves.
    pub const fn class(&self) -> Class {
        self.class
    }

    /// The frame, where it lies.
    pub fn frame(&self) -> Received<'_, M> {
        Received {
            head: &self.head,
            meta: &self.meta,
            bytes: self.unit.as_ref(),
        }
    }
}

impl<L, M, T, const PEERS: usize, const UNITS: usize> Heard<L, M, UnitTicket<T, UNITS>, PEERS> {
    /// It was read: the unit goes home now, and this word goes back to its desk.
    pub fn read(self) -> UnitRead<T, UNITS> {
        let Self {
            unit,
            ticket: UnitTicket { ticket, place },
            ..
        } = self;
        drop(unit);
        UnitRead { ticket, place }
    }

    /// The unit, which is not home yet, and its word.
    #[cfg(test)]
    pub(crate) fn into_unit(self) -> (L, UnitRead<T, UNITS>) {
        let UnitTicket { ticket, place } = self.ticket;
        (self.unit, UnitRead { ticket, place })
    }

    /// The ticket by itself, and the rest, for a lane that joins them again.
    pub fn part(self) -> (T, Heard<L, M, Index<UNITS>, PEERS>) {
        let Self {
            of,
            class,
            head,
            meta,
            unit,
            ticket: UnitTicket { ticket, place },
        } = self;
        let rest = Heard {
            of,
            class,
            head,
            meta,
            unit,
            ticket: place,
        };
        (ticket, rest)
    }

    /// A unit that was parted.
    pub fn join((ticket, rest): (T, Heard<L, M, Index<UNITS>, PEERS>)) -> Self {
        let Heard {
            of,
            class,
            head,
            meta,
            unit,
            ticket: place,
        } = rest;
        Self {
            of,
            class,
            head,
            meta,
            unit,
            ticket: UnitTicket { ticket, place },
        }
    }
}

/// The word that data, a PS-Poll or a BlockAckReq came to our access point from an address that has no link. It has a
/// ticket of the strangers' share, one at a time ([`Class::Lost`]), so nobody fills the lane with addresses, and no place of the port's.
#[derive(Debug)]
#[must_use = "a word is read, or its ticket never comes back"]
pub struct Stranger<T> {
    address: IndividualAddress,
    ticket: T,
}

impl<T> Stranger<T> {
    /// The word of `address`, by the ticket that it was given.
    pub const fn new(address: IndividualAddress, ticket: T) -> Self {
        Self { address, ticket }
    }

    /// Who sent it, as the frame says.
    pub const fn address(&self) -> IndividualAddress {
        self.address
    }
}

impl<T, const UNITS: usize> Stranger<UnitTicket<T, UNITS>> {
    /// It was read: its ticket goes back to its desk.
    pub fn read(self) -> UnitRead<T, UNITS> {
        let UnitTicket { ticket, place } = self.ticket;
        UnitRead { ticket, place }
    }
}

/// What goes up to a controller through the lane of received frames, in the order in which it came.
#[derive(Debug)]
#[must_use = "what was given is read, or its ticket never comes back"]
pub enum Given<L, M, T, const PEERS: usize> {
    Frame(Heard<L, M, T, PEERS>),
    Stranger(Stranger<T>),
}

impl<L, M, T, const PEERS: usize, const UNITS: usize> Given<L, M, UnitTicket<T, UNITS>, PEERS> {
    /// It was read: a unit goes home now, and this word goes back to its desk.
    pub fn read(self) -> UnitRead<T, UNITS> {
        match self {
            Self::Frame(unit) => unit.read(),
            Self::Stranger(stranger) => stranger.read(),
        }
    }

    /// The ticket by itself, and the rest, for a lane that joins them again.
    pub fn part(self) -> (T, Given<L, M, Index<UNITS>, PEERS>) {
        match self {
            Self::Frame(unit) => {
                let (ticket, rest) = unit.part();
                (ticket, Given::Frame(rest))
            }
            Self::Stranger(Stranger {
                address,
                ticket: UnitTicket { ticket, place },
            }) => (ticket, Given::Stranger(Stranger::new(address, place))),
        }
    }

    /// What was parted.
    pub fn join((ticket, rest): (T, Given<L, M, Index<UNITS>, PEERS>)) -> Self {
        match rest {
            Given::Frame(rest) => Self::Frame(Heard::join((ticket, rest))),
            Given::Stranger(Stranger {
                address,
                ticket: place,
            }) => Self::Stranger(Stranger::new(address, UnitTicket { ticket, place })),
        }
    }
}

#[cfg(test)]
mod tests;
