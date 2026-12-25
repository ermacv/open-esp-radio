//! What the controllers of both roles do with one of their peers: a frame of theirs is laid, and an
//! agreement is asked for and ends.

use oer_portable_time_values::Instant;
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee80211_contracts_lower_mac::{
    InterfaceRole, LayingBlock, PhyRate, ReceivePort, Seal,
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::AgreementAsk;
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::ccmp::{CCMP_HEADER_LEN, CCMP_MIC_LEN, CcmpKeyId};
use oer_protocols_ieee80211_wire::data::PeerQos;
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;

use super::keys::KeyIs;
use super::part::{Asked, Data, Part, empty};
use super::station::{Agreed, FrameOrder, GivenFrame, SEQUENCE_CONTROL, Then, Unsent};
use super::{EnginePort, Hold};
use crate::names::PeerOf;
use crate::numbers::Drawn;
use crate::own::{Fate, GIVEN_FRAMES, Lane, Manner, OwnKind};
use crate::plane::{FCS_LEN, TxWindow};
use crate::record::{Frame, LinkSerial, PacketNumberOf, What};

impl<
    'r,
    'id: 'r,
    P,
    I: InterfaceRole,
    const COUNT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> Part<'r, 'id, P, I, COUNT, GROUPS, AGREEMENTS, STAGING, WINDOW>
where
    P: ReceivePort<'id>,
{
    /// Lay `frame`, the controller's of the line `at`, at the tail of its list, numbered, and sealed
    /// when it is to be: to `peer`, or to somebody who has no link.
    ///
    /// # Errors
    ///
    /// Why it does not go, with its block. No number was drawn but the packet number that a key
    /// without one more refused.
    pub(super) fn lay_given<const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        frame: GivenFrame<P::Block>,
        (at, peer): (Index<GIVEN_FRAMES>, Option<PeerOf<I, COUNT>>),
        now: Instant,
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
        let FrameOrder {
            class,
            sealed,
            plan,
            until,
        } = order;
        if self.data != Data::Flowing {
            return Err((Unsent::Stopped, block, then));
        }
        if until <= now || port.rate(PhyRate::Legacy(plan.rate())).is_none() {
            return Err((Unsent::Over, block, then));
        }
        let to = peer.and_then(|peer| Some((peer, self.plane.link_of(peer)?.header.peer_qos())));
        let Some(lane) = class.lane(to.map(|(peer, qos)| (Self::place_of(peer), qos))) else {
            return Err((Unsent::NoLink, block, then));
        };
        // A frame that is not sealed has the place of a key that nothing of it asks.
        let place = peer.unwrap_or(PeerOf::of_index(Index::residue(0)));
        let key = place.index().slot(&mut self.keys);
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
                            return Err((Unsent::NoKey, block, then));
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
            (None, _, _) => return Err((Unsent::NoLink, block, then)),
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
                what: What::Own(id, 0),
            },
        };
        let Ok(()) = port.lay_block::<I, core::convert::Infallible>(
            Self::list::<PEERS>(lane),
            block,
            // As the block's own octets, a buffer's at most.
            Length::clamped(length.get()),
            |mpdu| {
                number(mpdu, class.header(), sequence, drawn);
                Ok(laying)
            },
        );
        let manner = Manner {
            plan,
            response: class.response(),
            until: Some(until),
        };
        self.names.laid(id);
        at.slot(&mut self.given).laid(id, lane, link, manner);
        Ok(then)
    }

    /// Whether `peer` has no link, and none of a link's keys is installed or being written.
    pub(super) fn unlinked(&self, peer: PeerOf<I, COUNT>) -> bool {
        self.plane.linked(peer).is_none() && peer.index().entry(&self.keys).is() == KeyIs::Empty
    }

    /// Whether the pairwise key of `peer` is being written, or removed.
    pub(super) fn writes(&self, peer: PeerOf<I, COUNT>) -> bool {
        peer.index().entry(&self.keys).is() == KeyIs::Writing
    }

    /// The controller asks `peer` for an agreement: the TID is lent nothing from now on.
    pub(super) fn ask(&mut self, peer: PeerOf<I, COUNT>, ask: AgreementAsk) {
        self.asked = match self.plane.linked_mut(peer) {
            Some(linked) if linked.link.header.peer_qos() == PeerQos::Qos => {
                linked.kept.hold = Hold::Draining(ask.tid);
                Asked::Rests(peer, ask)
            }
            Some(_) | None => Asked::Ended(Fate::Unsent),
        };
    }

    /// The negotiation of `tid` with `peer` ended as `agreed` says, or its agreement: the TID rests
    /// no more.
    pub(super) fn agreed<const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &P,
        (peer, tid): (PeerOf<I, COUNT>, WmmUserPriority),
        agreed: Agreed,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        let queue = peer.queue(tid);
        let Some(linked) = self.plane.linked_mut(peer) else {
            return;
        };
        let hold = linked.kept.hold;
        if hold.tid() == Some(tid) {
            linked.kept.hold = Hold::Nothing;
        }
        match (agreed, hold) {
            // The window begins where the request said.
            (Agreed::Window(size), Hold::Named(named, first)) if named == tid => {
                let window = TxWindow::new(first, size);
                self.plane.agreement(queue, Some(window));
                if empty(port, queue.id::<PEERS>()) {
                    self.plane.begins(queue);
                }
            }
            (Agreed::Window(_) | Agreed::Nothing, _) => self.plane.agreement(queue, None),
        }
        // The request has not been written: nobody hears it.
        if matches!(self.asked, Asked::Rests(whom, ask) if whom == peer && ask.tid == tid) {
            self.asked = Asked::Ended(Fate::Unsent);
        }
    }
}

/// Write the numbers of the MPDU `mpdu`, whose MAC header is `header` octets: its Sequence Number,
/// and behind the header the CCMP header of what was `drawn` for it.
fn number(mpdu: &mut [u8], header: usize, sequence: SequenceNumber, drawn: Option<Drawn>) {
    if let Some(field) = mpdu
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
