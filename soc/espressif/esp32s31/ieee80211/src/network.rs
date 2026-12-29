//! The network behind the station, as the radio's level sees it: the bridge's end.

use core::task::{Context, Poll};

use oer_portable_time_values::Duration;
use oer_protocols_bridges_ieee80211_ethernet::RadioEnd as _;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::{BackoffDraw, BackoffSource, Signal};
use oer_protocols_ieee80211_core_datapath::engine::{CopyPermit, LendPermit, Peer, Room};
use oer_protocols_ieee80211_core_datapath::lent::LentData;
use oer_protocols_ieee80211_core_datapath::network::{Answer, Grant, Receives, Sends};
use oer_protocols_ieee80211_core_datapath::queues::QueueSet;
use oer_protocols_ieee80211_runtime::data::{NetworkReady, NetworkWake};
use oer_protocols_ieee80211_wire::data::MsduParts;

use crate::memory::{LENT, Lendable, MSDU, NetRadio, PEERS, Table, Unit};

use core::cell::Cell;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// The free cells and places as the pass began and as they were last seen, and whether it gave any.
#[derive(Clone, Copy, Default)]
pub(crate) struct Pass {
    first: Option<(u8, u8)>,
    last: (u8, u8),
    gave: bool,
    /// A frame asked and found no cell, or neither.
    no_cell: bool,
    neither: bool,
}
/// Passes that gave, that ended with no cell, with neither, with no place; units lent and copied; the free
/// cells as they began, in all.
pub(crate) struct Told(pub(crate) [AtomicU32; 8]);
oer_soc_espressif_family_contracts_layout::uncached_static! {
    pub(crate) static TOLD: Told = Told([const { AtomicU32::new(0) }; 8]), shared, in "wifi_told";
}
fn more(at: usize, by: u32) {
    if let Some(count) = TOLD.shared().0.get(at) {
        // ORDERING: Relaxed: written and read on the radio's level alone.
        count.store(count.load(Relaxed).wrapping_add(by), Relaxed);
    }
}

/// The radio's end of the bridge, for the program's life.
pub struct Net<T: Table>(pub(crate) &'static mut NetRadio<T>, pub(crate) Cell<Pass>);

impl<T: Table> Net<T> {
    fn given(&self, cells: u8, places: u8) {
        let mut pass = self.1.get();
        pass.gave = true;
        pass.last = (
            pass.last.0.saturating_sub(cells),
            pass.last.1.saturating_sub(places),
        );
        self.1.set(pass);
    }
}

impl<T: Table> NetworkWake for Net<T> {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> NetworkReady {
        let signal = |ready: Poll<()>| match ready {
            Poll::Ready(()) => Signal::Raised,
            Poll::Pending => Signal::Quiet,
        };
        NetworkReady {
            sends: signal(self.0.poll_sends(cx)),
            receives: signal(self.0.poll_receives(cx)),
        }
    }
}

impl<T: Table> Receives<Unit, PEERS> for Net<T> {
    fn round_begins(&mut self) {
        let pass = self.1.take();
        if pass.gave {
            more(0, 1);
            more(1, u32::from(pass.no_cell));
            more(2, u32::from(pass.neither));
            more(3, u32::from(pass.last.1 == 0));
            more(7, u32::from(pass.last.0));
            more(6, pass.first.map_or(0, |(cells, _)| u32::from(cells)));
        }
        self.0.round_begins();
    }
    fn room(&self, peer: Peer<PEERS>) -> Room {
        let room = self.0.room(peer);
        let seen = room.seen();
        let mut pass = self.1.get();
        pass.first = pass.first.or(Some(seen));
        pass.last = seen;
        pass.no_cell |= seen.0 == 0;
        pass.neither |= seen == (0, 0);
        self.1.set(pass);
        room
    }
    fn lent(&mut self, permit: LendPermit, data: LentData<Unit, PEERS>) {
        self.given(1, 0);
        more(4, 1);
        self.0.lent(permit, data);
    }
    fn copied(&mut self, peer: Peer<PEERS>, permit: CopyPermit, msdu: MsduParts<'_>) {
        self.given(0, 1);
        more(5, 1);
        self.0.copied(peer, permit, msdu);
    }
}

impl<T: Table> Sends<Lendable, PEERS, MSDU> for Net<T> {
    const BUFFERS: usize = LENT;
    type Stands = <T as Table>::Network;

    fn linked(&mut self, peer: Peer<PEERS>, station: Eui48, sleeps: Duration) {
        self.0.linked(peer, station, sleeps);
    }
    fn left(&mut self, peer: Peer<PEERS>) {
        self.0.left(peer);
    }
    fn raised(&mut self) -> QueueSet<PEERS> {
        self.0.raised()
    }
    fn grant(&mut self, grant: Grant<Lendable, PEERS, MSDU>) {
        self.0.grant(grant);
    }
    fn answer(&mut self) -> Option<Answer<Lendable, PEERS, MSDU>> {
        self.0.answer()
    }
}

/// The backoffs of the station, drawn so that two that send at once do not meet at each frame: two
/// stations of one program draw apart, by a word of the chip's generator.
pub(crate) struct Draws(u32);

impl Draws {
    /// Those that begin at `seed`.
    pub(crate) const fn of(seed: u32) -> Self {
        Self(seed | 1)
    }
}

impl BackoffSource for Draws {
    fn draw(&mut self) -> BackoffDraw {
        // Marsaglia's xorshift with 13, 17 and 5: every word but zero in turn.
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        BackoffDraw(self.0)
    }
}
