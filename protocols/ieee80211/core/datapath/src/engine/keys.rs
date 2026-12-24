//! The pairwise keys of an interface's peers, a place a peer: a station's
//! one, an access point's of each client.
//!
//! The place is the contract's, and says what may be written in it: an empty
//! one keeps the key that waits to be installed, an installed one the numbers
//! of its key and whether it leaves. A key is written while no chain laid for
//! its peer is on the air: such a chain was written under it. Another peer's
//! chain goes under its own.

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

/// Whether an installed key leaves its place.
enum Stay {
    Stays,
    /// It is removed once the peer's air is quiet, and this key, if any,
    /// installed after it.
    Leaves(Option<NewKey>),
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
    place: KeyPlace<'id, I, Live, Option<NewKey>>,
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
    /// takes a number of the key that replaces it, or is withdrawn as it is removed.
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
    /// installed leaves first, one that waited does not come. It replaces what
    /// was asked before.
    pub(super) fn next(&mut self, next: Option<NewKey>) -> Asked {
        match self.place.now() {
            KeyNow::Empty(waits) => match (waits.take(), next) {
                (None, None) => Asked::Nothing,
                (Some(_dropped), None) => Asked::Dropped,
                (_, next) => {
                    *waits = next;
                    Asked::Waits
                }
            },
            KeyNow::Installed(live) => {
                live.stay = Stay::Leaves(next);
                Asked::Waits
            }
        }
    }

    /// Write what waits through `port`, the peer's air being quiet: what was
    /// written; `None` when nothing waits. A key that leaves for another is
    /// two writes, what the ring held of the first read between them.
    pub(super) fn write<P: LinkCommands<'id>>(&mut self, port: &mut P) -> Option<KeyWritten> {
        let Self { place, last } = self;
        place.write(
            port,
            |waits| {
                let NewKey { peer, key, step } = waits.as_ref()?;
                *last = last.next();
                Some(NewPairwise {
                    peer: *peer,
                    key,
                    // COPY: built here and moved into the place, some 150 octets an
                    // installation, for the audit of copies and frames.
                    live: Live {
                        transmit: KeyNumbers::of_new_key(*last, *step),
                        // A new key was used for nothing yet: every lane
                        // begins at zero, the number no frame carries.
                        receive: CcmpRxReplayState::new(CcmpPacketNumber::ZERO),
                        management: CcmpReplayFrontier::new(CcmpPacketNumber::ZERO),
                        stay: Stay::Stays,
                    },
                })
            },
            |live| match &mut live.stay {
                Stay::Stays => None,
                Stay::Leaves(next) => Some(next.take()),
            },
        )
    }

    /// The radio stopped: the place rests empty, and a write that waited is
    /// dropped. The data's stop writes nothing here: stopped data writes no
    /// key and tells no key's end, the stop being the end of every key of the
    /// run, which the controller forgets at its own end of it; the port's key
    /// stays installed until the radio's stop.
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
