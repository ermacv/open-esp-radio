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
    InterfaceRole, KeyNow, KeyPlace, KeyWritten, LinkCommands, NewPairwise, PairwiseSlot, Stopped,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_upper_mac::ccmp::{
    CcmpPacketNumberStep, CcmpRxReplayState, CcmpTxPacketNumber,
};
use oer_protocols_ieee80211_wire::ccmp::CcmpPacketNumber;
use oer_protocols_ieee80211_wire::security::Spp;

/// A key the controller installs: the port's entry (its peer, the key and
/// the association's SPP A-MSDU decision) and how far its transmit packet
/// numbers advance an MPDU.
pub struct NewKey {
    pub peer: IndividualAddress,
    pub key: Ccmp128Key,
    pub spp: Spp,
    pub step: CcmpPacketNumberStep,
}

/// What the engine keeps of an installed key, in the key's place: it begins
/// and ends with the installation, so a frame is counted against no key but
/// the one installed.
struct Live {
    /// The packet numbers its frames are sent with.
    transmit: CcmpTxPacketNumber,
    /// The highest packet number taken as received, a lane a TID (IEEE Std
    /// 802.11-2020, 12.5.3.4.4).
    receive: CcmpRxReplayState,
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
    Quiet(Option<&'a mut CcmpTxPacketNumber>),
    /// A write waits for the air: nothing of the peer goes.
    Waits,
}

/// A peer's pairwise key.
pub(super) struct PeerKey<'id, I>(KeyPlace<'id, I, Live, Option<NewKey>>);

impl<'id, I: InterfaceRole> PeerKey<'id, I> {
    /// The empty key of `slot`.
    pub(super) const fn new(slot: PairwiseSlot<'id, I>) -> Self {
        Self(KeyPlace::new(slot, None))
    }

    pub(super) const fn is(&self) -> KeyIs {
        match self.0.seen() {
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
        match self.0.now() {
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
    pub(super) const fn transmit(&mut self) -> Option<&mut CcmpTxPacketNumber> {
        match self.0.now() {
            KeyNow::Installed(Live { transmit, .. }) => Some(transmit),
            KeyNow::Empty(_) => None,
        }
    }

    /// The receive frontiers of the installed key; none without one, and none
    /// from its leaving on: its frames are refused though the port still
    /// decrypts them.
    pub(super) const fn received(&mut self) -> Option<&mut CcmpRxReplayState> {
        match self.0.now() {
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

    /// The place holds `next` once the peer's air is quiet: a key that is
    /// installed leaves first, one that waited does not come. It replaces what
    /// was asked before.
    pub(super) fn next(&mut self, next: Option<NewKey>) -> Asked {
        match self.0.now() {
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
        self.0.write(
            port,
            |waits| {
                let NewKey {
                    peer,
                    key,
                    spp,
                    step,
                } = waits.take()?;
                Some(NewPairwise {
                    peer,
                    key,
                    spp,
                    live: Live {
                        transmit: CcmpTxPacketNumber::of_new_key(step),
                        // A new key was used for nothing yet: every lane
                        // begins at zero, the number no frame carries.
                        receive: CcmpRxReplayState::new(CcmpPacketNumber::ZERO),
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
        self.0.rest(stopped, None);
    }

    /// The place, as the search that merges equal states names it.
    #[cfg(test)]
    pub(super) fn describe(&self) -> std::string::String {
        match self.0.seen() {
            KeyNow::Empty(waits) => std::format!("empty {}", waits.is_some()),
            KeyNow::Installed(live) => std::format!(
                "installed {}{}",
                match &live.stay {
                    Stay::Stays => "stays",
                    Stay::Leaves(None) => "leaves",
                    Stay::Leaves(Some(_)) => "renewed",
                },
                super::taken_lanes(&live.receive)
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
