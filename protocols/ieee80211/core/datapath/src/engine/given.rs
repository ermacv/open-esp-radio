//! What the controllers of both roles do with one of their peers: a frame of theirs is laid, and an
//! agreement is asked for and ends.

use oer_portable_time_values::Instant;
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee80211_contracts_lower_mac::{
    LayingBlock, ManagementTxPlan, ReceivePort, Seal, Single, TxContender,
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::Agreed;
use oer_protocols_ieee80211_core_upper_mac::rate_control::RateControl;
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::ccmp::{CCMP_HEADER_LEN, CCMP_MIC_LEN, CcmpKeyId};
use oer_protocols_ieee80211_wire::data::PeerQos;
use oer_protocols_ieee80211_wire::frame::{FrameProtection, set_more_data};
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;

use super::keys::KeyIs;
use super::part::{Data, Part, SaysHow, empty};
use super::station::{FrameClass, GivenFrame, SEQUENCE_CONTROL, Then, Unsent};
use super::{
    BufferedTraffic, DataEvent, EnginePort, EventSink, FrameGoes, LiesFor, Query, Question, Sleep,
};
use crate::names::PeerOf;
use crate::numbers::{Drawn, Hold};
use crate::own::{
    Commanding, Fate, GIVEN_FRAMES, GivenLines, LINES, Lane, Manner, OwnKind, PeerAt,
};
use crate::plane::{FCS_LEN, TxWindow};
use crate::queues::OwnList;
use crate::record::{Frame, LinkSerial, PacketNumberOf, Tries, What};

impl<
    'r,
    'id: 'r,
    P,
    I: Commanding,
    Pace: RateControl,
    const COUNT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> Part<'r, 'id, P, I, Pace, COUNT, GROUPS, AGREEMENTS, STAGING, WINDOW>
where
    P: ReceivePort<'id>,
{
    /// Lay `frame`, the controller's of the line `at`: [`Self::lay`].
    ///
    /// # Errors
    ///
    /// Why it does not go, with its block and what was to follow it: `data`, the engine's, does not
    /// flow, among others.
    pub(super) fn lay_given<const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        frame: GivenFrame<P::Block>,
        (at, peer): (Index<GIVEN_FRAMES>, Option<PeerOf<I, COUNT>>),
        (data, now): (Data, Instant),
    ) -> Result<Then, (Unsent, P::Block, Then)>
    where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        let GivenFrame {
            block,
            length,
            order,
            before: _,
            then,
        } = frame;
        if data != Data::Flowing {
            return Err((Unsent::Stopped, block, then));
        }
        let goes = Goes {
            class: match order.goes {
                FrameGoes::Home => Class::Given(order.class),
                FrameGoes::On(_) => Class::Elsewhere(order.class, at),
            },
            sealed: order.sealed,
            plan: order.plan,
            until: order.until,
            on: LiesFor::Order(order.goes),
            // Who polled for the first of two farewells stays awake for the second.
            more: if then.is_followed() && peer.is_some_and(|peer| self.sleep(peer) != Sleep::Awake)
            {
                BufferedTraffic::Buffered
            } else {
                BufferedTraffic::Clear
            },
        };
        match self.lay(port, (block, length), goes, (at.widen(), peer), now) {
            Ok(()) => Ok(then),
            Err((why, block)) => Err((why, block, then)),
        }
    }

    /// Lay the frame of `length` in `block`, of the line `at`, at the tail of its list, numbered, and
    /// sealed when it is to be: to `peer`, or to somebody who has no link.
    ///
    /// # Errors
    ///
    /// Why it does not go, with its block. No number was drawn but the packet number that a key
    /// without one more refused.
    pub(super) fn lay<const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        (block, length): (P::Block, Length<{ u16::MAX as usize }>),
        goes: Goes,
        (at, peer): (Index<LINES>, Option<PeerOf<I, COUNT>>),
        now: Instant,
    ) -> Result<(), (Unsent, P::Block)>
    where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        let Goes {
            class,
            sealed,
            plan,
            until,
            on,
            more,
        } = goes;
        if until <= now || self.radio.is_over(on) {
            return Err((Unsent::Over, block));
        }
        let to = peer.and_then(|peer| Some((peer, self.plane.link_of(peer)?.ends.peer_qos())));
        let Some(lane) = class.lane(to.map(|(peer, qos)| (Self::place_of(peer), qos))) else {
            return Err((Unsent::NoLink, block));
        };
        // A frame that is not sealed has the place of a key that nothing of it asks.
        let place = peer.unwrap_or(PeerOf::of_index(Index::residue(0)));
        let key = self.keys.change(place.index());
        let place = key.at();
        let numbered = peer.and_then(|peer| self.plane.numbered(peer));
        let (link, sequence, drawn) = match (numbered, sealed, lane) {
            (Some((linked, own)), sealed, lane) => {
                let drawn = match sealed {
                    FrameProtection::Unprotected => None,
                    FrameProtection::Protected => {
                        let drawn = key
                            .transmit()
                            .and_then(|key| key.draw(CcmpKeyId::PAIRWISE).ok());
                        if drawn.is_none() {
                            return Err((Unsent::NoKey, block));
                        }
                        drawn
                    }
                };
                let sequence = match lane {
                    Lane::Own(_) => own.take(),
                    Lane::Tid(_, tid) => linked.numbers.counter(tid, own).take(),
                };
                (linked.serial(), sequence, drawn)
            }
            (None, FrameProtection::Unprotected, Lane::Own(_)) => {
                (LinkSerial::BEFORE_ANY, self.plane.number(), None)
            }
            (None, _, _) => return Err((Unsent::NoLink, block)),
        };
        let mic = if drawn.is_some() { CCMP_MIC_LEN } else { 0 };
        let psdu = length.get().saturating_add(mic).saturating_add(FCS_LEN);
        let id = self.names.next(OwnKind::Given);
        let laying = LayingBlock {
            seal: match drawn {
                Some(_) => Seal::Ccmp128,
                None => Seal::Open,
            },
            record: Frame {
                sequence,
                link,
                key: place,
                number: PacketNumberOf::drawn(drawn),
                psdu: PsduOctets::new(
                    Length::<{ u16::MAX as usize }>::clamped(psdu)
                        .to_u16()
                        .into(),
                ),
                admitted: now,
                what: What::Own(id, Tries::NONE),
            },
        };
        let Ok(()) = port.lay_block::<I, core::convert::Infallible>(
            Self::list::<PEERS>(lane),
            block,
            // As the block's own octets, a buffer's at most.
            Length::clamped(length.get()),
            |mpdu| {
                number(mpdu, class.header(), sequence, drawn);
                if more == BufferedTraffic::Buffered
                    && let Some(field) = mpdu.first_chunk_mut::<2>()
                {
                    set_more_data(field, more);
                }
                Ok(laying)
            },
        );
        let manner = Manner {
            plan: class.answered(plan),
            until: Some(until),
            goes: on,
        };
        self.names.laid(id);
        self.given.at_mut(at).laid(id, lane, link, manner);
        Ok(())
    }

    /// Whether `peer` has no link, and none of a link's keys is installed or being written.
    pub(super) fn unlinked(&self, peer: PeerOf<I, COUNT>) -> bool {
        self.plane.linked(peer).is_none() && self.keys.place(peer.index()).is() == KeyIs::Empty
    }

    /// Whether the pairwise key of `peer` is being written, or removed.
    pub(super) fn writes(&self, peer: PeerOf<I, COUNT>) -> bool {
        self.keys.place(peer.index()).is() == KeyIs::Writing
    }

    /// The controller has `question` for `peer`. Without a link there is nobody to ask, and no agreement is
    /// asked of a peer that numbers no TID by itself.
    pub(super) fn asks(&mut self, peer: PeerOf<I, COUNT>, question: Question, how: SaysHow) {
        let qos = self.plane.link_of(peer).map(|link| link.ends.peer_qos());
        let next = match (question, qos) {
            (Question::Agreement(_), Some(PeerQos::NonQos)) => Query::Ended(Fate::Unsent),
            (Question::Agreement(_) | Question::Association(_) | Question::Ends(_), _) => {
                Query::Waits(question, how)
            }
        };
        self.query_is(peer, next);
    }

    /// The negotiation of `tid` with `peer` ended as `agreed` says, or its agreement: the TID rests
    /// no more.
    pub(super) fn agreed<
        E: EventSink<DataEvent>,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &mut self,
        port: &mut P,
        events: &mut E,
        (peer, tid): (PeerOf<I, COUNT>, WmmUserPriority),
        (agreed, now): (Agreed, Instant),
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        let queue = peer.queue(tid).id::<PEERS>();
        let Some(linked) = self.plane.linked_mut(peer) else {
            return;
        };
        let hold = linked.numbers.hold();
        if hold.tid() == Some(tid) {
            linked.numbers.unhold();
        }
        match (agreed, hold) {
            // The window begins where the request said.
            (Agreed::Window(size, idle), Hold::Named(named, first)) if named == tid => {
                let window = TxWindow::new(first, size);
                linked.agreement(tid, window, port);
                linked.idles(tid, idle, now);
                if empty(port, queue) {
                    linked.begins(tid);
                }
            }
            (Agreed::Window(..) | Agreed::Nothing, _) => {
                linked.agreement_ended(queue, port, events);
            }
        }
        // The request has not been written: nobody hears it.
        let query = &mut linked.kept.query;
        if matches!(*query, Query::Waits(Question::Agreement(ask), _) if ask.tid == tid) {
            *query = Query::Ended(Fate::Unsent);
        }
    }
}

/// What a frame of a line is.
#[derive(Clone, Copy)]
pub(super) enum Class {
    /// A controller's.
    Given(FrameClass),
    /// The same of this line, for a channel that its order names.
    Elsewhere(FrameClass, Index<GIVEN_FRAMES>),
    /// An access point's beacon.
    Beacon,
    /// Its Probe Response.
    Answer,
}

impl Class {
    /// Where it lies in the port ([`FrameClass::lane`]).
    const fn lane(self, link: Option<(PeerAt, PeerQos)>) -> Option<Lane> {
        match self {
            Self::Given(class) => class.lane(link),
            Self::Elsewhere(class, at) => match class.lane(link) {
                Some(Lane::Own(_)) => Some(Lane::Own(OwnList::Elsewhere(at))),
                among_data => among_data,
            },
            Self::Beacon => Some(Lane::Own(OwnList::Home(TxContender::Beacon))),
            Self::Answer => FrameClass::Management.lane(link),
        }
    }

    /// `plan` by what answers the frame.
    const fn answered(self, plan: ManagementTxPlan) -> Single<ManagementTxPlan, ManagementTxPlan> {
        match self {
            Self::Given(class) | Self::Elsewhere(class, _) => class.answered(plan),
            Self::Beacon => Single::Unanswered(plan),
            Self::Answer => FrameClass::Management.answered(plan),
        }
    }

    /// The octets of its MAC header.
    const fn header(self) -> usize {
        match self {
            Self::Given(class) | Self::Elsewhere(class, _) => class.header(),
            Self::Beacon | Self::Answer => FrameClass::Management.header(),
        }
    }
}

/// How a frame of a line is to go ([`FrameOrder`](super::station::FrameOrder)).
#[derive(Clone, Copy)]
pub(super) struct Goes {
    pub(super) class: Class,
    pub(super) sealed: FrameProtection,
    pub(super) plan: ManagementTxPlan,
    pub(super) until: Instant,
    pub(super) on: LiesFor,
    /// Whether it says that another follows.
    pub(super) more: BufferedTraffic,
}

/// Write the numbers of the MPDU `mpdu`, whose MAC header is `header` octets: its Sequence Number,
/// and behind the header the CCMP header of what was `drawn` for it.
fn number(mpdu: &mut [u8], header: usize, sequence: SequenceNumber, drawn: Option<Drawn>) {
    // MEASURE: a control frame has none.
    let control = mpdu.first().is_some_and(|first| first & 0x0c == 0x04);
    if !control
        && let Some(field) = mpdu
            .get_mut(SEQUENCE_CONTROL..)
            .and_then(|rest| rest.first_chunk_mut::<2>())
    {
        *field = sequence.sequence_control().to_bytes();
    }
    if let Some(drawn) = drawn
        && let Some(field) = mpdu
            .get_mut(header..)
            .and_then(|rest| rest.first_chunk_mut::<CCMP_HEADER_LEN>())
    {
        *field = drawn.ccmp.encode();
    }
}
