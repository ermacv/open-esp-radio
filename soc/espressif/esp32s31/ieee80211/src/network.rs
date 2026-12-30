//! The network behind the station, as the radio's level sees it: the bridge's end.

use core::num::NonZeroU16;
use core::task::{Context, Poll};

use oer_portable_time_values::Duration;
use oer_protocols_bridges_ieee80211_ethernet::RadioEnd as _;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::{BackoffDraw, BackoffSource, Signal};
use oer_protocols_ieee80211_core_datapath::engine::Peer;
use oer_protocols_ieee80211_core_datapath::network::{
    Answer, First, Gives, GivesPlaces, GrantWay, Receives, Room, Sends,
};
use oer_protocols_ieee80211_core_datapath::queues::QueueSet;
use oer_protocols_ieee80211_runtime::data::{NetworkReady, NetworkWake};

use crate::memory::{LENT, Lendable, MSDU, NetRadio, PEERS, Table, Unit};

/// The radio's end of the bridge, for the program's life.
pub struct Net<T: Table>(pub(crate) &'static mut NetRadio<T>);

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
        self.0.round_begins();
    }
    type Cell<'n>
        = <NetRadio<T> as Receives<Unit, PEERS>>::Cell<'n>
    where
        Self: 'n;
    type Places<'n>
        = <NetRadio<T> as Receives<Unit, PEERS>>::Places<'n>
    where
        Self: 'n;

    fn room(&self, peer: Peer<PEERS>) -> Room {
        Receives::<Unit, PEERS>::room(&*self.0, peer)
    }
    fn give(
        &mut self,
        peer: Peer<PEERS>,
        first: First,
        most: NonZeroU16,
    ) -> Gives<Self::Cell<'_>, Self::Places<'_>> {
        Receives::<Unit, PEERS>::give(&mut *self.0, peer, first, most)
    }
    fn places(&mut self, peer: Peer<PEERS>, most: NonZeroU16) -> GivesPlaces<Self::Places<'_>> {
        Receives::<Unit, PEERS>::places(&mut *self.0, peer, most)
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
    type Way<'n>
        = <NetRadio<T> as Sends<Lendable, PEERS, MSDU>>::Way<'n>
    where
        Self: 'n;

    fn way(&mut self, peer: Peer<PEERS>) -> GrantWay<Self::Way<'_>> {
        Sends::<Lendable, PEERS, MSDU>::way(&mut *self.0, peer)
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
