//! The lane by which received frames go up to a controller on another level: lent, each with a
//! ticket that comes back once the controller has read it.
//!
//! It is a [`Circulation`] whose tickets rest at the radio's end, in the desk that says which frame
//! may take one ([`UnitDesk`]). So nothing is refused on the way, and the radio waits for nobody. A
//! unit's end is its ticket's: its buffer goes home by itself as the controller lets it go, from
//! whatever level that stands on.
//!
//! The word that a stranger sent data to our access point goes the same way ([`Given`]): it lends nothing, and its
//! ticket is of the strangers' share.
//!
//! Both controllers of a radio with two interfaces read one lane, for they stand on one level.

use oer_portable_memory_hand_over::{
    Circulation, CirculationRaise, CirculationReceive, CirculationSend, CirculationTake, Ticket,
};
use oer_portable_values_bounded::Index;
use oer_protocols_ieee80211_core_datapath::heard::{Given, UnitDesk, UnitRead, UnitTicket};

/// A frame, or the word of a stranger, as it crosses, parted from its ticket.
pub type UnitWord<L, M, const PEERS: usize, const UNITS: usize> = Given<L, M, Index<UNITS>, PEERS>;

/// The place of the lane, over units `L` with the evidence `M` of a radio of `PEERS` peers, of
/// which `UNITS` are out at once.
pub type UnitLane<L, M, const PEERS: usize, const UNITS: usize> =
    Circulation<UnitWord<L, M, PEERS, UNITS>, Index<UNITS>, UNITS>;

/// A frame, or the word of a stranger, with its ticket.
pub type UnitOf<Lane, L, M, const PEERS: usize, const UNITS: usize> =
    Given<L, M, UnitTicket<Ticket<Lane, UNITS>, UNITS>, PEERS>;

/// The radio's end.
pub struct RadioUnits<'place, Lane, L, M, const PEERS: usize, const UNITS: usize> {
    /// The tickets that are home, and whose the others are.
    pub desk: UnitDesk<Ticket<Lane, UNITS>, UNITS>,
    /// The units.
    pub units: CirculationSend<'place, Lane, UnitWord<L, M, PEERS, UNITS>, Index<UNITS>, UNITS>,
    /// The words that they were read.
    pub read: CirculationTake<'place, Lane, UnitWord<L, M, PEERS, UNITS>, Index<UNITS>, UNITS>,
}

impl<Lane, L: AsRef<[u8]>, M, const PEERS: usize, const UNITS: usize>
    RadioUnits<'_, Lane, L, M, PEERS, UNITS>
{
    /// Take the ticket of each unit that was read. A pass does it before its turn over the data,
    /// so that a frame which comes then finds it.
    ///
    /// Longest run: a ticket a unit.
    #[optimize(speed)] pub fn take_read(&mut self) {
        while let Some(read) = self.read.take() {
            self.desk.back(UnitRead::join(read));
        }
    }

    /// Give `unit` to the controller, which is to be woken for it.
    pub fn give(&mut self, unit: UnitOf<Lane, L, M, PEERS, UNITS>) {
        let (ticket, unit) = unit.part();
        self.units.send(ticket, unit);
    }
}

/// The controller's end.
pub struct ControllerUnits<'place, Lane, L, M, const PEERS: usize, const UNITS: usize> {
    /// The units.
    pub units: CirculationReceive<'place, Lane, UnitWord<L, M, PEERS, UNITS>, Index<UNITS>, UNITS>,
    /// The words that they were read.
    pub read: CirculationRaise<'place, Lane, UnitWord<L, M, PEERS, UNITS>, Index<UNITS>, UNITS>,
}

impl<Lane, L: AsRef<[u8]>, M, const PEERS: usize, const UNITS: usize>
    ControllerUnits<'_, Lane, L, M, PEERS, UNITS>
{
    /// The next unit, in the order in which the frames came.
    pub fn next_unit(&mut self) -> Option<UnitOf<Lane, L, M, PEERS, UNITS>> {
        self.units.receive().map(Given::join)
    }

    /// `unit` was read: it goes home, and its ticket back. The radio is to be woken for it.
    pub fn was_read(&mut self, unit: UnitOf<Lane, L, M, PEERS, UNITS>) {
        let (ticket, place) = unit.read().part();
        self.read.raise(ticket, place);
    }
}
