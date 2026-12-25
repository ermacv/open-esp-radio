//! The pairwise keys of an interface's peers, a place a peer: a station's
//! one, an access point's of each client.
//!
//! The place is the contract's, and says what may be written in it: an empty
//! one keeps the key that waits to be installed, an installed one the numbers
//! of its key and whether it leaves, and for which key. A key is written while no chain laid for
//! its peer is on the air: such a chain was written under it. Another peer's
//! chain goes under its own.

use core::mem::MaybeUninit;

use oer_portable_memory_placement::Occupied;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_lower_mac::{
    ChainKey, InterfaceRole, KeyNow, KeyPlace, KeyWritten, LinkCommands, NewPairwise, PairwiseSlot,
    Stopped,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_upper_mac::ccmp::{
    CcmpPacketNumberStep, CcmpReplayFrontier, CcmpRxReplayState,
};
use oer_protocols_ieee80211_wire::ccmp::CcmpPacketNumber;

use crate::numbers::{KeyNumbers, KeySerial};

/// The place in which a pairwise key crosses to the engine, filled: a static of the composition.
/// The engine holds the handle until the key is written, and never the key. A handle let go before
/// that erases the key where it lies.
pub type KeyRoom = Occupied<'static, NewKey>;
/// The same, empty: the key in it was erased.
pub type EmptyKeyRoom = &'static mut MaybeUninit<NewKey>;

/// Erase the key that lies in `room`: the place is empty.
pub(super) fn erased(mut room: KeyRoom) -> EmptyKeyRoom {
    // Taking the value out leaves its octets: they are gone before.
    room.key.erase();
    let (_, empty) = room.vacate();
    empty
}

/// A key the controller installs: the port's entry (its peer and the key) and how far its
/// transmit packet numbers advance an MPDU.
pub struct NewKey {
    pub peer: IndividualAddress,
    pub key: Ccmp128Key,
    pub step: CcmpPacketNumberStep,
}

/// What the engine keeps of an installed key, in the key's place: it begins
/// and ends with the installation, so a frame is counted against no key but
/// the one installed.
struct Live {
    /// The packet numbers its frames are sent with.
    transmit: KeyNumbers,
    /// The highest packet number taken as received, a lane a TID (IEEE Std
    /// 802.11-2020, 12.5.3.4.4).
    receive: CcmpRxReplayState,
    /// The highest of the peer's individually addressed management frames, which are counted
    /// apart from its data, all in one (IEEE Std 802.11-2024, 12.5.2.4.4).
    management: CcmpReplayFrontier,
    stay: Stay,
}

/// A key's place was written.
pub struct Keyed {
    pub(super) written: KeyWritten,
    /// The place that the installed key crossed in.
    pub(super) home: Option<EmptyKeyRoom>,
}

/// Whether an installed key leaves its place.
enum Stay {
    Stays,
    /// It is removed once the peer's air is quiet, and this key, if any,
    /// installed after it.
    Leaves(Option<KeyRoom>),
}

/// What a peer's key place is, for its controller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum KeyIs {
    /// Empty, and nothing waits.
    Empty,
    /// A key is installed, and stays.
    Installed,
    /// A write waits for the air.
    Writing,
}

/// A key's air, as the intake reads it.
pub(super) enum KeyAir<'a> {
    /// No write waits: the intake goes, protected with the numbers of the
    /// installed key, when there is one.
    Quiet(Option<&'a mut KeyNumbers>),
    /// A write waits for the air: nothing of the peer goes.
    Waits,
}

/// A peer's pairwise key.
pub(super) struct PeerKey<'id, I> {
    place: KeyPlace<'id, I, Live, Option<KeyRoom>>,
    /// The last installation of the place.
    last: KeySerial,
}

impl<'id, I: InterfaceRole> PeerKey<'id, I> {
    /// The empty key of `slot`.
    pub(super) const fn new(slot: PairwiseSlot<'id, I>) -> Self {
        Self {
            place: KeyPlace::new(slot, None),
            last: KeySerial::BEFORE_ANY,
        }
    }

    /// Its place, by which the port's chains name it.
    pub(super) const fn at(&self) -> ChainKey {
        ChainKey::Pairwise(self.place.at())
    }

    /// The installed key; none without one.
    pub(super) const fn installed(&self) -> Option<KeySerial> {
        match self.place.seen() {
            KeyNow::Installed(live) => Some(live.transmit.serial()),
            KeyNow::Empty(_) => None,
        }
    }

    pub(super) const fn is(&self) -> KeyIs {
        match self.place.seen() {
            KeyNow::Empty(None) => KeyIs::Empty,
            KeyNow::Installed(Live {
                stay: Stay::Stays, ..
            }) => KeyIs::Installed,
            KeyNow::Empty(Some(_))
            | KeyNow::Installed(Live {
                stay: Stay::Leaves(_),
                ..
            }) => KeyIs::Writing,
        }
    }

    pub(super) const fn air(&mut self) -> KeyAir<'_> {
        match self.place.now() {
            KeyNow::Empty(None) => KeyAir::Quiet(None),
            KeyNow::Installed(Live {
                transmit,
                stay: Stay::Stays,
                ..
            }) => KeyAir::Quiet(Some(transmit)),
            KeyNow::Empty(Some(_))
            | KeyNow::Installed(Live {
                stay: Stay::Leaves(_),
                ..
            }) => KeyAir::Waits,
        }
    }

    /// The packet numbers of the installed key, for a frame that is laid now; none
    /// without one. A key that leaves counts still: what is laid under it waits, and
    /// takes a number of the key that replaces it, or is withdrawn as it is removed. An open
    /// link's frames ask for none, though a key be installed.
    pub(super) const fn transmit(&mut self) -> Option<&mut KeyNumbers> {
        match self.place.now() {
            KeyNow::Installed(Live { transmit, .. }) => Some(transmit),
            KeyNow::Empty(_) => None,
        }
    }

    /// The receive frontiers of the installed key; none without one, and none
    /// from its leaving on: its frames are refused though the port still
    /// decrypts them.
    pub(super) const fn received(&mut self) -> Option<&mut CcmpRxReplayState> {
        match self.place.now() {
            KeyNow::Installed(Live {
                receive,
                stay: Stay::Stays,
                ..
            }) => Some(receive),
            KeyNow::Empty(_)
            | KeyNow::Installed(Live {
                stay: Stay::Leaves(_),
                ..
            }) => None,
        }
    }

    /// The same of the peer's protected management frames.
    pub(super) const fn management(&mut self) -> Option<&mut CcmpReplayFrontier> {
        match self.place.now() {
            KeyNow::Installed(Live {
                management,
                stay: Stay::Stays,
                ..
            }) => Some(management),
            KeyNow::Empty(_)
            | KeyNow::Installed(Live {
                stay: Stay::Leaves(_),
                ..
            }) => None,
        }
    }

    /// The place holds `next` once the peer's air is quiet: a key that is
    /// installed leaves first, one that waited does not come, and its place is empty again. It
    /// replaces what was asked before.
    pub(super) fn next(&mut self, next: Option<KeyRoom>) -> (Asked, Option<EmptyKeyRoom>) {
        match self.place.now() {
            KeyNow::Empty(waits) => {
                let dropped = waits.take().map(erased);
                let asked = match (&dropped, &next) {
                    (None, None) => Asked::Nothing,
                    (Some(_), None) => Asked::Dropped,
                    (_, Some(_)) => Asked::Waits,
                };
                *waits = next;
                (asked, dropped)
            }
            KeyNow::Installed(live) => {
                match core::mem::replace(&mut live.stay, Stay::Leaves(next)) {
                    Stay::Leaves(Some(room)) => (Asked::Waits, Some(erased(room))),
                    Stay::Leaves(None) | Stay::Stays => (Asked::Waits, None),
                }
            }
        }
    }

    /// The key that waits does not come: its place, empty. One that leaves for it leaves still.
    pub(super) fn forget(&mut self) -> Option<EmptyKeyRoom> {
        let waits = match self.place.now() {
            KeyNow::Empty(waits) => waits,
            KeyNow::Installed(Live {
                stay: Stay::Leaves(waits),
                ..
            }) => waits,
            KeyNow::Installed(Live {
                stay: Stay::Stays, ..
            }) => return None,
        };
        waits.take().map(erased)
    }

    /// Write what waits through `port`, the peer's air being quiet: what was
    /// written; `None` when nothing waits. A key
    /// that leaves for another is two writes, what the ring held of the first read between them.
    pub(super) fn write<P: LinkCommands<'id>>(&mut self, port: &mut P) -> Option<Keyed> {
        let Self { place, last } = self;
        let mut home = None;
        let written = place.write(
            port,
            |waits| {
                let NewKey { peer, key, step } = waits.as_deref()?;
                *last = last.next();
                let (serial, step) = (*last, *step);
                Some(NewPairwise {
                    peer: *peer,
                    key,
                    live: move || Live {
                        transmit: KeyNumbers::of_new_key(serial, step),
                        // A new key was used for nothing yet: every lane
                        // begins at zero, the number no frame carries.
                        receive: CcmpRxReplayState::new(CcmpPacketNumber::ZERO),
                        management: CcmpReplayFrontier::new(CcmpPacketNumber::ZERO),
                        stay: Stay::Stays,
                    },
                })
            },
            |waits| home = waits.take().map(erased),
            |live| match &mut live.stay {
                Stay::Stays => None,
                Stay::Leaves(next) => Some(next.take()),
            },
        )?;
        Some(Keyed { written, home })
    }

    /// The radio stopped: the place rests empty, and a write that waited is
    /// dropped. The data's stop writes nothing here: stopped data writes no
    /// key and tells no key's end, the stop being the end of every key of the
    /// run, which the controller forgets at its own end of it; the port's key
    /// stays installed until the radio's stop. None waits: the data's stop gave the place of the
    /// key that did back ([`Self::forget`]).
    pub(super) fn rest(&mut self, stopped: &Stopped<'id>) {
        self.place.rest(stopped, None);
    }

    /// The place, as the search that merges equal states names it.
    #[cfg(test)]
    pub(super) fn describe(&self) -> std::string::String {
        match self.place.seen() {
            KeyNow::Empty(waits) => std::format!("empty {}", waits.is_some()),
            KeyNow::Installed(live) => std::format!(
                "installed {}{} {:?}",
                match &live.stay {
                    Stay::Stays => "stays",
                    Stay::Leaves(None) => "leaves",
                    Stay::Leaves(Some(_)) => "renewed",
                },
                super::taken_lanes(&live.receive),
                live.management.highest()
            ),
        }
    }
}

/// What asking a key's place for its next key did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Asked {
    /// It was empty, and stays so.
    Nothing,
    /// The key that waited to be installed does not come: nothing is written.
    Dropped,
    /// A write waits for the peer's air.
    Waits,
}
