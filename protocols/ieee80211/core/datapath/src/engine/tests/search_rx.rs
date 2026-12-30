//! Every order of a station engine's receive sections over the model port,
//! as `design/engine-model-rx.py` searches its model: the ring's signal
//! with a data frame, an A-MSDU, EAPOL or a management frame arrived, the network's return of a lent unit, its copy room
//! changed, the reorder's gap, the head's bound, the controller's hold of
//! the link and its release, the data's stop, a round owed.
//!
//! The network lends one unit at most and copies one frame a round while
//! its copy room is open; the model port has eight places. The world keeps
//! its own record: what arrived, what the network got and gave back, what
//! the controller read, the moment each unit began to wait. Properties are
//! read through the engine's public API and what the model port and the
//! test's network show; each is named by the model's number (`P1` …
//! `P14`), and the model's properties without a twin here are named in
//! the pull request. States are merged by their whole key, the engine's
//! and the model port's included. The waiting units' moments enter it as
//! their order with its ties, and the agreements' gap deadline as its place
//! in that order: the values go, the order stays. This loses no world the
//! rule tells apart: the rule reads a moment only against a deadline (a
//! head is late, a gap is due), the search's clock moves only to a
//! deadline (`Late`, `Gap`) or by a step's microsecond, which changes no
//! deadline's order, and between steps no unit is late (P8).

use super::search_both::Reach;
use super::*;
use oer_protocols_ieee80211_testing_model::StationModel;
use std::string::String;

/// The most steps of a path.
const DEPTH: usize = 24;

/// What the search may still do.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(super) struct Bounds {
    /// Frames that arrive, of the mode's list ([`PLAIN`], [`AGREED`]).
    pub units: usize,
    /// Frames, among them, that land without a round: the port's receive fact asks for it.
    pub lies: usize,
    /// Lent units the network gives back.
    pub returns: usize,
    /// Stops of the data.
    pub stops: usize,
    /// Copies the network consumes, each giving its room back.
    pub frees: usize,
    /// Reorder gaps that time out.
    pub gaps: usize,
    /// Holds of the link by its controller (each may be released).
    pub holds: usize,
    /// The units the network may hold at once (the model's loan is one).
    pub loans: u8,
}

/// Whether the world's link has a receive agreement on TID 0.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(super) enum Agreement {
    None,
    /// From sequence number 0, a window of eight.
    Tid0,
    /// The same on a protected link, its key installed: beside the access
    /// point's frames, what a stranger sends in its name.
    Protected,
    /// None, on an open link whose access point sends its frames again.
    Retried,
    /// None, and data enough to take every place.
    Crowded,
    /// As [`Self::Tid0`], and data enough to take every place, a hole among it.
    CrowdedTid0,
    /// As [`Self::Tid0`], with units that the port joined.
    JoinedTid0,
}

impl Agreement {
    /// Whether the link's data is reordered.
    fn agreed(self) -> bool {
        match self {
            Self::Tid0 | Self::Protected | Self::CrowdedTid0 | Self::JoinedTid0 => true,
            Self::None | Self::Retried | Self::Crowded => false,
        }
    }
}

/// The frames that may arrive without an agreement, the first `units` of
/// them, a kind at a time in their order: the list C1 searched, with an
/// A-MSDU (which the network cannot borrow) second and EAPOL fifth.
const PLAIN: [(Kind, u16); 8] = [
    (Kind::Data, 0),
    (Kind::Amsdu, 0),
    (Kind::Data, 0),
    (Kind::Management, 0),
    (Kind::Eapol, 0),
    (Kind::Data, 0),
    (Kind::Management, 0),
    (Kind::Data, 0),
];

/// The frames that may arrive under an agreement, the first `units` of
/// them, in any order, each with its number: one before the first, an
/// A-MSDU, the first, a management frame, a fourth number (sent only once
/// the first came, so that it lies inside the small port's window of three
/// and the world's arithmetic needs no window's move), then retries (the model's list, ordered so that each
/// kind is within the ordinary bounds).
const AGREED: [(Kind, u16); 8] = [
    (Kind::Data, 1),
    (Kind::Amsdu, 2),
    (Kind::Data, 0),
    (Kind::Management, 0),
    (Kind::Data, 3),
    (Kind::Data, 1),
    (Kind::Data, 2),
    (Kind::Management, 0),
];

/// The frames that may arrive on a protected link under an agreement: the
/// access point's, each protected with a packet number of its own, and a
/// stranger's, which must change nothing: the frame of number 0 recorded
/// from the air (sent once the network got it) and an unprotected EAPOL
/// frame, each as a Sequence Number far ahead of the window.
const PROTECTED: [(Kind, u16); 5] = [
    (Kind::Data, 1),
    (Kind::Data, 0),
    (Kind::Recorded, 0),
    (Kind::Stranger, 0),
    (Kind::Data, 2),
];

/// The Sequence Number of a stranger's frame, far ahead of every window.
const AHEAD: u16 = 900;

/// The frames of an access point that hears no acknowledgement: a retry is
/// the last data frame that arrived, its Retry bit set.
const RETRIED: [(Kind, u16); 5] = [
    (Kind::Data, 0),
    (Kind::Retry, 0),
    (Kind::Data, 0),
    (Kind::Retry, 0),
    (Kind::Retry, 0),
];

/// Data for each of the small port's places, and what passes through the last one.
const CROWDED: [(Kind, u16); 5] = [
    (Kind::Data, 0),
    (Kind::Data, 0),
    (Kind::Data, 0),
    (Kind::Data, 0),
    (Kind::Management, 0),
];

/// The same under an agreement: number 2 is lost on the air, so what is behind it is
/// retained while the places fill.
const CROWDED_AGREED: [(Kind, u16); 5] = [
    (Kind::Data, 0),
    (Kind::Data, 1),
    (Kind::Data, 3),
    (Kind::Data, 4),
    (Kind::Management, 0),
];

/// Joined units among others under an agreement, each number with a hole before it in some order;
/// the last lies inside the window once a joined one came.
const JOINED: [(Kind, u16); 5] = [
    (Kind::Data, 1),
    (Kind::Joined, 2),
    (Kind::Data, 0),
    (Kind::Joined, 3),
    (Kind::Data, 4),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
enum Kind {
    /// The last data frame that arrived, sent again.
    Retry,
    /// A protected frame the network got, sent again as another number.
    Recorded,
    /// An unprotected EAPOL frame of a protected link.
    Stranger,
    Data,
    /// A data frame carrying an A-MSDU of two MSDUs.
    Amsdu,
    /// A data frame of two MSDUs that the port joined in the last of its long places: never lent to the
    /// network, and it waits behind no hole.
    Joined,
    /// EAPOL of the linked peer: the controller's.
    Eapol,
    Management,
}

/// One step of the search.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Move {
    /// The frame of this index of the mode's list arrives: the ring's signal.
    Arrives(usize),
    /// The same, and no round follows yet: it lies in the ring, whose fact stands.
    Lies(usize),
    /// A reorder gap times out.
    Gap,
    /// The network gives its lent unit at this index back.
    Returns(usize),
    /// The network consumed a copy: its storage takes one more, and it
    /// says so (its wake).
    Frees,
    /// The head's bound comes: the clock moves to the oldest waiting
    /// unit's moment and `late`.
    Late,
    /// The controller holds the link.
    Hold,
    /// The controller lets it go again.
    Release,
    /// The data's stop.
    Stop,
    /// The round that the port's receive fact asks for.
    Round,
}

/// What a search must have reached, by its configuration: properties that hold of the
/// worlds visited say nothing of those the world never offered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fact {
    /// The network got a unit's MSDUs in more steps than one.
    WentInParts,
    /// A window began at a joined unit, past a hole.
    TheWindowMovedForOne,
    /// The network gave a lent unit back.
    LentCameBack,
    /// A unit that had waited for the network was delivered.
    WaitedAndWent,
    /// A unit was refused for its age.
    RefusedLate,
    /// Data was refused for the link's hold.
    RefusedByTheHold,
    /// The data stopped while a unit waited.
    StoppedOverAWait,
    /// A lent unit came back to stopped data.
    CameBackAfterTheStop,
    /// The gap gave a hole up, and what the reorder retained behind it went on.
    ReleasedByTheGap,
    /// The hole's own frame came, and what the reorder retained behind it went on.
    ReleasedByItsFrame,
    /// A unit behind a hole came to the last place, and the hole gave way.
    TheHoleGaveWay,
    /// The places ran out, and the ring was left.
    TheRingWasLeft,
    /// The data stopped while the reorder retained a unit.
    StoppedOverTheReorder,
    /// A recorded frame was refused, and a later one of the access point delivered.
    WentPastARecordedOne,
    /// The controller read a stranger's EAPOL frame, and a later frame of the access
    /// point was delivered.
    WentPastAStranger,
    /// A retry of a delivered frame was refused.
    RetryRefused,
    /// A frame lay in the ring as a step ended, and the round that the fact asked for took it.
    LayAndWasTaken,
}

/// The link as the world's controller left it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Link {
    Carrying,
    Held,
}

/// The world over a model port of `P` staging places, the receive window
/// `W`.
struct World<'w, 'id, const P: usize, const W: usize> {
    engine: &'w mut StationEngineOn<'w, 'id, 2, P, W>,
    around: Around<'id, StationModel, P>,
    left: Bounds,
    agreement: Agreement,
    /// Each arrived frame's index of its mode's list, by its id less one.
    arrived: Vec<usize>,
    /// Under an agreement, the number the world expects the reorder to let
    /// go next: its own arithmetic of what arrived, what went and what a
    /// gap gave up.
    start: u16,
    /// The data ids the network got, in order.
    delivered: Vec<u8>,
    /// What of the network's and the controller's the world read so far.
    received_read: usize,
    frames_read: usize,
    /// Lent units given back.
    returned: usize,
    /// The deliveries the last check saw.
    delivered_seen: usize,
    /// Numbers the reorder took and passed undelivered (a frame refused for
    /// no place to wait), by the world's arithmetic.
    skipped: Vec<u16>,
    /// Each retry that arrived with the data frame it repeats, by id.
    retries: Vec<(u8, u8)>,
    /// The stop asked.
    stopped: bool,
    /// The ring is left until nobody waits.
    drains: bool,
    /// Whether the controller holds the link.
    link: Link,
    /// The world's record of each unit waiting for the network: its id and
    /// the micros it began to wait, kept apart from the engine's.
    waits: Vec<(u8, u64)>,
    owed: Rest,
    reached: Vec<Fact>,
    problems: Vec<&'static str>,
}

impl<'w, 'id, const P: usize, const W: usize> World<'w, 'id, P, W> {
    fn new(
        run: Running<'id, StationModel, P>,
        slot: &'w mut Ground<RoomOf<StationEngineOn<'w, 'id, 2, P, W>>>,
        bounds: Bounds,
        agreement: Agreement,
    ) -> Self {
        let (engine, mut around) = station(run, slot, 4, 2, HOUR);
        around.net.lend_limit = bounds.loans;
        around.net.copy_room = 0;
        // Two units a service, as the model's frontier.
        around.port.set_frontier(2);
        around.port.keep_joined();
        if agreement == Agreement::Protected {
            receive::protect(&mut *engine, &mut around);
        }
        if agreement.agreed() {
            around.port.land(&receive::addba(0), receive::meta());
            let _ = engine.received(&mut around.turn());
            drop(own_frames!(engine, around));
        }
        Self {
            engine,
            around,
            left: bounds,
            agreement,
            start: 0,
            arrived: Vec::new(),
            delivered: Vec::new(),
            received_read: 0,
            frames_read: 0,
            returned: 0,
            delivered_seen: 0,
            skipped: Vec::new(),
            retries: Vec::new(),
            stopped: false,
            drains: false,
            link: Link::Carrying,
            waits: Vec::new(),
            owed: Rest::Event,
            reached: Vec::new(),
            problems: Vec::new(),
        }
    }

    /// The frames that may arrive now: under an agreement any not yet
    /// arrived, else the first of each kind not yet arrived (data frames
    /// without an agreement differ only in their order).
    fn sends(&self) -> Vec<usize> {
        let limit = self.arrived.len() + self.left.units;
        let kinds = self.kinds();
        let left = (0..limit.min(kinds.len())).filter(|index| !self.arrived.contains(index));
        match self.agreement {
            // Number 3 only once number 0 came: inside the window.
            Agreement::Tid0 => left
                .filter(|index| {
                    kinds[*index].1 != 3
                        || self
                            .arrived
                            .iter()
                            .any(|seen| kinds[*seen] == (Kind::Data, 0))
                })
                .collect(),
            // What was recorded was heard on the air and went to the network.
            Agreement::Protected => left
                .filter(|index| {
                    kinds[*index].0 != Kind::Recorded
                        || self
                            .delivered
                            .iter()
                            .any(|id| self.arrived[usize::from(*id) - 1] == 1)
                })
                .collect(),
            // Each inside the window: what comes before the hole came.
            Agreement::CrowdedTid0 => left
                .filter(|index| {
                    *index < 2 || (self.arrived.contains(&0) && self.arrived.contains(&1))
                })
                .collect(),
            Agreement::JoinedTid0 => left
                .filter(|index| {
                    *index < 4 || self.arrived.contains(&1) || self.arrived.contains(&3)
                })
                .collect(),
            Agreement::None | Agreement::Retried | Agreement::Crowded => {
                let mut sends = Vec::new();
                for index in left {
                    if kinds[index].0 == Kind::Retry && self.last_data().is_none() {
                        continue;
                    }
                    if !sends
                        .iter()
                        .any(|seen: &usize| kinds[*seen].0 == kinds[index].0)
                    {
                        sends.push(index);
                    }
                }
                sends
            }
        }
    }

    /// The id of the last data frame that arrived.
    fn last_data(&self) -> Option<u8> {
        let index = self
            .arrived
            .iter()
            .rposition(|index| self.kinds()[*index].0 == Kind::Data)?;
        u8::try_from(index + 1).ok()
    }

    /// The mode's list of frames.
    const fn kinds(&self) -> &'static [(Kind, u16)] {
        match self.agreement {
            Agreement::None => &PLAIN,
            Agreement::Tid0 => &AGREED,
            Agreement::Protected => &PROTECTED,
            Agreement::Retried => &RETRIED,
            Agreement::Crowded => &CROWDED,
            Agreement::CrowdedTid0 => &CROWDED_AGREED,
            Agreement::JoinedTid0 => &JOINED,
        }
    }

    /// The numbers of the data that lies in the ring.
    fn ring_numbers(&self) -> Vec<u16> {
        let read = self
            .arrived
            .len()
            .saturating_sub(self.around.port.ring_len());
        self.arrived[read..]
            .iter()
            .map(|index| self.kinds()[*index])
            .filter(|(kind, _)| matches!(kind, Kind::Data | Kind::Amsdu | Kind::Joined))
            .map(|(_, number)| number)
            .collect()
    }

    /// The numbers of the units the engine holds in a place and has not
    /// lent.
    fn held_units(&self) -> Vec<u16> {
        self.waiting_places()
            .iter()
            .filter_map(|place| {
                let bytes = self.around.port.place_bytes(*place)?;
                (bytes.len() > 24).then(|| u16::from_le_bytes([bytes[22], bytes[23]]) >> 4)
            })
            .collect()
    }

    /// The places of the units that wait for the network: held, not lent to it or to the controller.
    fn waiting_places(&self) -> Vec<Index<PLACES>> {
        let lent: Vec<_> = self
            .around
            .net
            .lent
            .iter()
            .map(|(unit, _)| unit)
            .chain(&self.around.told.up)
            .map(ModelLent::place)
            .collect();
        self.around
            .port
            .held_places()
            .into_iter()
            .filter(|place| !lent.contains(place))
            .collect()
    }

    /// The places of the units that wait for the network, by the world's
    /// own count (see [`Self::waiting`]): a unit the reorder retains is not
    /// among them.
    fn waiting_run(&self) -> Vec<Index<PLACES>> {
        let places = self.waiting_places();
        match self.agreement.agreed() {
            false => places,
            true => {
                let run = self.span();
                places
                    .into_iter()
                    .filter(|place| {
                        self.around.port.place_bytes(*place).is_some_and(|bytes| {
                            bytes.len() > 24
                                && (u16::from_le_bytes([bytes[22], bytes[23]]) >> 4)
                                    .wrapping_sub(self.start)
                                    < run
                        })
                    })
                    .collect()
            }
        }
    }

    /// The units that wait for the network, by the world's own count:
    /// without an agreement every unit held and not lent; under one, the
    /// run of numbers from the next the reorder lets go (released in order,
    /// not yet taken by the network).
    fn waiting(&self) -> usize {
        match self.agreement.agreed() {
            false => self.waiting_places().len(),
            true => {
                let span = self.span();
                self.held_units()
                    .into_iter()
                    .filter(|n| n.wrapping_sub(self.start) < span)
                    .count()
            }
        }
    }

    /// The numbers from the next the reorder lets go that it let go: held
    /// units in order, through the numbers it passed undelivered.
    fn span(&self) -> u16 {
        let held = self.held_units();
        (0_u16..)
            .take_while(|n| {
                let number = self.start.wrapping_add(*n);
                held.contains(&number) || self.skipped.contains(&number)
            })
            .count() as u16
    }

    /// The units the reorder retains, by the world's own count: the held
    /// ones beyond the waiting run.
    fn retained(&self) -> usize {
        self.waiting_places().len().saturating_sub(self.waiting())
    }

    /// Whether the port's receive fact stands: what a round left in the ring has its wake there.
    fn receive_fact(&mut self) -> bool {
        use oer_protocols_ieee80211_contracts_lower_mac::PortWake;
        let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
        let now = Instant::from_micros(self.around.micros);
        self.around.port.poll_facts(&mut cx, now).rx.is_raised()
    }

    fn moves(&mut self) -> Vec<Move> {
        let mut moves = Vec::new();
        if self.left.units > 0 {
            moves.extend(self.sends().into_iter().map(Move::Arrives));
        }
        if self.left.units > 0 && self.left.lies > 0 && !self.stopped {
            moves.extend(self.sends().into_iter().map(Move::Lies));
        }
        if self.left.gaps > 0 && self.retained() > 0 && !self.stopped {
            moves.push(Move::Gap);
        }
        if self.left.returns > 0 {
            moves.extend((0..self.around.net.lent.len()).map(Move::Returns));
        }
        if self.left.frees > 0 {
            moves.push(Move::Frees);
        }
        if self.waiting() > 0 && !self.stopped {
            moves.push(Move::Late);
        }
        if self.left.holds > 0 && self.link == Link::Carrying && !self.stopped {
            moves.push(Move::Hold);
        }
        if self.link == Link::Held && !self.stopped {
            moves.push(Move::Release);
        }
        if !self.stopped && self.left.stops > 0 {
            moves.push(Move::Stop);
        }
        if self.receive_fact() {
            moves.push(Move::Round);
        }
        moves
    }

    /// The frame of `index` of the mode's list lands on the ring.
    fn lands(&mut self, index: usize) {
        self.left.units -= 1;
        self.arrived.push(index);
        let id = self.arrived.len() as u8;
        let (kind, sequence) = self.kinds()[index];
        if kind == Kind::Retry
            && let Some(original) = self.arrived[..self.arrived.len() - 1]
                .iter()
                .rposition(|index| self.kinds()[*index].0 == Kind::Data)
        {
            self.retries.push((id, original as u8 + 1));
        }
        let mut meta = receive::meta();
        let eapol = oer_protocols_ieee802_wire::EtherType::EAPOL.value();
        let frame = match (kind, self.agreement) {
            (Kind::Joined, _) => receive::amsdu_numbered(sequence, &[id, id]),
            (Kind::Data, Agreement::Tid0 | Agreement::CrowdedTid0 | Agreement::JoinedTid0) => {
                receive::qos_data(sequence, id)
            }
            (Kind::Data, Agreement::Protected) => {
                meta = receive::verified();
                receive::ciphered(&receive::qos_data(sequence, id), sequence as u8 + 1)
            }
            (Kind::Data, Agreement::None | Agreement::Retried | Agreement::Crowded) => {
                receive::data(u16::from(id), receive::IPV4, id)
            }
            (Kind::Retry, _) => {
                let original = self.retries.last().map_or(0, |(_, of)| *of);
                receive::retry(receive::data(u16::from(original), receive::IPV4, id))
            }
            (Kind::Recorded, _) => {
                meta = receive::verified();
                receive::ciphered(&receive::qos_data(AHEAD, id), sequence as u8 + 1)
            }
            (Kind::Stranger, _) => receive::as_eapol(receive::qos_data(AHEAD + 1, id)),
            (Kind::Eapol, _) => receive::data(u16::from(id), eapol, id),
            (Kind::Amsdu, _) => receive::amsdu_numbered(sequence, &[id, id]),
            (Kind::Management, _) => receive::beacon(u16::from(id)),
        };
        match kind {
            Kind::Joined => self.around.port.land_joined(&frame, meta),
            _ => self.around.port.land(&frame, meta),
        }
    }

    fn apply(&mut self, action: Move) {
        let refused_before = self.refusals();
        let moved_before = self.windows_moved();
        let engine_refused_before = self.engine.rx_refusals();
        let waits_before = self.waits.clone();
        let link_before = self.link;
        let retained_before = self.retained();
        let held_before = self.held_units();
        let waiting_before = u16::try_from(self.waiting()).unwrap_or(u16::MAX);
        let delivered_before = self.delivered.len();
        let empty_before = held_before.is_empty() && self.around.net.lent.is_empty();
        let reorder_before = self.refusals().reorder;
        let waited = self.waiting_run();
        let services = self.around.port.counts().services;
        let ring_before = self.around.port.ring_len();
        let read_before = self.arrived.len() - ring_before;
        let places_before = self.around.port.places_held();
        let rest = match action {
            Move::Arrives(index) => {
                self.lands(index);
                Some(self.engine.received(&mut self.around.turn()))
            }
            Move::Lies(index) => {
                self.left.lies -= 1;
                self.lands(index);
                Some(self.owed)
            }
            Move::Returns(index) => {
                self.left.returns -= 1;
                self.returned += 1;
                self.around.net.lent.remove(index);
                if self.stopped {
                    // Stopped data takes nothing back: the unit's place is
                    // the port's, which the machine asks home after the
                    // radio's stop.
                    let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
                    let _home =
                        oer_protocols_ieee80211_contracts_lower_mac::RadioPort::poll_units_home(
                            &mut self.around.port,
                            &mut cx,
                        );
                }
                Some(self.engine.returned(&mut self.around.turn()))
            }
            Move::Frees => {
                self.left.frees -= 1;
                self.around.net.copy_room = self.around.net.copy_room.saturating_add(1);
                Some(self.engine.returned(&mut self.around.turn()))
            }
            Move::Gap => {
                self.left.gaps -= 1;
                // The gap gives the hole up: the reorder lets the first retained run go. What waited for the network
                // is late by then, so a ring that drained is read first, and the hole's frame that lies there still
                // fills it: where a place is free, for those of the late ones come home as the round closes.
                let read = match places_before < P {
                    true => self.ring_numbers(),
                    false => Vec::new(),
                };
                let waiting = u16::try_from(self.waiting()).unwrap_or(u16::MAX);
                if let Some(first) = self
                    .held_units()
                    .into_iter()
                    .chain(read)
                    .filter(|n| n.wrapping_sub(self.start) >= waiting)
                    .min()
                {
                    self.start = first;
                }
                self.around.micros += POLICY.gap.get().as_micros();
                Some(self.engine.due(&mut self.around.turn()))
            }
            Move::Late => {
                // The clock moves to the head's bound, by the world's record.
                let bound = self
                    .waits
                    .iter()
                    .map(|(_, since)| since + LATE.as_micros())
                    .min()
                    .unwrap_or(0);
                if bound > self.around.micros + 1 {
                    self.around.micros = bound - 1;
                }
                Some(self.engine.due(&mut self.around.turn()))
            }
            Move::Hold => {
                self.left.holds -= 1;
                self.link = Link::Held;
                let around = &mut self.around;
                let mut rest = Rest::Event;
                linked(&mut *self.engine, |peer| {
                    rest = peer.hold(&mut around.turn())
                });
                Some(rest)
            }
            Move::Release => {
                self.link = Link::Carrying;
                let around = &mut self.around;
                let mut rest = Rest::Event;
                linked(&mut *self.engine, |peer| {
                    rest = peer.release(&mut around.turn())
                });
                Some(rest)
            }
            Move::Stop => {
                self.left.stops -= 1;
                self.stopped = true;
                let _ = stop_data!(self.engine, &mut self.around.turn());
                None
            }
            Move::Round => Some(self.engine.received(&mut self.around.turn())),
        };
        self.owed = rest.unwrap_or(Rest::Event);
        self.read(action);
        // With nothing held and nothing lent, a frame the world still
        // expects has its place in the reorder, however many units went and
        // came back, and whatever a stranger sent.
        if let Move::Arrives(index) = action
            && self.agreement.agreed()
            && empty_before
            && !self.stopped
            && matches!(self.kinds()[index].0, Kind::Data | Kind::Amsdu)
            && self.kinds()[index].1 >= self.start
            && self.refusals().reorder != reorder_before
        {
            self.problems
                .push("a frame of the window was refused with nothing held or lent");
        }
        if self.agreement.agreed() {
            // The window begins behind a joined unit in the round that takes it out of the ring, whatever became of
            // it: the numbers before it that nobody has pass undelivered.
            let read = self.arrived.len() - self.around.port.ring_len();
            let taken: Vec<(Kind, u16)> = self.arrived[read_before..read]
                .iter()
                .map(|index| self.kinds()[*index])
                .collect();
            let mut has = held_before.clone();
            let mut moves = 0;
            for (kind, number) in taken {
                if kind == Kind::Joined && !self.stopped {
                    let holes: Vec<u16> = (self.start..number)
                        .filter(|n| !has.contains(n) && !self.skipped.contains(n))
                        .collect();
                    moves += u16::from(!holes.is_empty());
                    if number >= self.start {
                        self.skipped.extend(holes);
                        self.skipped.push(number);
                    }
                }
                has.push(number);
            }
            if action != Move::Stop && self.agreement == Agreement::JoinedTid0 {
                let moved = self.windows_moved() - moved_before;
                if moved != moves {
                    self.problems
                        .push("P16 a window moved for a joined unit without a hole, or did not");
                }
                if moved != 0 {
                    self.reached.push(Fact::TheWindowMovedForOne);
                }
            }
            self.advance_start(&held_before, waiting_before, delivered_before);
            // The oldest hole waits no more where every place is lent or kept behind it. What was behind it
            // waits for the network from here on, and the hole's numbers pass undelivered.
            if !self.stopped && self.retained() > 0 {
                let held = self.held_units();
                if self.around.port.places_held() >= P && self.waiting() == 0 {
                    let hole = self.start.wrapping_add(self.span());
                    let behind = held.iter().copied().filter(|n| *n > hole).min();
                    self.skipped.extend(hole..behind.unwrap_or(hole));
                    self.reached.push(Fact::TheHoleGaveWay);
                }
            }
        }
        drop((waited, services));
        self.reach(
            action,
            refused_before,
            &waits_before,
            retained_before,
            delivered_before,
            ring_before,
        );
        let drained = self.drains;
        // P5: a round that finds a free place services the ring: a unit
        // the ring held at the step's start, or the one that landed, left
        // it. Not while it drains.
        let landed = usize::from(matches!(action, Move::Arrives(_)));
        let ring_in = ring_before + landed;
        if !self.stopped
            && !matches!(action, Move::Stop | Move::Lies(_))
            && ring_in > 0
            && places_before < P
            && !drained
            && self.around.port.ring_len() >= ring_in
        {
            self.problems
                .push("P5 a round found a free place and did not service the ring");
        }
        self.record_waits();
        // The world's own word of a ring that drains: from the round that left no place free and one that
        // waits, to the one behind which none of those waits that did.
        let same = |(id, _): &(u8, u64)| waits_before.iter().any(|(waited, _)| waited == id);
        let waits_yet = self.waits.iter().any(same);
        if drained && waits_yet && !self.stopped && self.around.port.ring_len() < ring_in {
            self.problems
                .push("P20 a unit came out of a ring that drains");
        }
        let ran_out = self.around.port.places_held() >= P && !self.waits.is_empty();
        self.drains = !self.stopped && (ran_out || drained && waits_yet);
        if self.drains != (self.engine.reading() == Reading::Drains) {
            self.problems
                .push("P20 the ring is left or read against the rule");
        }
        self.reached
            .extend(self.drains.then_some(Fact::TheRingWasLeft));
        // P9: data that arrives while the link is held is refused, never
        // kept for the reorder.
        if link_before == Link::Held
            && self.link == Link::Held
            && matches!(action, Move::Arrives(index) if matches!(self.kinds()[index].0, Kind::Data | Kind::Amsdu))
            && self.retained() > retained_before
        {
            self.problems
                .push("P9 data of a held link was kept for the reorder");
        }
        // What lay in the ring as the data stopped is of no interface any more, and is counted as
        // any such frame.
        let mut may_refuse = engine_refused_before;
        may_refuse.foreign += u16::try_from(ring_before).unwrap_or(u16::MAX);
        self.check(
            action,
            refused_before,
            &waits_before,
            link_before,
            may_refuse,
        );
    }

    /// What this step reached.
    fn reach(
        &mut self,
        action: Move,
        before: RxRefusals,
        waits_before: &[(u8, u64)],
        retained_before: usize,
        delivered_before: usize,
        ring_before: usize,
    ) {
        let now = self.refusals();
        let kind = |id: u8| self.kinds()[self.arrived[usize::from(id) - 1]].0;
        let went = &self.delivered[delivered_before..];
        let released = self.retained() < retained_before;
        // A frame of the access point went whose arrival came after one of `of`.
        let past = |of: Kind| {
            went.iter()
                .any(|id| kind(*id) == Kind::Data && (1..*id).any(|earlier| kind(earlier) == of))
        };
        let (returns, arrives, stops) = (
            matches!(action, Move::Returns(_)),
            matches!(action, Move::Arrives(_)),
            action == Move::Stop,
        );
        let facts = [
            (Fact::LentCameBack, returns && !self.stopped),
            (Fact::CameBackAfterTheStop, returns && self.stopped),
            (
                Fact::WaitedAndWent,
                went.iter()
                    .any(|id| waits_before.iter().any(|(waited, _)| waited == id)),
            ),
            (Fact::RefusedLate, now.late > before.late),
            (
                Fact::WentInParts,
                went.iter()
                    .any(|id| self.delivered[..delivered_before].contains(id)),
            ),
            (Fact::RefusedByTheHold, now.link_held > before.link_held),
            (Fact::StoppedOverAWait, stops && !waits_before.is_empty()),
            (Fact::StoppedOverTheReorder, stops && retained_before > 0),
            (Fact::ReleasedByTheGap, action == Move::Gap && released),
            (Fact::ReleasedByItsFrame, arrives && released),
            (Fact::WentPastARecordedOne, past(Kind::Recorded)),
            (Fact::WentPastAStranger, past(Kind::Stranger)),
            (Fact::RetryRefused, now.duplicate > before.duplicate),
            (
                Fact::LayAndWasTaken,
                action == Move::Round && ring_before > self.around.port.ring_len(),
            ),
        ];
        let reached = facts.into_iter().filter(|(_, is)| *is);
        self.reached.extend(reached.map(|(fact, _)| fact));
    }

    /// The world's record of the waiting units: one that began to wait in
    /// this step takes the step's micros; one that left is dropped.
    fn record_waits(&mut self) {
        let now = self.around.micros;
        let ids: Vec<u8> = self
            .waiting_run()
            .iter()
            .filter_map(|place| self.around.port.place_bytes(*place)?.last().copied())
            .collect();
        self.waits.retain(|(id, _)| ids.contains(id));
        for id in ids {
            if !self.waits.iter().any(|(seen, _)| *seen == id) {
                self.waits.push((id, now));
            }
        }
    }

    /// The kind of the unit `id`.
    fn kind(&self, id: u8) -> Option<Kind> {
        let index = self.arrived.get(usize::from(id).checked_sub(1)?)?;
        Some(self.kinds()[*index].0)
    }

    /// Its MSDUs.
    fn msdus(&self, id: u8) -> usize {
        match self.kind(id) {
            Some(Kind::Amsdu | Kind::Joined) => 2,
            _ => 1,
        }
    }

    /// Those of them that were copied for the network.
    fn copied(&self, id: u8) -> usize {
        let got = self.around.net.received.iter();
        got.filter(|got| matches!(got, Got::Copied(frame) if frame.last() == Some(&id)))
            .count()
    }

    fn refusals(&mut self) -> RxRefusals {
        match self.engine.interface() {
            Some(flowing) => flowing.refusals(),
            None => RxRefusals::default(),
        }
    }

    fn windows_moved(&mut self) -> u16 {
        match self.engine.interface() {
            Some(flowing) => flowing.windows_moved(),
            None => 0,
        }
    }

    /// The number the reorder lets go next, by the world's arithmetic: past
    /// each number delivered, and past each that waited and left without
    /// being delivered (refused for pressure).
    fn advance_start(&mut self, held_before: &[u16], waiting_before: u16, delivered_before: usize) {
        let numbers: Vec<u16> = self.delivered[delivered_before..]
            .iter()
            .filter_map(|id| self.arrived.get(usize::from(*id).checked_sub(1)?))
            .map(|index| self.kinds()[*index].1)
            .collect();
        let held_now = self.held_units();
        // One of which the network has a part is in its place yet, and in its line.
        let numbers: Vec<u16> = numbers
            .into_iter()
            .filter(|number| !held_now.contains(number))
            .collect();
        let start = self.start;
        let left: Vec<u16> = held_before
            .iter()
            .copied()
            .filter(|n| n.wrapping_sub(start) < waiting_before && !held_now.contains(n))
            .collect();
        for number in numbers.into_iter().chain(left) {
            if number >= self.start {
                self.start = number.wrapping_add(1);
            }
        }
        // A number passed undelivered is passed by the world too.
        while self.skipped.contains(&self.start) && !self.held_units().contains(&self.start) {
            self.start = self.start.wrapping_add(1);
        }
        let start = self.start;
        self.skipped
            .retain(|number| number.wrapping_sub(start) < 0x800);
    }

    /// The world's record of what the network and the controller got.
    fn read(&mut self, action: Move) {
        let received = &self.around.net.received[self.received_read..];
        // Nothing is delivered after the stop, its own round included (P13).
        if self.stopped && !received.is_empty() {
            self.problems
                .push("data was delivered after the data stopped");
        }
        for got in received {
            let tag = match got {
                Got::Copied(frame) => frame.last().copied(),
                Got::Lent(place) => self
                    .around
                    .port
                    .place_bytes(*place)
                    .and_then(|bytes| bytes.last().copied()),
            };
            match tag {
                Some(tag) => self.delivered.push(tag),
                None => self.problems.push("a delivery names no unit"),
            }
        }
        self.received_read = self.around.net.received.len();
        if self.stopped && self.around.told.frames.len() > self.frames_read && action != Move::Stop
        {
            self.problems
                .push("a frame was read after the data stopped");
        }
        self.frames_read = self.around.told.frames.len();
    }

    fn check(
        &mut self,
        action: Move,
        before: RxRefusals,
        waits_before: &[(u8, u64)],
        link_before: Link,
        may_refuse: RxRefusals,
    ) {
        let now = self.around.micros;
        let waiting = self.waiting();
        let refused = self.refusals();
        if self.around.net.lent.len() > usize::from(self.left.loans) {
            self.problems.push("the network holds more than its limit");
        }
        // Data leaves in order: under an agreement its sequence numbers,
        // else its arrival.
        let order: Vec<u16> = match self.agreement.agreed() {
            true => self
                .delivered
                .iter()
                .filter_map(|id| self.arrived.get(usize::from(*id).checked_sub(1)?))
                .map(|index| self.kinds()[*index].1)
                .collect(),
            false => self.delivered.iter().map(|id| u16::from(*id)).collect(),
        };
        // An A-MSDU's MSDUs go one after another under one unit's id.
        let mut order = order;
        order.dedup();
        if order.windows(2).any(|pair| pair[0] >= pair[1]) {
            self.problems.push("P3 data left out of its order");
        }
        // P15: of a frame and its retries the network gets one, and nothing
        // a stranger sent.
        if self.retries.iter().enumerate().any(|(at, (retry, of))| {
            self.delivered.contains(retry)
                && (self.delivered.contains(of)
                    || self.retries[..at]
                        .iter()
                        .any(|(other, same)| same == of && self.delivered.contains(other)))
        }) {
            self.problems
                .push("P15 a frame and its retry were both delivered");
        }
        if self.delivered.iter().any(|id| {
            matches!(
                self.kinds()[self.arrived[usize::from(*id) - 1]].0,
                Kind::Recorded | Kind::Stranger
            )
        }) {
            self.problems
                .push("P15 the network got what a stranger sent");
        }
        // Kept in the window it would move it past the frames of the access
        // point still on their way.
        if self.held_units().iter().any(|number| *number >= AHEAD) {
            self.problems
                .push("P15 the reorder keeps what a stranger sent");
        }
        let places = P;
        // P6 (and P10's place): while the data flows a place is free when a round closes, or a unit waits
        // whose time frees one, for the control plane and for the hole's frame.
        if !self.stopped
            && self.around.port.places_held() >= places
            && self.retained() > 0
            && waiting == 0
        {
            self.problems
                .push("P6 a round closed with no place free, a hole, and nothing that waits");
        }
        // P4: every management frame and EAPOL that left the ring while the
        // data flows was read in its round (without an agreement EAPOL is
        // read at once; under one it takes its number first).
        if !self.stopped {
            let staged = self
                .arrived
                .len()
                .saturating_sub(self.around.port.ring_len());
            let controls = self.arrived[..staged]
                .iter()
                .filter(|index| {
                    matches!(
                        (self.kinds()[**index].0, self.agreement),
                        (Kind::Management | Kind::Stranger, _) | (Kind::Eapol, Agreement::None)
                    )
                })
                .count();
            if self.around.told.frames.len() < controls {
                self.problems
                    .push("P4 a management frame or EAPOL left unread while the data flows");
            }
        }
        // P7: each refusal has its reason.
        let late = usize::from(refused.late.saturating_sub(before.late));
        if late > 0 {
            let due = waits_before
                .iter()
                .filter(|(id, since)| {
                    since + LATE.as_micros() <= now && !self.waits.iter().any(|(w, _)| w == id)
                })
                .map(|(id, _)| self.msdus(*id))
                .sum::<usize>();
            if due < late {
                self.problems
                    .push("P7 a unit was refused late before it waited LATE from its own moment");
            }
        }
        if refused.link_held > before.link_held
            && link_before == Link::Carrying
            && self.link == Link::Carrying
        {
            self.problems
                .push("P7 a unit was refused for a hold that was not");
        }
        // A place is asked of nobody but of the joined unit in the last long one.
        if refused.no_place_to_wait > before.no_place_to_wait
            && !waits_before
                .iter()
                .any(|(id, _)| self.kind(*id) == Some(Kind::Joined))
        {
            self.problems
                .push("P7 a unit was refused for a place that nobody asked for");
        }
        // P16: a joined unit waits for its network alone, behind no hole.
        let run = self.waiting_run();
        if self.waiting_places().iter().any(|place| {
            let id = self.around.port.place_bytes(*place).and_then(<[u8]>::last);
            id.is_some_and(|id| self.kind(*id) == Some(Kind::Joined)) && !run.contains(place)
        }) {
            self.problems
                .push("P16 a joined unit is held behind a hole");
        }
        // P8: no unit that waited `late` from its own moment still waits.
        if !self.stopped
            && self
                .waits
                .iter()
                .any(|(_, since)| since + LATE.as_micros() <= now)
        {
            self.problems
                .push("P8 a unit that waited LATE from its own moment still waits");
        }
        // P9: nothing is delivered while the link is held.
        if link_before == Link::Held
            && self.link == Link::Held
            && self.delivered.len() > self.delivered_seen
        {
            self.problems
                .push("P9 data was delivered while the link is held");
        }
        self.delivered_seen = self.delivered.len();
        if self.stopped && self.retained() > 0 {
            self.problems
                .push("P13 the data stopped with the reorder's units held");
        }
        // P12: a retained unit that follows in order is released at once:
        // with nothing waiting for the network and nothing refused, no unit
        // the engine holds carries the next number.
        if self.agreement.agreed()
            && !self.stopped
            && waiting == 0
            && refused.no_place_to_wait == 0
            && refused.late == 0
            && refused.link_held == 0
        {
            let next = order.last().map_or(0, |last| last + 1);
            let held = self.waiting_places();
            let follows = held.iter().any(|place| {
                self.around.port.place_bytes(*place).is_some_and(|bytes| {
                    bytes.len() > 24 && u16::from_le_bytes([bytes[22], bytes[23]]) >> 4 == next
                })
            });
            if follows {
                self.problems
                    .push("P12 a held unit follows in order and was not released");
            }
        }
        // A retry of a frame the reorder holds goes back: no two units the
        // engine holds carry one number.
        if self.agreement.agreed() {
            let mut numbers: Vec<u16> = self
                .waiting_places()
                .iter()
                .filter_map(|place| {
                    let bytes = self.around.port.place_bytes(*place)?;
                    (bytes.len() > 24).then(|| u16::from_le_bytes([bytes[22], bytes[23]]) >> 4)
                })
                .collect();
            let all = numbers.len();
            numbers.sort_unstable();
            numbers.dedup();
            if numbers.len() != all {
                self.problems
                    .push("a retry of a frame already held is held too");
            }
        }
        if waiting > 0 && !self.stopped {
            // P14: the head's bound is its own moment and `late`; a reorder
            // that retains may wake sooner, by its gap.
            let bound = self
                .waits
                .iter()
                .map(|(_, since)| Instant::from_micros(since + LATE.as_micros()))
                .min();
            match (self.engine.deadline(), bound) {
                (Some(at), Some(bound)) if at == bound || (self.retained() > 0 && at < bound) => {}
                (Some(_), _) => {
                    self.problems.push("P14 the head's bound is not its own");
                }
                (None, _) => self
                    .problems
                    .push("P14 a unit waits for the network and no bound is armed"),
            }
            // The first unit that waits: without an agreement the earliest
            // held (its tag is its id), under one the held unit of the
            // number the reorder lets go next. It needs room to copy an MSDU, or to
            // lend it, if it may be lent and no part of it went.
            let lend = usize::from(self.left.loans).saturating_sub(self.around.net.lent.len());
            let start = self.start;
            let agreement = self.agreement;
            let first = self
                .waiting_places()
                .iter()
                .filter_map(|place| {
                    let bytes = self.around.port.place_bytes(*place)?;
                    let number =
                        (bytes.len() > 24).then(|| u16::from_le_bytes([bytes[22], bytes[23]]) >> 4);
                    let id = bytes.last().copied()?;
                    match agreement.agreed() {
                        true if number != Some(start) => None,
                        _ => Some(id),
                    }
                })
                .min()
                .map(|id| self.kind(id) != Some(Kind::Joined) && self.copied(id) == 0);
            let copies = usize::from(self.around.net.copy_room);
            let room = copies > 0 || (lend > 0 && first != Some(false));
            if room {
                self.problems
                    .push("a unit waits for a network with room to lend or to copy");
            }
        }
        // A unit is in one place: the ring, a place, or gone (copied, read,
        // refused, given back by the network). Of one that is gone each MSDU that the network did not
        // get is refused: by itself if it came as far as the network's line, else the unit once.
        let refused = {
            let r = refused;
            usize::from(r.link_held)
                + usize::from(r.no_place_to_wait)
                + usize::from(r.late)
                + usize::from(r.unverified)
                + usize::from(r.no_key)
                + usize::from(r.earlier_key)
                + usize::from(r.replayed)
                + usize::from(r.duplicate)
                + usize::from(r.own)
                + usize::from(r.aggregated_eapol)
                + usize::from(r.undecapsulable)
                + usize::from(r.reorder)
                + usize::from(r.no_link)
        };
        let held: Vec<u8> = self
            .waiting_places()
            .iter()
            .filter_map(|place| self.around.port.place_bytes(*place)?.last().copied())
            .collect();
        let staged = self
            .arrived
            .len()
            .saturating_sub(self.around.port.ring_len());
        let (mut units, mut msdus, mut read) = (0, 0, 0);
        for id in (1..=staged as u8).filter(|id| !held.contains(id)) {
            let copied = self.copied(id);
            match self.kind(id) {
                Some(Kind::Eapol | Kind::Stranger | Kind::Management) => read += 1,
                // Lent whole.
                _ if self.delivered.contains(&id) && copied == 0 => {}
                _ if copied > self.msdus(id) => {
                    self.problems.push("P1 the network got an MSDU twice");
                }
                _ => {
                    let missing = self.msdus(id) - copied;
                    units += usize::from(missing > 0);
                    msdus += missing;
                }
            }
        }
        let Some(unread) = usize::checked_sub(read, self.around.told.frames.len()) else {
            self.problems.push("P1 the controller read a frame twice");
            return;
        };
        if !self.stopped && refused < units + unread {
            self.problems.push("P1 a unit is in no place");
        }
        if refused > msdus + unread {
            self.problems.push("P1 a unit is in two places");
        }
        // P13: a stop refuses nothing of what waited, which goes back unread.
        if action == Move::Stop && self.engine.rx_refusals() != may_refuse {
            self.problems
                .push("P13 the stop refused what waited instead of giving it back");
        }
        if self.stopped && action == Move::Stop && waiting > 0 {
            self.problems
                .push("P13 the data stopped with units waiting for the network");
        }
        if self.stopped && waiting > 0 {
            self.problems
                .push("a stopping engine took a unit from the ring");
        }
        // A deadline that stood is dealt with by the round that comes at it: a pump that asks
        // again is not called for the same one for ever.
        if let Some(at) = self.engine.deadline()
            && at <= Instant::from_micros(self.around.micros)
            && matches!(action, Move::Late | Move::Gap)
        {
            self.problems.push("P14 a deadline stands that is over");
        }
        // Work left has a wake: the port's fact, an instant, or the network's
        // return, or the controller's, which has read a unit by the next turn.
        let reads = !self.around.told.up.is_empty();
        let fact = self.receive_fact() && self.engine.reading() == Reading::Reads;
        if self.owed != Rest::Round && !fact && !self.stopped && !reads {
            let work = self.around.port.ring_len() > 0 || waiting > 0;
            let wake = self.engine.deadline().is_some() || !self.around.net.lent.is_empty();
            if work && !wake {
                self.problems
                    .push("P14 work is left and nothing wakes for it");
            }
            // Asked at the step's own instant: a turn moves the clock, and the next unit's bound
            // may be the very next microsecond.
            let before = self.key();
            self.around.micros -= 1;
            let again = self.engine.received(&mut self.around.turn());
            if self.key() != before || again == Rest::Round {
                self.problems.push("P14 work waits for a call nobody makes");
            }
        }
    }

    /// The world's waiting units for the key: each id with the rank of its
    /// moment among the waiting, equal moments equal ranks (the values go,
    /// the order stays).
    fn relative_waits(&self) -> Vec<(u8, usize)> {
        let mut moments: Vec<u64> = self.waits.iter().map(|(_, since)| *since).collect();
        moments.sort_unstable();
        moments.dedup();
        self.waits
            .iter()
            .map(|(id, since)| (*id, moments.iter().position(|at| at == since).unwrap_or(0)))
            .collect()
    }

    fn key(&mut self) -> String {
        std::format!(
            "{:?}|{:?}|{:?}|{}|{}|{:?}|{:?}|{}|{}|{}|{}",
            (
                self.left.units,
                self.left.returns,
                self.left.stops,
                self.left.frees,
                self.left.gaps,
                self.engine.rx_held(),
            ),
            self.arrived,
            self.delivered,
            self.returned,
            self.stopped,
            (
                self.link,
                self.left.holds,
                self.relative_waits(),
                &self.skipped,
                self.drains,
            ),
            self.owed,
            self.around.net.copy_room,
            self.around.net.lent.len(),
            self.engine.key(),
            self.around.port.state_key(),
        )
    }
}

struct Visit {
    reached: Vec<Fact>,
    problems: Vec<&'static str>,
    moves: Vec<Move>,
    key: String,
}

fn replay<const P: usize, const W: usize>(
    path: &[Move],
    bounds: Bounds,
    agreement: Agreement,
) -> Visit {
    crate::model::running_on::<StationModel, P, _>(|run| {
        let mut slot = Ground::new();
        let mut world = World::<P, W>::new(run, &mut slot, bounds, agreement);
        for (index, action) in path.iter().enumerate() {
            if index + 1 == path.len() {
                world.problems.clear();
            }
            world.apply(*action);
        }
        Visit {
            reached: core::mem::take(&mut world.reached),
            problems: core::mem::take(&mut world.problems),
            moves: world.moves(),
            key: world.key(),
        }
    })
}

/// What a search found.
pub(super) struct Found {
    pub nodes: usize,
    pub ways: usize,
    pub depth: usize,
    reached: Vec<Fact>,
    pub problems: Vec<(&'static str, String)>,
}

pub(super) fn search<const P: usize, const W: usize>(
    bounds: Bounds,
    agreement: Agreement,
    reach: Reach,
    ceiling: usize,
) -> Found {
    let mut found = Found {
        nodes: 0,
        ways: 0,
        depth: 0,
        reached: Vec::new(),
        problems: Vec::new(),
    };
    let mut seen = super::search_both::Seen::default();
    let mut ahead = std::collections::VecDeque::from([Vec::new()]);
    while let Some(path) = ahead.pop_front() {
        let visit = replay::<P, W>(&path, bounds, agreement);
        found.ways += 1;
        found.depth = found.depth.max(path.len());
        for fact in visit.reached {
            if !found.reached.contains(&fact) {
                found.reached.push(fact);
            }
        }
        for problem in visit.problems {
            if !found.problems.iter().any(|(seen, _)| *seen == problem) {
                found.problems.push((problem, std::format!("{path:?}")));
            }
        }
        if !seen.insert(&visit.key) {
            continue;
        }
        found.nodes += 1;
        // A ceiling against an explosion, not a pinned figure.
        if found.nodes > ceiling {
            found.problems.push((
                "the search passed its ceiling of nodes",
                std::format!("{} nodes over a ceiling of {ceiling}", found.nodes),
            ));
            break;
        }
        if path.len() >= DEPTH || !reach.goes_on(path.len()) {
            continue;
        }
        for action in visit.moves {
            let mut child = path.clone();
            child.push(action);
            ahead.push_back(child);
        }
    }
    found
}

/// Search, and hold that nothing was wrong and that each fact of `must` was reached.
fn run<const P: usize, const W: usize>(
    bounds: Bounds,
    agreement: Agreement,
    reach: Reach,
    ceiling: usize,
    must: &[Fact],
) {
    let found = search::<P, W>(bounds, agreement, reach, ceiling);
    std::println!(
        "receive search, {P} places, window {W}, {bounds:?} {agreement:?}, {reach:?}: {} states, {} ways, depth {}",
        found.nodes,
        found.ways,
        found.depth,
    );
    for (problem, path) in &found.problems {
        std::println!("PROBLEM {problem}\n    by {path}");
    }
    std::println!("    reached {:?}", found.reached);
    assert!(found.problems.is_empty());
    let missing: Vec<&Fact> = must
        .iter()
        .filter(|fact| !found.reached.contains(fact))
        .collect();
    assert!(missing.is_empty(), "the search did not reach {missing:?}");
}

/// The search takes the model's numbers
/// (`design/engine-model-rx.py`): four staging places, a loan of one, a
/// window of three, so that the last free place lies three units deep.
const SMALL_PLACES: usize = 4;
const SMALL_WINDOW: usize = 3;

/// Each bound's ceiling of nodes: about three times what the largest under it
/// takes today (14 220, and 26 429 under an agreement), a ceiling against an
/// explosion, never a pinned figure. The pressure rule's own orders are
/// searched by its core (`receive::pressure`); these are the round's.
const SMALL_CEILING: usize = 45_000;
const SMALL_AGREED_CEILING: usize = 80_000;
/// Of joined units, 50 723 states and a tenth. They were 15 094 until such a unit is lent and goes to the network in
/// parts, for which the search has one more room that the network makes (`frees`).
const JOINED_CEILING: usize = 56_000;

/// The small port at its ordinary bounds, without an agreement.
fn of_the_receive_sections_keeps_its_properties_as_far_as(reach: Reach) {
    run::<SMALL_PLACES, SMALL_WINDOW>(
        Bounds {
            units: 4,
            lies: 0,
            returns: 2,
            stops: 1,
            frees: 1,
            gaps: 0,
            holds: 1,
            loans: 1,
        },
        Agreement::None,
        reach,
        SMALL_CEILING,
        &[
            Fact::LentCameBack,
            Fact::CameBackAfterTheStop,
            Fact::WaitedAndWent,
            Fact::RefusedLate,
            Fact::StoppedOverAWait,
            Fact::RefusedByTheHold,
        ],
    );
}

/// The short run has every order of the first 5 moves.
#[test]
fn every_order_of_the_receive_sections_keeps_its_properties() {
    of_the_receive_sections_keeps_its_properties_as_far_as(Reach::Moves(5));
}

#[test]
#[ignore = "the full run"]
fn every_order_of_the_receive_sections_whole() {
    of_the_receive_sections_keeps_its_properties_as_far_as(Reach::Whole);
}

/// The same where two of the frames land with no round behind them: they lie in the ring as the
/// step ends, the port's receive fact stands, and the round that it asks for, or another
/// section's, takes them.
fn with_frames_left_in_the_ring_keeps_its_properties_as_far_as(reach: Reach) {
    run::<SMALL_PLACES, SMALL_WINDOW>(
        Bounds {
            units: 4,
            lies: 2,
            returns: 1,
            stops: 1,
            frees: 1,
            gaps: 0,
            holds: 1,
            loans: 1,
        },
        Agreement::None,
        reach,
        SMALL_CEILING,
        &[
            Fact::LentCameBack,
            Fact::WaitedAndWent,
            Fact::RefusedLate,
            Fact::StoppedOverAWait,
            Fact::RefusedByTheHold,
            Fact::LayAndWasTaken,
        ],
    );
}

/// The short run has every order of the first 6 moves.
#[test]
fn every_order_with_frames_left_in_the_ring_keeps_its_properties() {
    with_frames_left_in_the_ring_keeps_its_properties_as_far_as(Reach::Moves(6));
}

#[test]
#[ignore = "the full run"]
fn every_order_with_frames_left_in_the_ring_whole() {
    with_frames_left_in_the_ring_keeps_its_properties_as_far_as(Reach::Whole);
}

/// The same under a receive agreement: the reorder's order, its gap, the
/// place it keeps free, a hold.
fn under_a_receive_agreement(units: usize, reach: Reach) {
    run::<SMALL_PLACES, SMALL_WINDOW>(
        Bounds {
            units,
            lies: 0,
            returns: 2,
            stops: 1,
            frees: 1,
            gaps: 1,
            holds: 1,
            loans: 1,
        },
        Agreement::Tid0,
        reach,
        SMALL_AGREED_CEILING,
        &[
            Fact::LentCameBack,
            Fact::CameBackAfterTheStop,
            Fact::WaitedAndWent,
            Fact::RefusedLate,
            Fact::StoppedOverAWait,
            Fact::RefusedByTheHold,
            Fact::ReleasedByTheGap,
            Fact::ReleasedByItsFrame,
            Fact::StoppedOverTheReorder,
        ],
    );
}

/// The short run has every order of the first 6 moves.
#[test]
fn every_order_under_a_receive_agreement_keeps_its_properties() {
    under_a_receive_agreement(3, Reach::Moves(6));
}

#[test]
#[ignore = "the wide bounds: run by name"]
fn every_order_under_a_receive_agreement_at_the_wide_bounds() {
    under_a_receive_agreement(4, Reach::Whole);
}

/// The same on a protected link, where a stranger sends a recorded frame
/// and an unprotected EAPOL frame, each far ahead of the window: neither
/// reaches the network, and no frame of the access point is lost by them.
fn with_a_strangers_frames_keeps_its_properties_as_far_as(reach: Reach) {
    run::<SMALL_PLACES, SMALL_WINDOW>(
        Bounds {
            units: 5,
            lies: 0,
            returns: 2,
            stops: 1,
            frees: 1,
            gaps: 0,
            holds: 0,
            loans: 1,
        },
        Agreement::Protected,
        reach,
        SMALL_CEILING,
        &[
            Fact::LentCameBack,
            Fact::CameBackAfterTheStop,
            Fact::WaitedAndWent,
            Fact::RefusedLate,
            Fact::StoppedOverAWait,
            Fact::ReleasedByItsFrame,
            Fact::StoppedOverTheReorder,
            Fact::WentPastARecordedOne,
            Fact::WentPastAStranger,
        ],
    );
}

/// The short run has every order of the first 6 moves.
#[test]
fn every_order_with_a_strangers_frames_keeps_its_properties() {
    with_a_strangers_frames_keeps_its_properties_as_far_as(Reach::Moves(6));
}

#[test]
#[ignore = "the full run"]
fn every_order_with_a_strangers_frames_whole() {
    with_a_strangers_frames_keeps_its_properties_as_far_as(Reach::Whole);
}

/// The same on an open link without an agreement, whose access point sends
/// its frames again: of a frame and its retries the network gets one.
fn with_retries_keeps_its_properties_as_far_as(reach: Reach) {
    run::<SMALL_PLACES, SMALL_WINDOW>(
        Bounds {
            units: 5,
            lies: 0,
            returns: 2,
            stops: 1,
            frees: 1,
            gaps: 0,
            holds: 1,
            loans: 1,
        },
        Agreement::Retried,
        reach,
        SMALL_CEILING,
        &[
            Fact::LentCameBack,
            Fact::CameBackAfterTheStop,
            Fact::WaitedAndWent,
            Fact::RefusedLate,
            Fact::StoppedOverAWait,
            Fact::RefusedByTheHold,
            Fact::RetryRefused,
        ],
    );
}

/// The short run has every order of the first 7 moves.
#[test]
fn every_order_with_retries_keeps_its_properties() {
    with_retries_keeps_its_properties_as_far_as(Reach::Moves(7));
}

#[test]
#[ignore = "the full run"]
fn every_order_with_retries_whole() {
    with_retries_keeps_its_properties_as_far_as(Reach::Whole);
}

/// Data takes every place: the last one is the control plane's, so a unit in it is
/// refused while others wait, and a management frame passes.
/// The short run has it whole.
#[test]
fn every_order_with_every_place_taken_keeps_its_properties() {
    run::<SMALL_PLACES, SMALL_WINDOW>(
        Bounds {
            units: 5,
            lies: 0,
            returns: 1,
            stops: 1,
            frees: 1,
            gaps: 0,
            holds: 0,
            loans: 1,
        },
        Agreement::Crowded,
        Reach::Whole,
        SMALL_CEILING,
        &[
            Fact::LentCameBack,
            Fact::CameBackAfterTheStop,
            Fact::WaitedAndWent,
            Fact::RefusedLate,
            Fact::StoppedOverAWait,
        ],
    );
}

/// The same under an agreement with a hole.
fn with_every_place_taken_behind_a_hole_keeps_its_properties_as_far_as(reach: Reach) {
    run::<SMALL_PLACES, SMALL_WINDOW>(
        Bounds {
            units: 5,
            lies: 0,
            returns: 1,
            stops: 1,
            frees: 1,
            gaps: 1,
            holds: 0,
            loans: 1,
        },
        Agreement::CrowdedTid0,
        reach,
        SMALL_CEILING,
        &[
            Fact::LentCameBack,
            Fact::CameBackAfterTheStop,
            Fact::WaitedAndWent,
            Fact::RefusedLate,
            Fact::StoppedOverAWait,
            Fact::TheHoleGaveWay,
            Fact::ReleasedByTheGap,
        ],
    );
}

/// The short run has every order of the first 6 moves.
#[test]
fn every_order_with_every_place_taken_behind_a_hole_keeps_its_properties() {
    with_every_place_taken_behind_a_hole_keeps_its_properties_as_far_as(Reach::Moves(6));
}

#[test]
#[ignore = "the full run"]
fn every_order_with_every_place_taken_behind_a_hole_whole() {
    with_every_place_taken_behind_a_hole_keeps_its_properties_as_far_as(Reach::Whole);
}

/// Units that the port joined in the last of its few long places: none waits there behind a hole, and each
/// goes to a network that takes an MSDU at a time.
fn with_joined_units_keeps_its_properties_as_far_as(reach: Reach) {
    run::<SMALL_PLACES, SMALL_WINDOW>(
        Bounds {
            units: 5,
            lies: 0,
            returns: 1,
            stops: 1,
            frees: 2,
            gaps: 1,
            holds: 0,
            loans: 1,
        },
        Agreement::JoinedTid0,
        reach,
        JOINED_CEILING,
        &[
            Fact::LentCameBack,
            Fact::WaitedAndWent,
            Fact::RefusedLate,
            Fact::StoppedOverAWait,
            Fact::ReleasedByItsFrame,
            Fact::ReleasedByTheGap,
            Fact::WentInParts,
            Fact::TheWindowMovedForOne,
        ],
    );
}

/// The short run has every order of the first 6 moves.
#[test]
fn every_order_with_joined_units_keeps_its_properties() {
    with_joined_units_keeps_its_properties_as_far_as(Reach::Moves(6));
}

#[test]
#[ignore = "the full run"]
fn every_order_with_joined_units_whole() {
    with_joined_units_keeps_its_properties_as_far_as(Reach::Whole);
}

/// A hole's frame lies in the ring while that drains. Once it is read the hole is filled, and the frame waits for the
/// network from there on, with the one behind it: both go late together, neither before its time.
#[test]
fn a_holes_frame_that_lay_in_the_ring_waits_its_own_time() {
    let mut path = [0, 1, 3, 4, 2].map(Move::Arrives).to_vec();
    path.extend([Move::Gap, Move::Late]);
    let bounds = Bounds {
        units: 5,
        lies: 0,
        returns: 1,
        stops: 1,
        frees: 1,
        gaps: 1,
        holds: 0,
        loans: 1,
    };
    let visit = replay::<SMALL_PLACES, SMALL_WINDOW>(&path, bounds, Agreement::CrowdedTid0);
    assert!(visit.problems.is_empty(), "{:?}", visit.problems);
    assert!(visit.reached.contains(&Fact::RefusedLate));
}
