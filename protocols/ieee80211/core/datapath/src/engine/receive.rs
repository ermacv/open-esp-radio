//! The engine's receive half (`design/engine-contract-2026-11-15.md`, D7;
//! `design/engine-model-rx.py`; `design/zero-copy-2026-11-17.md`): every
//! section that touches received units opens one round over the port's
//! receive and closes it.
//!
//! A unit stays in the port's staging place from the ring's service to its
//! return. In a round the engine reads each staged unit in place and routes
//! it: a management frame and EAPOL to the interface's controller, read by
//! reference inside the round ([`Told::frame`]); a data frame of a linked
//! peer to the network; anything else back to the ring at the round's
//! close. The ring is read in every round: a management frame, EAPOL and a
//! BlockAckReq pass at once, whatever waits for the network.
//!
//! Of the frames of one key and one lane the network and the controller get
//! each packet number once, in rising order, and of a peer's retries one.
//! The hardware decrypts a frame and checks its integrity; it compares no
//! packet number and hides no duplicate. A data frame of a link passes, in
//! this order:
//!
//! - the port's evidence and the installed key its CCMP header names
//!   ([`RxRefusal::Unverified`], [`RxRefusal::NoKey`]);
//! - the duplicate filter and a look at its lane's highest packet number
//!   ([`RxRefusal::Duplicate`], [`RxRefusal::Replayed`]), which change
//!   nothing: a frame that would be refused later moves no window;
//! - the reorder, when an agreement orders it;
//! - as it leaves the reorder, the commit of its packet number to the lane,
//!   and of its Sequence Control to the filter.
//!
//! A fragment passes the same checks and is then copied into its MSDU's
//! context ([`Fragments`]): its unit goes back at the round's close, and the
//! MSDU, once whole, is offered to the network as one frame to copy. One of
//! a TID that an agreement orders is refused: it has no place in the
//! window, and its packet number would bar the frames the reorder holds.
//!
//! An unprotected EAPOL frame of a protected link goes from the ring to the
//! controller beside all of this: anybody can have sent it, so it takes no
//! number of a window and leaves nothing in the filter.
//!
//! A data unit for the network is decapsulated in its place once (its
//! Ethernet addresses written before the EtherType its LLC/SNAP header
//! holds), then lent to the network while it has room to borrow, else
//! copied into the network's storage while it has room for a copy, else it
//! waits, taken, behind what already waits, in the order of the moment each
//! began to wait (`design/engine-model-rx.py`, `tasks/205`):
//!
//! - a newcomer from the ring keeps a place (lent or waiting) only while a
//!   place stays free after it, the place the control plane passes
//!   through; at the last place it is copied, when nothing waits and the
//!   network can copy it, or refused ([`RxRefusal::NoPlaceToWait`]); a unit
//!   the reorder lets go waits, or is lent, in the place it already holds;
//! - a unit that waited `late` (the composition's policy value) from its
//!   own moment is refused at the head ([`RxRefusal::Late`]), every late
//!   head in one round;
//! - a waiting unit of a link the controller holds is refused when it
//!   reaches the head ([`RxRefusal::LinkHeld`]).

use oer_portable_time::{Duration, Instant};
use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_ieee80211_contracts_port::{
    DataPlanePort, EthernetAddresses, Lendable, Received, Rest as PortRest, Round, RxCryptoStatus,
    RxEvidence, RxHead, RxHeader, RxMetadata, UnitHandle,
};
use oer_protocols_ieee80211_core_installation::Rest;
use oer_protocols_ieee80211_wire::ccmp::{
    CCMP_HEADER_LEN, CcmpHeader, CcmpKeyId, CcmpPacketNumber, GroupKeyId,
};
use oer_protocols_ieee80211_wire::data::{DataInterfaceRole, decapsulate_data_frames};
use oer_protocols_ieee80211_wire::security::LinkProtection;

use super::{Agreements, Carrying, ClientEvent, Network, Peer, Told};
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_port::Station as StationRole;

mod pressure;
use oer_protocols_ieee80211_contracts_port::Ieee80211Capabilities;
use oer_protocols_ieee80211_core_upper_mac::block_ack::{
    RxAgreements, RxBlockAckRefused, RxDisposition, RxView,
};
use oer_protocols_ieee80211_core_upper_mac::ccmp::{CcmpReplayLane, CcmpRxReplayState};
use oer_protocols_ieee80211_core_upper_mac::duplicate::{RetrySubfield, RxDuplicateFilter};
use oer_protocols_ieee80211_core_upper_mac::fragmentation::{
    Fragment, Fragments, Joined, Lane, MoreFragments, WholeMsdu,
};
use oer_protocols_ieee80211_wire::address::Bssid;
use oer_protocols_ieee80211_wire::block_ack::frame::{
    BlockAckAction, DelbaInitiator, parse_block_ack_action,
};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::qos::Tid;
use pressure::{Decision, Link, Need, Pressure, Taken};

/// The Action subtype of a management frame.
///
/// SOURCE: IEEE Std 802.11-2020, 9.2.4.1.3, Table 9-1 (Action is subtype 13).
/// The most MSDUs one received A-MSDU is delivered as; an aggregate of more
/// is refused, counted ([`RxRefusal::AmsduTooLong`]). A policy value: a
/// received unit is one DMA buffer, and 32 subframes of a TCP
/// acknowledgement (80 octets each with their headers) fill 2 560 octets.
pub const AMSDU_MSDUS: usize = 32;

/// What the network takes of received frames now: units it borrows in
/// place, and frames it copies into its own storage. A value the engine
/// spends: each delivery takes a permit, so a delivery is never refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Room {
    lend: u8,
    copy: u8,
}

impl Room {
    /// Room to borrow `lend` units and to copy `copy` frames.
    pub const fn new(lend: u8, copy: u8) -> Self {
        Self { lend, copy }
    }

    /// A permit to lend one unit, when there is room.
    fn lend(&mut self) -> Option<LendPermit> {
        self.lend = self.lend.checked_sub(1)?;
        Some(LendPermit(()))
    }

    /// Permits to copy `count` frames, when there is room for all.
    fn copies(&mut self, count: usize) -> Option<CopyPermits> {
        let count = u8::try_from(count).ok()?;
        self.copy = self.copy.checked_sub(count)?;
        Some(CopyPermits(count))
    }
}

/// A permit to lend one unit: the network's room, spent.
#[derive(Debug)]
pub struct LendPermit(());

/// A permit to copy one frame: the network's room, spent.
#[derive(Debug)]
pub struct CopyPermit(());

/// Permits to copy the frames of one unit.
#[derive(Debug)]
struct CopyPermits(u8);

impl CopyPermits {
    fn take(&mut self) -> Option<CopyPermit> {
        self.0 = self.0.checked_sub(1)?;
        Some(CopyPermit(()))
    }
}

/// An Ethernet frame inside a lent unit: from `offset`, `length` octets
/// (its destination, source, EtherType and payload).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EthernetSpan {
    pub offset: u16,
    pub length: u16,
}

/// Why a received unit was not delivered: the counts a controller reads
/// ([`super::FlowingData::refusals`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RxRefusal {
    /// A data frame of a link the controller holds.
    LinkHeld,
    /// The network had no room for it and keeping it would have taken the
    /// last free place: the MAC acknowledged it, so it is lost to the peer.
    NoPlaceToWait,
    /// It waited for the network the composition's `late` from the moment
    /// it began to wait.
    Late,
    /// Protected data without the port's evidence of its integrity, or
    /// unprotected data other than EAPOL on a protected link.
    Unverified,
    /// Protected by a key that is not installed here: none is, or its CCMP
    /// header names another than its address asks for.
    NoKey,
    /// A packet number of its key and lane already taken, or below one.
    Replayed,
    /// A retry of the last frame taken from the peer in its sequence space.
    Duplicate,
    /// A group frame this interface sent, back from its access point.
    Own,
    /// An A-MSDU with EAPOL among its MSDUs: EAPOL is the controller's and
    /// comes alone, so nothing of the unit is delivered.
    AggregatedEapol,
    /// A fragment that joins no MSDU: a group's, an A-MSDU's, one of a TID
    /// an agreement orders, one that goes on with nothing or does not follow
    /// what came before; or the last of an MSDU that is no Ethernet frame
    /// for the network.
    Fragment,
    /// Data whose MSDU does not decapsulate: no RFC 1042 header, a
    /// truncated A-MSDU.
    Undecapsulable,
    /// An A-MSDU of more than [`AMSDU_MSDUS`] MSDUs.
    AmsduTooLong,
    /// The reorder gave it back: an old frame, a duplicate, or a frame it
    /// would retain with no place free beyond the hole's.
    Reorder,
    /// The unit's place could not be read or written.
    Place,
}

/// The receive refusals counted by reason, each saturating.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RxRefusals {
    pub link_held: u16,
    pub no_place_to_wait: u16,
    pub late: u16,
    pub unverified: u16,
    pub no_key: u16,
    pub replayed: u16,
    pub duplicate: u16,
    pub own: u16,
    pub aggregated_eapol: u16,
    pub fragment: u16,
    pub undecapsulable: u16,
    pub amsdu_too_long: u16,
    pub reorder: u16,
    pub place: u16,
}

impl RxRefusals {
    /// One more refusal for `reason`.
    pub fn count(&mut self, reason: RxRefusal) {
        let count = match reason {
            RxRefusal::LinkHeld => &mut self.link_held,
            RxRefusal::NoPlaceToWait => &mut self.no_place_to_wait,
            RxRefusal::Late => &mut self.late,
            RxRefusal::Unverified => &mut self.unverified,
            RxRefusal::NoKey => &mut self.no_key,
            RxRefusal::Replayed => &mut self.replayed,
            RxRefusal::Duplicate => &mut self.duplicate,
            RxRefusal::Own => &mut self.own,
            RxRefusal::AggregatedEapol => &mut self.aggregated_eapol,
            RxRefusal::Fragment => &mut self.fragment,
            RxRefusal::Undecapsulable => &mut self.undecapsulable,
            RxRefusal::AmsduTooLong => &mut self.amsdu_too_long,
            RxRefusal::Reorder => &mut self.reorder,
            RxRefusal::Place => &mut self.place,
        };
        *count = count.saturating_add(1);
    }
}

/// Who a received frame is from, as the form's links know it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct RxPeer<const PEERS: usize> {
    /// The peer.
    pub(super) peer: Peer<PEERS>,
    /// The interface's own address.
    pub(super) own: Eui48,
    /// Whether its data is protected.
    pub(super) protection: LinkProtection,
    /// Whether its individually addressed robust management frames are.
    pub(super) management: FrameProtection,
    /// Whether its data goes, or the controller holds the link.
    pub(super) carrying: Carrying,
}

/// What a link remembers of its peer's frames, for the checks of the next.
pub(super) struct Checks<'a> {
    /// The receive frontiers of the key a protected frame names; none when
    /// no such key is installed.
    pub(super) key: Option<&'a mut CcmpRxReplayState>,
    /// The last frame accepted in each sequence space.
    pub(super) accepted: &'a mut RxDuplicateFilter,
}

/// The key a protected frame's address and CCMP header name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum KeyName {
    /// The peer's pairwise key.
    Pairwise,
    /// The group key of this ID.
    Group(GroupKeyId),
}

/// What a round did, for the section that opened it.
pub struct Rounded {
    /// What comes after it.
    pub(super) rest: Rest,
    /// The units it staged from the ring.
    pub(super) staged: usize,
    /// Whether the ring held more.
    pub(super) ring: Ring,
}

/// What a round left in the port's ring.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ring {
    /// Nothing.
    Empty,
    /// Units, or it was not read to its end.
    Holds,
}

/// The linked peers a round's frames are from, as the form's links know
/// them.
pub(super) trait Senders<const PEERS: usize> {
    /// Who sent a frame of `header` to this interface; `None` for a frame
    /// of no link of ours.
    fn of(&self, header: &RxHeader) -> Option<RxPeer<PEERS>>;

    /// What a frame says of a client, beside its own way: a station hears
    /// none.
    fn heard<M>(&mut self, view: &Received<'_, M>, now: Instant) -> Option<ClientEvent<PEERS>>;

    /// Whether the link of the peer at `transmitter` carries; `None` for one
    /// of no link of ours.
    fn carrying(&self, transmitter: Eui48) -> Option<Carrying>;

    /// What `peer`'s link remembers, for a frame `under` a key; `None` for a
    /// peer that is not linked.
    fn checks(&mut self, peer: Peer<PEERS>, under: Option<KeyName>) -> Option<Checks<'_>>;
}

/// Whether the data flows or stops, as a round reads it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Flow {
    /// Units are routed and delivered.
    Flowing,
    /// Nothing is delivered: what waits and what the ring stages go back.
    Stopping,
}

/// What a round knows of the links: the data's flow, a frame's linked
/// peer, and a station's receive agreements.
pub(super) struct Links<
    'a,
    'id,
    S,
    K: Ieee80211Capabilities,
    const BANKS: usize,
    const WINDOW: usize,
> {
    pub(super) flow: Flow,
    /// A Block Ack Action of the link the controller verified, for the
    /// agreements.
    pub(super) verified: Option<BlockAckAction>,
    pub(super) senders: S,
    pub(super) reorder: Reordering<'a, 'id, K, BANKS, WINDOW>,
}

/// Whose data a round reads: a station's, with its receive agreements, or
/// an access point's, which has none in phase B.
pub(super) enum Reordering<
    'a,
    'id,
    K: Ieee80211Capabilities,
    const BANKS: usize,
    const WINDOW: usize,
> {
    Station(Reorder<'a, 'id, K, BANKS, WINDOW>),
    AccessPoint,
}

/// A station's receive agreements, lent a round: the reorder, the
/// station's address and its access point's, whether it admits agreements,
/// and its link's generation (`None` without a link).
pub(super) struct Reorder<
    'a,
    'id,
    K: Ieee80211Capabilities,
    const BANKS: usize,
    const WINDOW: usize,
> {
    pub(super) agreements: &'a mut Agreements<'id, StationRole, K, BANKS, WINDOW>,
    pub(super) local: [u8; 6],
    pub(super) bssid: Option<Bssid>,
    pub(super) admitted: RxAgreements,
    pub(super) link: Option<u8>,
}

/// What waits for the network.
#[derive(Debug)]
enum Waiter<'id> {
    /// A unit in its staging place.
    Unit(UnitHandle<'id>),
    /// An MSDU whole in its context.
    Msdu(WholeMsdu),
}

/// The receive half's state while the data runs.
pub(super) struct Receive<'id> {
    /// The pressure rule: what waits for the network, the units it holds.
    pressure: Pressure<Waiter<'id>>,
    /// The MSDUs that come in fragments.
    fragments: Fragments<'id>,
    refusals: RxRefusals,
    /// The MSDUs of the unit being delivered, found before any is written:
    /// kept in place and filled again for each unit.
    msdus: heapless::Vec<Msdu, AMSDU_MSDUS>,
}

impl<'id> Receive<'id> {
    pub(super) const fn new(late: Duration, fragments: Fragments<'id>) -> Self {
        Self {
            pressure: Pressure::new(late),
            fragments,
            refusals: RxRefusals {
                link_held: 0,
                no_place_to_wait: 0,
                late: 0,
                unverified: 0,
                no_key: 0,
                replayed: 0,
                duplicate: 0,
                own: 0,
                aggregated_eapol: 0,
                fragment: 0,
                undecapsulable: 0,
                amsdu_too_long: 0,
                reorder: 0,
                place: 0,
            },
            msdus: heapless::Vec::new(),
        }
    }

    /// The link of the peer at `transmitter` ended, or its key is removed:
    /// what it began in fragments goes on with nothing.
    pub(super) fn forget_fragments(&mut self, transmitter: Eui48) {
        self.fragments.forget(transmitter);
    }

    /// The units waiting for the network, for the crate's search.
    #[cfg(test)]
    pub(super) fn waiting(&self) -> usize {
        self.pressure.waiting()
    }

    /// The refusals counted so far.
    pub(super) const fn refusals(&self) -> RxRefusals {
        self.refusals
    }

    /// The receive half's state, for the engine's search: the core's (the
    /// places that wait, the order of their deadlines with their ties, the
    /// agreements' `gap` deadline's place in it, the units lent) and the
    /// refusals.
    #[cfg(test)]
    pub(super) fn key(&self, gap: Option<Instant>) -> std::string::String {
        std::format!(
            "{}|{:?}",
            self.pressure.key(gap, Waiter::name),
            self.refusals
        )
    }

    /// One round over `port`, the links as `links` names them.
    pub(super) fn round<
        M,
        P,
        N,
        C,
        S,
        K,
        const BANKS: usize,
        const WINDOW: usize,
        const PEERS: usize,
    >(
        &mut self,
        port: &mut P,
        network: &mut N,
        told: &mut C,
        now: Instant,
        links: Links<'_, 'id, S, K, BANKS, WINDOW>,
    ) -> Rounded
    where
        P: DataPlanePort<'id, Caps = K>,
        N: Network<M, P::Lent>,
        C: Told<'id>,
        S: Senders<PEERS>,
        K: Ieee80211Capabilities,
    {
        let Links {
            flow,
            verified,
            mut senders,
            reorder: mut reordering,
        } = links;
        let mut reorder = match &mut reordering {
            Reordering::Station(reorder) => Some(reorder),
            Reordering::AccessPoint => None,
        };
        let mut round = Round::open(port, now);
        self.pressure.reclaimed(round.reclaimed());
        let mut room = network.room();
        // A link that ended, or a stopping data, ends its agreements: what
        // the reorder retains goes back undelivered.
        if let Some(reorder) = &mut reorder {
            let mut agreements = reorder.agreements.view();
            // The stop ends the links before its round: the link is none.
            // A link made anew, or its key removed, is another than theirs.
            let running = agreements.association();
            if running.is_some() && running != reorder.link {
                // The frames they retained go back first, undelivered.
                for handle in agreements.held() {
                    round.release(handle);
                }
                match flow {
                    // A link's end while the data flows ends each agreement
                    // through the port at once.
                    Flow::Flowing => agreements.clear(round.link(), &mut ()),
                    // The data's stop writes no end: the radio's stop ends
                    // the hardware's agreements, and their places rest free
                    // by its `Stopped`, as the key's does.
                    Flow::Stopping => {}
                }
            } else if flow == Flow::Flowing {
                agreements.tick(round.link(), now, &mut ());
            } else {
                // Neither ended nor flowing: the agreements stay as they are.
            }
            if let Some(action) = verified {
                offer(&mut round, reorder, action, told, now);
            }
        }
        // What waits goes first, from its head, as the core decides with
        // what the round reads of each: until the head still waits.
        while let Some(head) = self.pressure.head() {
            let need = match head {
                Waiter::Unit(unit) => need(&round, unit, &mut self.msdus),
                Waiter::Msdu(_) => Need::Copies(1),
            };
            let link = match head {
                Waiter::Unit(unit) => link(&round, unit, &senders),
                Waiter::Msdu(msdu) => self
                    .fragments
                    .frame(msdu)
                    .and_then(|(transmitter, _)| senders.carrying(transmitter))
                    .map_or(Link::Held, Link::from),
            };
            match self.pressure.next(need, link, flow, now, &mut room) {
                Decision::Kept => break,
                decision => self.carry(&mut round, decision, network),
            }
        }
        // Then what the reorder released, in its order.
        self.ready(
            &mut round,
            &mut reorder,
            &mut room,
            network,
            told,
            &mut senders,
            now,
            None,
        );
        // The ring is read in every round, whatever waits.
        let mut staged: usize = 0;
        {
            while let Some(unit) = round.staged() {
                staged = staged.saturating_add(1);
                if flow == Flow::Stopping {
                    // A stopping data takes nothing: it goes back unread.
                    continue;
                }
                let Some(view) = unit.view() else {
                    // `None` does not happen (`Round::unit`): it goes back.
                    self.refusals.count(RxRefusal::Place);
                    continue;
                };
                if let Some(event) = senders.heard(&view, now) {
                    told.client(event);
                }
                match route(&view, &mut senders) {
                    Route::Back => {}
                    Route::Controller(peer) => told.frame(peer, &view),
                    Route::Refuse(reason) => self.refusals.count(reason),
                    Route::Agreements(action) => {
                        if let Some(reorder) = &mut reorder {
                            offer(&mut round, reorder, action, told, now);
                        }
                    }
                    Route::Fragment(from) => {
                        // Read here and copied: the unit is not taken, and
                        // goes back at the round's close.
                        let ordered = |tid| {
                            reorder
                                .as_mut()
                                .is_some_and(|reorder| reorder.agreements.view().orders(tid))
                        };
                        match joined(
                            &view,
                            &mut senders,
                            from.peer,
                            ordered,
                            now,
                            &mut self.fragments,
                        ) {
                            Ok(None) => {}
                            Ok(Some(msdu)) => {
                                let decision = self.pressure.offer(
                                    Waiter::Msdu(msdu),
                                    Need::Copies(1),
                                    from.carrying.into(),
                                    Taken::Aside,
                                    P::STAGING,
                                    now,
                                    &mut room,
                                );
                                self.carry(&mut round, decision, network);
                            }
                            Err(reason) => self.refusals.count(reason),
                        }
                    }
                    Route::Control | Route::Data => {
                        let control = matches!(view.head, RxHead::Control(_));
                        let handle = unit.take();
                        // The places taken outside the core before the frame
                        // joins: the reorder's retained (a release keeps
                        // their places).
                        let outside = reorder
                            .as_mut()
                            .map_or(0, |reorder| reorder.agreements.view().retained());
                        let taken = Taken::Newcomer { outside };
                        let place = handle.place();
                        let delivered = match &mut reorder {
                            Some(reorder) => self.reordered(&mut round, handle, reorder, now),
                            None => Some(handle),
                        };
                        match delivered {
                            // A control frame no reorder reads goes back.
                            Some(handle) if control => round.release(handle),
                            Some(handle) => {
                                self.next_in_order(
                                    &mut round,
                                    handle,
                                    &mut room,
                                    network,
                                    told,
                                    &mut senders,
                                    now,
                                    taken,
                                );
                            }
                            None => {}
                        }
                        // What the frame released follows it (the frame
                        // itself, when the reorder let it go with them).
                        self.ready(
                            &mut round,
                            &mut reorder,
                            &mut room,
                            network,
                            told,
                            &mut senders,
                            now,
                            Some((place, taken)),
                        );
                    }
                }
            }
        }
        let rest = round.close();
        // The head's bound: the oldest waiting unit's moment and `late`.
        let bound = self.pressure.bound();
        // The reorder's gap and the agreements' inactivity wake too.
        let deadline = reorder
            .as_mut()
            .and_then(|reorder| reorder.agreements.deadline());
        let earliest = |at: Option<Instant>| match (at, deadline) {
            (Some(at), Some(deadline)) => Some(at.min(deadline)),
            (at, None) => at,
            (None, deadline) => deadline,
        };
        let soonest = |first: Option<Instant>, second: Option<Instant>| match (first, second) {
            (Some(first), Some(second)) => Some(first.min(second)),
            (first, None) => first,
            (None, second) => second,
        };
        // What waits wakes at the network's return or at the head's bound.
        let (rest, ring) = match rest {
            PortRest::Round => (Rest::Round, Ring::Holds),
            PortRest::At(at) => (Rest::Wake(earliest(soonest(Some(at), bound))), Ring::Holds),
            PortRest::Signal => (Rest::Wake(earliest(bound)), Ring::Empty),
        };
        Rounded { rest, staged, ring }
    }

    /// A taken data unit or control frame through the reorder: delivered
    /// now (its handle back), or retained or given back (`None`).
    fn reordered<P, K, const BANKS: usize, const WINDOW: usize>(
        &mut self,
        round: &mut Round<'_, 'id, P>,
        handle: UnitHandle<'id>,
        reorder: &mut Reorder<'_, 'id, K, BANKS, WINDOW>,
        now: Instant,
    ) -> Option<UnitHandle<'id>>
    where
        P: DataPlanePort<'id>,
        K: Ieee80211Capabilities,
    {
        let mut agreements = reorder.agreements.view();
        // One place stays free for the frame that closes a hole: the core's
        // rule, beside the reorder's retained.
        let retain = self.pressure.retain_room(agreements.retained(), P::STAGING);
        let control = round
            .unit(&handle)
            .is_some_and(|view| matches!(view.head, RxHead::Control(_)));
        let disposition = match round.unit(&handle) {
            Some(view) => agreements.receive(
                now,
                Some(Eui48::new(reorder.local)),
                handle,
                RxView {
                    head: view.head,
                    bytes: view.bytes,
                },
                view.meta,
                retain,
                &mut (),
            ),
            // `None` does not happen (`Round::unit`): it goes back.
            None => RxDisposition::Recycle(handle),
        };
        match disposition {
            RxDisposition::Deliver(handle) => Some(handle),
            RxDisposition::Retained => None,
            RxDisposition::Recycle(handle) => {
                // A BlockAckReq read goes back; an old frame, a duplicate or
                // a frame with no place is refused, counted.
                round.release(handle);
                if !control {
                    self.refusals.count(RxRefusal::Reorder);
                }
                None
            }
        }
    }

    /// Deliver what the reorder released, in its order, behind what waits;
    /// a held link's is refused.
    #[expect(
        clippy::too_many_arguments,
        reason = "the round, the reorder, the network's room and end, the controller and the links"
    )]
    fn ready<M, P, N, C, S, K, const BANKS: usize, const WINDOW: usize, const PEERS: usize>(
        &mut self,
        round: &mut Round<'_, 'id, P>,
        reorder: &mut Option<&mut Reorder<'_, 'id, K, BANKS, WINDOW>>,
        room: &mut Room,
        network: &mut N,
        told: &mut C,
        senders: &mut S,
        now: Instant,
        newcomer: Option<(u8, Taken)>,
    ) where
        P: DataPlanePort<'id>,
        N: Network<M, P::Lent>,
        C: Told<'id>,
        S: Senders<PEERS>,
        K: Ieee80211Capabilities,
    {
        let Some(reorder) = reorder else {
            return;
        };
        let mut agreements = reorder.agreements.view();
        // A unit the reorder lets go holds its place already, but for the
        // newcomer of this round, which the reorder may let go itself (the
        // frame that closes a hole).
        while let Some(handle) = agreements.pop_ready() {
            let taken = match newcomer {
                Some((place, taken)) if place == handle.place() => taken,
                _ => Taken::InPlace,
            };
            self.next_in_order(round, handle, room, network, told, senders, now, taken);
        }
    }

    /// A unit the reorder let go in order: its packet number and its
    /// Sequence Control are taken, or it is refused; then EAPOL goes to the
    /// controller, read in place and back; data is offered to the pressure
    /// rule with its need and link, and what it decides carried out.
    ///
    /// The packet number is read here, before a delivery writes Ethernet
    /// addresses over its header; what waits for the network was checked.
    #[expect(
        clippy::too_many_arguments,
        reason = "the round, the unit, the network's room and end, the controller, the links, the clock and its place"
    )]
    fn next_in_order<M, P, N, C, S, const PEERS: usize>(
        &mut self,
        round: &mut Round<'_, 'id, P>,
        handle: UnitHandle<'id>,
        room: &mut Room,
        network: &mut N,
        told: &mut C,
        senders: &mut S,
        now: Instant,
        taken: Taken,
    ) where
        P: DataPlanePort<'id>,
        N: Network<M, P::Lent>,
        C: Told<'id>,
        S: Senders<PEERS>,
    {
        let from = round.unit(&handle).and_then(|view| {
            let from = senders.of(view.head.header()?)?;
            Some((from, view))
        });
        let link = match from {
            Some((from, view)) => {
                if let Err(reason) = accept(&view, senders, from.peer) {
                    round.release(handle);
                    self.refusals.count(reason);
                    return;
                }
                if eapol(&view) {
                    told.frame(Some(from.peer), &view);
                    round.release(handle);
                    return;
                }
                from.carrying.into()
            }
            // Its link ended while the reorder held it.
            None => Link::Held,
        };
        let need = need(round, &handle, &mut self.msdus);
        let decision = self.pressure.offer(
            Waiter::Unit(handle),
            need,
            link,
            taken,
            P::STAGING,
            now,
            room,
        );
        self.carry(round, decision, network);
    }

    /// Carry out what the core decided of a unit, its MSDUs the ones its
    /// need was read with just before.
    fn carry<M, P, N>(
        &mut self,
        round: &mut Round<'_, 'id, P>,
        decision: Decision<Waiter<'id>, Loan>,
        network: &mut N,
    ) where
        P: DataPlanePort<'id>,
        N: Network<M, P::Lent>,
    {
        match decision {
            Decision::Kept => {}
            Decision::Back(waiter) => self.give_back(round, waiter),
            Decision::Refused(waiter, reason) => {
                self.give_back(round, waiter);
                self.refusals.count(reason);
            }
            // Only a unit is offered as one that may be lent.
            Decision::Lend(Waiter::Msdu(msdu), ..) => {
                self.pressure.reclaimed(1);
                self.fragments.free(msdu);
                self.refusals.count(RxRefusal::Place);
            }
            Decision::Copy(Waiter::Msdu(msdu), mut permits) => {
                match (permits.take(), self.fragments.frame(&msdu)) {
                    (Some(permit), Some((_, frame))) => network.copied(permit, frame),
                    _ => self.refusals.count(RxRefusal::Place),
                }
                self.fragments.free(msdu);
            }
            Decision::Lend(Waiter::Unit(handle), Loan { lendable, msdu }, permit) => {
                if round.write_addresses(&handle, msdu.addresses).is_ok() {
                    let lent = round.lend(handle, lendable);
                    network.lent(permit, lent, msdu.span);
                } else {
                    // The MSDU was found inside the unit: the port refuses
                    // no write of it. The loan the core counted comes back.
                    self.pressure.reclaimed(1);
                    round.release(handle);
                    self.refusals.count(RxRefusal::Place);
                }
            }
            Decision::Copy(Waiter::Unit(handle), mut permits) => {
                for msdu in &self.msdus {
                    if round.write_addresses(&handle, msdu.addresses).is_err() {
                        self.refusals.count(RxRefusal::Place);
                        continue;
                    }
                    let start = usize::from(msdu.span.offset);
                    let end = start.saturating_add(usize::from(msdu.span.length));
                    match (
                        permits.take(),
                        round
                            .unit(&handle)
                            .and_then(|view| view.bytes.get(start..end)),
                    ) {
                        (Some(permit), Some(frame)) => network.copied(permit, frame),
                        _ => self.refusals.count(RxRefusal::Place),
                    }
                }
                // Copied: the unit goes back at the round's close.
                round.release(handle);
            }
        }
    }

    /// What waited goes back undelivered: a unit to the ring at the round's
    /// close, an MSDU's context to the next.
    fn give_back<P>(&mut self, round: &mut Round<'_, 'id, P>, waiter: Waiter<'id>)
    where
        P: DataPlanePort<'id>,
    {
        match waiter {
            Waiter::Unit(handle) => round.release(handle),
            Waiter::Msdu(msdu) => self.fragments.free(msdu),
        }
    }
}

#[cfg(test)]
impl Waiter<'_> {
    /// A name for the search: a unit's place, or its context past them.
    fn name(&self) -> u8 {
        match self {
            Self::Unit(unit) => unit.place(),
            Self::Msdu(_) => u8::MAX,
        }
    }
}

/// What a loan needs: the unit's proof that it can be lent and its one
/// MSDU.
#[derive(Clone, Copy, Debug)]
struct Loan {
    lendable: Lendable,
    msdu: Msdu,
}

/// What a unit needs of the network, from its bytes: one MSDU it may lend,
/// else the frames to copy, else the reason it is unread. Its MSDUs are left
/// in `msdus` for the delivery.
fn need<'id, P: DataPlanePort<'id>>(
    round: &Round<'_, 'id, P>,
    handle: &UnitHandle<'id>,
    msdus: &mut heapless::Vec<Msdu, AMSDU_MSDUS>,
) -> Need<Loan> {
    let Some(view) = round.unit(handle) else {
        // `None` does not happen (`Round::unit`).
        msdus.clear();
        return Need::Unread(RxRefusal::Place);
    };
    if let Err(reason) = self::msdus(&view, msdus) {
        return Need::Unread(reason);
    }
    match (msdus.as_slice(), view.lendable()) {
        ([msdu], Some(lendable)) => Need::Lendable(Loan {
            lendable,
            msdu: *msdu,
        }),
        (msdus, _) => Need::Copies(u8::try_from(msdus.len()).unwrap_or(u8::MAX)),
    }
}

impl From<Carrying> for Link {
    fn from(carrying: Carrying) -> Self {
        match carrying {
            Carrying::Carrying => Self::Carrying,
            Carrying::Held => Self::Held,
        }
    }
}

/// Whether a unit's link carries: a held link's (or of no link) is held.
fn link<'id, P, S, const PEERS: usize>(
    round: &Round<'_, 'id, P>,
    handle: &UnitHandle<'id>,
    senders: &S,
) -> Link
where
    P: DataPlanePort<'id>,
    S: Senders<PEERS>,
{
    round
        .unit(handle)
        .and_then(|view| senders.of(view.head.header()?))
        .map_or(Link::Held, |from| from.carrying.into())
}

/// Where a staged unit goes.
enum Route<const PEERS: usize> {
    /// Back to the ring at the round's close: a control frame (its reader
    /// is the reorder, C2), a frame of no link of ours, a Null.
    Back,
    /// Read by the controller inside the round, then back.
    Controller(Option<Peer<PEERS>>),
    /// Taken for the network, or EAPOL for the controller: it takes its
    /// number in a receive agreement's window first, and goes on when the
    /// reorder releases it (at once without an agreement).
    Data,
    /// A fragment of an MSDU of the linked peer: copied into its context.
    Fragment(RxPeer<PEERS>),
    /// A control frame: the reorder reads a BlockAckReq.
    Control,
    /// An open Block Ack Action of a receive agreement, of a linked peer
    /// whose management frames are not protected: the agreements take it.
    Agreements(BlockAckAction),
    /// Refused, counted, back.
    Refuse(RxRefusal),
}

/// Whether `action` is of an agreement this end receives under: the peer
/// asks for it as its originator, or ends it so. An ADDBA Response and a
/// recipient's DELBA are of a transmit agreement, which the controller
/// negotiates.
const fn receives(action: BlockAckAction) -> bool {
    match action {
        BlockAckAction::AddbaRequest { .. }
        | BlockAckAction::Delba {
            initiator: DelbaInitiator::Originator,
            ..
        } => true,
        BlockAckAction::AddbaResponse { .. }
        | BlockAckAction::Delba {
            initiator: DelbaInitiator::Recipient,
            ..
        } => false,
    }
}

/// Offer `action` of the station's link to its receive agreements, in
/// `round`; a link that is none takes nothing.
fn offer<'id, P, C, K, const BANKS: usize, const WINDOW: usize>(
    round: &mut Round<'_, 'id, P>,
    reorder: &mut Reorder<'_, 'id, K, BANKS, WINDOW>,
    action: BlockAckAction,
    told: &mut C,
    now: Instant,
) where
    P: DataPlanePort<'id, Caps = K>,
    C: Told<'id>,
    K: Ieee80211Capabilities,
{
    let (Some(bssid), Some(association)) = (reorder.bssid, reorder.link) else {
        return;
    };
    let mut agreements = reorder.agreements.view();
    let answer = agreements.offer(
        round.link(),
        now,
        association,
        bssid,
        action,
        reorder.admitted,
        &mut (),
    );
    // Unanswered (no reply place or bank yet): the peer asks again.
    let (Ok(()) | Err(RxBlockAckRefused::Capacity(_))) = answer;
    if agreements.next_reply().is_some() {
        told.reply_owed();
    }
}

/// The route of a staged unit. It takes nothing: a frame's packet number
/// and Sequence Control are taken as it leaves the reorder ([`accept`]).
fn route<M: RxMetadata, const PEERS: usize>(
    view: &Received<'_, M>,
    senders: &mut impl Senders<PEERS>,
) -> Route<PEERS> {
    let RxHead::Frame(header) = view.head else {
        return Route::Control;
    };
    let from = senders.of(header);
    if header.control.is_management_frame() {
        // Of a link that protects its management frames every Action is the
        // controller's, which verifies it: a protected frame's body begins
        // with its CCMP header, whose octets name no category, and an open
        // one proves nothing.
        if from.is_some_and(|from| from.management == FrameProtection::Unprotected)
            && !header.control.protected()
            && header.control.management_subtype()
                == oer_protocols_ieee80211_wire::frame::ManagementSubtype::Action
            && let Some(action) = view
                .bytes
                .get(usize::from(header.body)..)
                .and_then(parse_block_ack_action)
            && receives(action)
        {
            return Route::Agreements(action);
        }
        return Route::Controller(from.map(|from| from.peer));
    }
    let Some(from) = from.filter(|_| header.control.is_data()) else {
        return Route::Back;
    };
    if header.control.is_null_data() {
        return Route::Back;
    }
    let protected = header.control.protected();
    if protected && !verified(view.meta.common().crypto) {
        return Route::Refuse(RxRefusal::Unverified);
    }
    let eapol = eapol(view);
    if !protected && from.protection == LinkProtection::Ccmp {
        // Anybody can have sent it: EAPOL is the controller's to judge, and
        // reaches it beside the window and the filter, which it would move.
        return if eapol {
            Route::Controller(Some(from.peer))
        } else {
            Route::Refuse(RxRefusal::Unverified)
        };
    }
    if from.carrying == Carrying::Held && !eapol {
        return Route::Refuse(RxRefusal::LinkHeld);
    }
    if returned(header, from.own) {
        return Route::Refuse(RxRefusal::Own);
    }
    match look(view, header, senders, from.peer) {
        Ok(()) if fragment(header) => Route::Fragment(from),
        Ok(()) => Route::Data,
        Err(reason) => Route::Refuse(reason),
    }
}

/// Whether a frame is a part of its MSDU: more follow, or it is not the
/// first.
const fn fragment(header: &RxHeader) -> bool {
    header.control.more_fragments() || header.sequence_control.fragment() != 0
}

/// Take a fragment of `peer`, which passed the look, and join it to its
/// MSDU: the MSDU when this was its last. Only an individually addressed
/// MSDU comes in fragments, and no A-MSDU does (IEEE Std 802.11-2020, 10.4
/// and 10.11); a TID that an agreement orders (`ordered`) has none.
fn joined<M, const PEERS: usize>(
    view: &Received<'_, M>,
    senders: &mut impl Senders<PEERS>,
    peer: Peer<PEERS>,
    ordered: impl FnOnce(Tid) -> bool,
    now: Instant,
    fragments: &mut Fragments<'_>,
) -> Result<Option<WholeMsdu>, RxRefusal> {
    let header = view.head.header().ok_or(RxRefusal::Fragment)?;
    let tid = header.qos.map(|qos| qos.tid());
    if !individual(header) || header.qos.is_some_and(|qos| qos.amsdu()) || tid.is_some_and(ordered)
    {
        return Err(RxRefusal::Fragment);
    }
    let number = numbered(view, header)?.map(|numbered| numbered.number);
    accept(view, senders, peer)?;
    let (from, length) = payload_of(header, view.bytes).ok_or(RxRefusal::Fragment)?;
    let part = from
        .checked_add(length)
        .and_then(|to| view.bytes.get(from..to))
        .ok_or(RxRefusal::Fragment)?;
    let (destination, source) = match role_of(header) {
        DataInterfaceRole::Station => (header.receiver, header.address3),
        DataInterfaceRole::AccessPoint => (header.address3, header.transmitter),
    };
    let fragment = Fragment {
        lane: Lane {
            transmitter: header.transmitter,
            tid,
        },
        destination,
        source,
        sequence: header.sequence_control,
        more: if header.control.more_fragments() {
            MoreFragments::Follow
        } else {
            MoreFragments::Last
        },
        number,
        part,
    };
    match fragments.join(&fragment, now) {
        Ok(Joined::Begun) => Ok(None),
        // EAPOL is the controller's, which reads whole frames of the ring.
        Ok(Joined::Whole(msdu, EtherType::EAPOL)) => {
            fragments.free(msdu);
            Err(RxRefusal::Fragment)
        }
        Ok(Joined::Whole(msdu, _)) => Ok(Some(msdu)),
        Err(_) => Err(RxRefusal::Fragment),
    }
}

/// Whether a data frame is this interface's own group frame, which its
/// access point sent to the whole BSS, the interface with it (IEEE Std
/// 802.11-2020, 10.3.6). An A-MSDU's Address 3 names no source.
fn returned(header: &RxHeader, own: Eui48) -> bool {
    header.control.ds() == 2
        && !individual(header)
        && header.address3 == own
        && !header.qos.is_some_and(|qos| qos.amsdu())
}

/// Whether a frame is addressed to one station.
const fn individual(header: &RxHeader) -> bool {
    IndividualAddress::new(header.receiver).is_some()
}

/// What a protected frame counts in: its lane and its packet number.
struct Numbered {
    under: KeyName,
    lane: CcmpReplayLane,
    number: CcmpPacketNumber,
}

/// What a data frame counts in under the installed key its address asks
/// for; `None` for an unprotected frame. The address decides the key and the
/// CCMP header has to name the same: a group key's holder, which is every
/// client of a BSS, sends no individually addressed frame with it.
fn numbered<M>(view: &Received<'_, M>, header: &RxHeader) -> Result<Option<Numbered>, RxRefusal> {
    if !header.control.protected() {
        return Ok(None);
    }
    let ccmp = view
        .bytes
        .get(usize::from(header.body)..)
        .and_then(|body| body.first_chunk::<CCMP_HEADER_LEN>())
        .and_then(|bytes| CcmpHeader::parse(*bytes).ok())
        .ok_or(RxRefusal::Undecapsulable)?;
    let under = if individual(header) {
        (ccmp.key_id() == CcmpKeyId::PAIRWISE).then_some(KeyName::Pairwise)
    } else {
        GroupKeyId::new(ccmp.key_id().value()).map(KeyName::Group)
    };
    Ok(Some(Numbered {
        under: under.ok_or(RxRefusal::NoKey)?,
        lane: header
            .qos
            .map_or(CcmpReplayLane::NonQos, |qos| CcmpReplayLane::Tid(qos.tid())),
        number: ccmp.packet_number(),
    }))
}

/// Look whether a data frame of `peer` was taken before, and change
/// nothing. What this refuses, [`accept`] would refuse too, a frontier
/// only rising while its key lives; refused here it never moves the window
/// of an agreement, whose Sequence Number is not authenticated (IEEE Std
/// 802.11-2020, 12.5.3.3.3).
fn look<M, const PEERS: usize>(
    view: &Received<'_, M>,
    header: &RxHeader,
    senders: &mut impl Senders<PEERS>,
    peer: Peer<PEERS>,
) -> Result<(), RxRefusal> {
    let numbered = numbered(view, header)?;
    // The sender was found linked: `None` does not happen.
    let Checks { key, accepted } = senders
        .checks(peer, numbered.as_ref().map(|numbered| numbered.under))
        .ok_or(RxRefusal::LinkHeld)?;
    let key = match numbered {
        Some(numbered) => Some((numbered, key.ok_or(RxRefusal::NoKey)?)),
        None => None,
    };
    let retry = if header.control.retry() {
        RetrySubfield::Set
    } else {
        RetrySubfield::Clear
    };
    // A group frame is not acknowledged and has no retry.
    if individual(header)
        && accepted.is_duplicate(
            retry,
            header.sequence_control,
            header.qos.map(|qos| qos.tid()),
        )
    {
        return Err(RxRefusal::Duplicate);
    }
    if let Some((Numbered { lane, number, .. }, key)) = key {
        // The candidate is let go: nothing is committed.
        key.prepare(lane, number)
            .map(drop)
            .map_err(|_| RxRefusal::Replayed)?;
    }
    Ok(())
}

/// Take a data frame of `peer` in its order: its packet number is its
/// lane's highest from now on, its Sequence Control the last accepted of
/// its sequence space.
fn accept<M, const PEERS: usize>(
    view: &Received<'_, M>,
    senders: &mut impl Senders<PEERS>,
    peer: Peer<PEERS>,
) -> Result<(), RxRefusal> {
    let RxHead::Frame(header) = view.head else {
        return Ok(());
    };
    let numbered = numbered(view, header)?;
    // The sender was found linked: `None` does not happen.
    let Checks { key, accepted } = senders
        .checks(peer, numbered.as_ref().map(|numbered| numbered.under))
        .ok_or(RxRefusal::LinkHeld)?;
    if let Some(Numbered { lane, number, .. }) = numbered {
        key.ok_or(RxRefusal::NoKey)?
            .commit_immediate(lane, number)
            .map_err(|_| RxRefusal::Replayed)?;
    }
    if individual(header) {
        accepted.accept(header.sequence_control, header.qos.map(|qos| qos.tid()));
    }
    Ok(())
}

/// Whether a data frame is EAPOL: one MSDU of its EtherType. Inside an
/// A-MSDU it is refused with the unit ([`RxRefusal::AggregatedEapol`]).
fn eapol<M>(view: &Received<'_, M>) -> bool {
    matches!(only_ether_type(view), Some(EtherType::EAPOL))
}

/// Whether the port's evidence says the frame was decrypted and its
/// integrity checked.
const fn verified(crypto: RxEvidence<RxCryptoStatus>) -> bool {
    matches!(
        crypto,
        RxEvidence::HardwareObserved(RxCryptoStatus::DecryptedAndIntegrityVerified)
            | RxEvidence::ProtocolValidated(RxCryptoStatus::DecryptedAndIntegrityVerified)
    )
}

/// Where a data frame's payload lies in its bytes: after its MAC header and,
/// when protected, the CCMP header the port keeps; to the end of the bytes
/// (the port's bytes end at the body: a MIC the hardware checked is not in
/// them).
fn payload_of(header: &RxHeader, bytes: &[u8]) -> Option<(usize, usize)> {
    let offset = usize::from(header.body).checked_add(if header.control.protected() {
        CCMP_HEADER_LEN
    } else {
        0
    })?;
    Some((offset, bytes.len().checked_sub(offset)?))
}

/// How a data frame is addressed, from its DS bits: from the DS to a
/// station, or to the DS from a client (IEEE Std 802.11-2020, 9.2.4.1.4).
const fn role_of(header: &RxHeader) -> DataInterfaceRole {
    match header.control.ds() {
        2 => DataInterfaceRole::Station,
        _ => DataInterfaceRole::AccessPoint,
    }
}

/// The EtherType of a data frame of one MSDU, when it decapsulates.
fn only_ether_type<M>(view: &Received<'_, M>) -> Option<EtherType> {
    let RxHead::Frame(header) = view.head else {
        return None;
    };
    if header.qos.is_some_and(|qos| qos.amsdu()) {
        return None;
    }
    let role = role_of(header);
    let (offset, length) = payload_of(header, view.bytes)?;
    let mut frames = decapsulate_data_frames(role, view.bytes, offset, length).ok()?;
    frames.next()?.ok().map(|msdu| msdu.ether_type)
}

/// One MSDU of a unit: where its Ethernet frame lies once its addresses
/// are written.
#[derive(Clone, Copy, Debug)]
struct Msdu {
    addresses: EthernetAddresses,
    span: EthernetSpan,
}

/// The MSDUs of a data unit into `msdus`, validated whole before any is
/// written.
fn msdus<M>(
    view: &Received<'_, M>,
    msdus: &mut heapless::Vec<Msdu, AMSDU_MSDUS>,
) -> Result<(), RxRefusal> {
    msdus.clear();
    let RxHead::Frame(header) = view.head else {
        return Err(RxRefusal::Undecapsulable);
    };
    let role = role_of(header);
    let (offset, length) = payload_of(header, view.bytes).ok_or(RxRefusal::Undecapsulable)?;
    let frames = decapsulate_data_frames(role, view.bytes, offset, length)
        .map_err(|_| RxRefusal::Undecapsulable)?;
    let start = view.bytes.as_ptr().addr();
    for frame in frames {
        let frame = frame.map_err(|_| RxRefusal::Undecapsulable)?;
        if frame.ether_type == EtherType::EAPOL {
            // Alone it went to the controller: this is an A-MSDU's.
            return Err(RxRefusal::AggregatedEapol);
        }
        // The payload follows the EtherType: its offset in the unit names
        // where the Ethernet frame begins once its addresses are written.
        let payload = frame
            .payload
            .as_ptr()
            .addr()
            .checked_sub(start)
            .ok_or(RxRefusal::Undecapsulable)?;
        let ether_type = payload.checked_sub(2).ok_or(RxRefusal::Undecapsulable)?;
        let begin = ether_type
            .checked_sub(12)
            .ok_or(RxRefusal::Undecapsulable)?;
        let end = payload
            .checked_add(frame.payload.len())
            .ok_or(RxRefusal::Undecapsulable)?;
        let msdu = Msdu {
            addresses: EthernetAddresses {
                destination: frame.destination,
                source: frame.source,
                ether_type_at: u16::try_from(ether_type).map_err(|_| RxRefusal::Undecapsulable)?,
            },
            span: EthernetSpan {
                offset: u16::try_from(begin).map_err(|_| RxRefusal::Undecapsulable)?,
                length: u16::try_from(end.saturating_sub(begin))
                    .map_err(|_| RxRefusal::Undecapsulable)?,
            },
        };
        msdus.push(msdu).map_err(|_| RxRefusal::AmsduTooLong)?;
    }
    if msdus.is_empty() {
        return Err(RxRefusal::Undecapsulable);
    }
    Ok(())
}
