//! The port's transmit device: the book's [`Device`] over the MAC's four
//! ordinary queues and the installation's buffers.
//!
//! The book (`oer-chips-family-radio-ieee80211-transmit-book`) keeps the
//! order of the buffers and lends the device for each call; the device
//! writes the buffers and the queues and keeps what only its hardware
//! holds, in its place ([`TxAir`]): the chain each queue carries. What each
//! call writes:
//! - a lay ([`Device::lay`]): the frame, through the installation, open or
//!   with the MIC its link names ([`TxLink`]); its answer ([`TxLaid`]), the
//!   interface the frame goes as and its PSDU, the book keeps for the start;
//! - a link: each frame's entry fields of the PPDU and its descriptor's
//!   link word. A single ([`Free::link_single`]) is its chain's last: its
//!   link word is zero. An aggregate's frames ([`Free::link_aggregate`]) are
//!   linked as the book gives them, from the head on: a frame's empty
//!   delimiters and its link word are written when the next comes, so that
//!   the last has none, and the A-MPDU's length and its frames are counted
//!   on the way;
//! - a start ([`Linked::start`]): the queue's program, then ENABLE|VALID.
//!   The PPDU's part is the image's ([`QueueProgram`]); the queue's
//!   settings are the device's: the lifetime and the contention the
//!   publication gave, the interface the chain's frames go as, key entry 0
//!   and
//!   the profile's priorities;
//! - an end ([`Device::ended`]): the queue's completion, taken with the
//!   BlockAck its program solicits; with none, the queue's timeout edge,
//!   on which the vendor's abort disables the queue;
//! - a settlement ([`Ended::settle`]): the detach of a completed queue.
//!
//! A completion the hardware must not give, and a detach that leaves the
//! queue enabled, raise one indication ([`TxIndication`]); the queue's
//! chain stays where it is, and gives nothing, until the MAC's reset ends
//! it ([`TxAir::ended_by_reset`]).
//!
//! An aggregate goes as an HT PPDU. The least octets between two of its
//! subframes' starts come once, from its publication: the delimiters of its
//! frames' entries and the queue's program carry the one number.

use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::num::NonZeroU16;

use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::{
    TxContainer, TxExtraDelimiters, TxInstallation, TxMic, TxPsdu, TxPublication,
};
use oer_chips_esp32s31_hal::radio::ieee80211::mac::WifiMacHal;
use oer_chips_esp32s31_hal::radio::ieee80211::registers::{
    MacAckSnr, MacAifsn, MacBackoff, MacHtAmpduCompletionObservation, MacHtLength, MacInterface,
    MacKeyEntryIndex, MacMinimumMpduLength, MacPlacement, MacPti, MacTxAbortOutcome,
    MacTxCompletionObservation, MacTxCompletionStatus, MacTxDescriptorCount, MacTxEnd, MacTxKey,
    MacTxPowerTable, MacTxProgram, MacTxPtiCount, MacTxQueueSettings, MacTxTimeout, RtsErrorDetail,
    TxCompletionStatus, TxErrorDetail,
};
use oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::{TxQueues, TxStopReset};
use oer_chips_esp32s31_hal::types::MacTxQueueIndex;
use oer_chips_family_radio_ieee80211_transmit_book::{
    AirIs, Device, DeviceTypes, Ended, Free, Linked, Settled,
};
use oer_portable_bounded::bits::U32;
use oer_portable_bounded::{Index, Length};
use oer_portable_memory::Occupied;
use oer_portable_settle::SettleCounter;
use oer_protocols_ieee80211_contracts_port::{
    AggregateEnd, AggregateOutcome, Air as AirTaken, BlockAckReport, CHAIN_FRAMES, Contention,
    Ieee80211Capabilities, IndeterminateCause, InterfaceRole, PhyRate, Ppdu, RemainingLifetime,
    Sent, SingleEnd, SingleOutcome, SingleResponse, TxOutcome, VifRole,
};
use oer_protocols_ieee80211_wire::ampdu::AmpduLength;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;

#[cfg(test)]
mod tests;

/// The hardware queues: the MAC's four ordinary queues.
pub const TX_QUEUES: usize = 4;

/// The link of the interface `I`: whether the MAC protects its frames.
///
/// A protected frame is sealed by the key in entry 0 of the MAC's key
/// table, and an open frame names entry 0 too: the MAC seals a frame whose
/// header's Protected bit is set (tasks/712, answer K of `c1c24de4`).
pub struct TxLink<I> {
    mic: TxMic,
    role: PhantomData<fn() -> I>,
}

impl<I: InterfaceRole> TxLink<I> {
    /// Frames that go open.
    pub const OPEN: Self = Self {
        mic: TxMic::None,
        role: PhantomData,
    };
    /// Frames the MAC seals with CCMP-128, its MIC added after the MPDU.
    pub const CCMP128: Self = Self {
        mic: TxMic::Ccmp128,
        role: PhantomData,
    };
}

/// The air's denial on this chip: none is observed, so it has no value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoDenial {}

/// The response a program solicits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Solicits {
    /// Nothing answers: a group-addressed frame.
    Nothing,
    /// An ACK.
    Ack,
    /// A BlockAck, which the MAC captures in the queue's BlockAck words: a
    /// BlockAckReq.
    BlockAck,
}

/// What a single's frame is to its program: the PSDU the lay made.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxFrame<const BYTES: usize> {
    /// The MPDU, its MIC and its FCS.
    pub psdu: TxPsdu<BYTES>,
}

/// What an aggregate is to its program, counted as its frames were linked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxAmpdu {
    /// The A-MPDU's octets, with its delimiters and padding.
    pub length: MacHtLength,
    /// Its frames.
    pub count: MacTxDescriptorCount,
    /// The least octets between two subframes' starts its delimiters were
    /// counted with.
    pub minimum: MacMinimumMpduLength,
}

/// A single's program and what its end is read by.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Programmed {
    /// The queue's program. A value of the HAL's size, given back by value
    /// from the program to the start, which writes it at once.
    pub program: MacTxProgram,
    /// The rate the PPDU goes at.
    pub rate: PhyRate,
    /// The response it solicits.
    pub solicits: Solicits,
}

/// An aggregate's program and the rate its end is told at. An aggregate
/// solicits a BlockAck.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProgrammedAggregate {
    /// The queue's program. A value of the HAL's size, given back by value
    /// from the program to the start, which writes it at once.
    pub program: MacTxProgram,
    /// The rate the PPDU goes at.
    pub rate: PhyRate,
}

/// The PPDU's program of a single's plan `S` and of an aggregate's `A`: the
/// image's stage, which knows the plans. The device gives the queue's
/// settings and the power table the start writes with.
pub trait QueueProgram<S, A> {
    /// The program of the single `plan` publishes, whose frame is `frame`,
    /// with the queue's `settings` and the calibrated `powers`.
    fn single<const BYTES: usize>(
        &self,
        plan: &S,
        frame: TxFrame<BYTES>,
        settings: MacTxQueueSettings,
        powers: &MacTxPowerTable,
    ) -> Programmed;

    /// The least octets between two subframes' starts the publication `plan`
    /// was counted with, as the MAC's fields hold them.
    fn minimum(&self, plan: &A) -> MacMinimumMpduLength;

    /// The program of the aggregate `plan` publishes, linked as `ampdu`,
    /// with the queue's `settings` and the calibrated `powers`.
    fn aggregate(
        &self,
        plan: &A,
        ampdu: TxAmpdu,
        settings: MacTxQueueSettings,
        powers: &MacTxPowerTable,
    ) -> ProgrammedAggregate;
}

/// The one that is told of an anomaly: the core that owns the port's life,
/// which answers with its stop.
pub trait TxIndication {
    /// The hardware did what it must not; the observation is the device's
    /// diagnostic ([`TxAir::anomaly`]).
    fn raise(&mut self);
}

/// What the hardware did that it must not.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxAnomaly {
    /// A completion whose status the model does not name (3, above 5), or
    /// whose detail ends in no handler of the vendor: the observation.
    Completion(MacTxCompletionObservation),
    /// The detach of a completed queue left ENABLE or VALID set.
    DetachStuck,
}

/// The device's diagnostic of an anomaly: what was observed, on which
/// queue.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxAnomalyRecord {
    /// The hardware queue.
    pub queue: Index<TX_QUEUES>,
    /// What the hardware did.
    pub observed: TxAnomaly,
}

/// The one transmission a start makes at `rate`: the MAC repeats no single
/// on its own.
///
/// SOURCE: the radio pair's case `silent`, run
/// `radio-pair-1797884814417827078` of 2026-12-21: over 200 singles to an
/// address no board holds the receiver's MAC counted 223 unicast frames of
/// other stations, 41 over an equal window with the sender quiet. One
/// repeat of each would have made at least 400. An aggregate's start is
/// told alike: the same queue and the same two words of its start.
const fn once(rate: PhyRate) -> AirTaken {
    AirTaken {
        transmissions: NonZeroU16::MIN,
        rate,
    }
}

/// A chain of this device as it went, its publication `S` or `A`. Its evidence of
/// a response is the response's signal-to-noise ratio, which the rate
/// control reads; the rest of the completion is read here.
pub type TxSent<S, A> = Sent<S, A, MacAckSnr, MacAckSnr, NoDenial>;

/// How a single of this device ended.
type TxSingleOutcome = SingleOutcome<MacAckSnr, NoDenial>;

/// How an aggregate of this device ended.
type TxAggregateOutcome = AggregateOutcome<MacAckSnr, NoDenial>;

/// The BlockAck's window: its starting sequence number, the low twelve
/// bits of the captured word, as the earlier backend read it, and its
/// bitmap.
fn report(block_ack: &MacHtAmpduCompletionObservation) -> BlockAckReport {
    BlockAckReport::new(
        SequenceNumber::ZERO.wrapping_add(block_ack.block_ack_starting_sequence()),
        block_ack.block_ack_bitmap(),
    )
}

/// The BlockAck a completion captured. Its words are not to be trusted
/// without their bit (the HAL's observation): then none answered.
fn answered(block_ack: &MacHtAmpduCompletionObservation) -> Option<SingleResponse<MacAckSnr>> {
    block_ack
        .block_ack_received()
        .then(|| SingleResponse::BlockAck {
            report: report(block_ack),
            ack: block_ack.tx().ack_snr(),
        })
}

/// A single on a queue: its plan and what its end is read by, its
/// program's rate and the response that solicits.
#[derive(Clone, Copy)]
struct TxSingle<S> {
    plan: S,
    rate: PhyRate,
    solicits: Solicits,
}

/// An aggregate on a queue: its plan and its program's rate.
#[derive(Clone, Copy)]
struct TxAggregate<A> {
    plan: A,
    rate: PhyRate,
}

/// A chain on a queue, by its kind.
type OnQueue<S, A> = Ppdu<TxSingle<S>, TxAggregate<A>>;

/// The end of `ppdu` whose fate is not known: its outcome aborted.
fn aborted<S, A>(ppdu: OnQueue<S, A>) -> TxSent<S, A> {
    match ppdu {
        Ppdu::Single(TxSingle { plan, .. }) => Sent::Single {
            plan,
            outcome: TxOutcome::Indeterminate(IndeterminateCause::Aborted),
        },
        Ppdu::Aggregate(TxAggregate { plan, .. }) => Sent::Aggregate {
            plan,
            outcome: TxOutcome::Indeterminate(IndeterminateCause::Aborted),
        },
    }
}

/// The end of `ppdu` whose lifetime ran out in its queue before the air took
/// it: contention kept it.
fn kept_by_contention<S, A>(ppdu: OnQueue<S, A>) -> TxSent<S, A> {
    match ppdu {
        Ppdu::Single(TxSingle { plan, .. }) => Sent::Single {
            plan,
            outcome: TxOutcome::Ended(SingleEnd::ContentionLimit(None)),
        },
        Ppdu::Aggregate(TxAggregate { plan, .. }) => Sent::Aggregate {
            plan,
            outcome: TxOutcome::Ended(AggregateEnd::ContentionLimit(None)),
        },
    }
}

/// Who ended the chain a view of an end names.
#[derive(Debug, Eq, PartialEq)]
enum EndedBy {
    /// The MAC: the right to what it says of the end, which it holds until
    /// the settlement takes it.
    Mac(MacTxEnd),
    /// The MAC's reset: the end lies in the queue's state.
    Reset,
}

/// A queue's air: the chain value `C` the last start put on it, with its
/// publication `S`.
#[derive(Clone, Copy)]
enum Air<C, S, A> {
    /// No chain.
    Free,
    /// The chain is on the queue. Its end is awaited, or the MAC holds it
    /// until the settlement.
    Sending { chain: C, ppdu: OnQueue<S, A> },
    /// The MAC's reset ended the chain, not yet settled: its queue is
    /// disabled.
    Ended { chain: C, sent: TxSent<S, A> },
    /// The hardware holds the queue until the MAC's reset, which gives the
    /// chain its end: the one already observed, or aborted.
    UntilReset { chain: C, sent: TxSent<S, A> },
}

/// What a lay answers of its frame for each chain it goes in: the interface
/// the frame goes as and its PSDU.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxLaid<const BYTES: usize> {
    interface: MacInterface,
    psdu: TxPsdu<BYTES>,
}

impl<const BYTES: usize> Default for TxLaid<BYTES> {
    /// What stands in the book for a buffer no lay wrote: no chain starts
    /// from it.
    fn default() -> Self {
        Self {
            interface: MacInterface::Station,
            psdu: TxPsdu::of(Length::ZERO, TxMic::None),
        }
    }
}

/// The device's place for the MAC's opening: each queue's air, the
/// diagnostic of the last anomaly, and the queues' rights of the opening,
/// given back at its reset ([`TxAir::retire`]).
pub struct TxAir<C, S, A> {
    queues: [Air<C, S, A>; TX_QUEUES],
    /// The last anomaly: a record for [`Self::anomaly`], which no
    /// transition reads.
    anomaly: Option<TxAnomalyRecord>,
    rights: TxQueues,
}

impl<C: Copy, S: Copy, A: Copy> TxAir<C, S, A> {
    /// The place, built in `place` from the opening's rights: every queue
    /// free.
    pub fn build(place: &mut MaybeUninit<Self>, rights: TxQueues) -> Occupied<'_, Self> {
        Occupied::fill(
            place,
            Self {
                queues: [Air::Free; TX_QUEUES],
                anomaly: None,
                rights,
            },
        )
    }

    /// The MAC's reset ended every queue's chain
    /// (`HW_WIFIMAC_RESET_TX_CHAIN_UNCHANGED_20261118`): a chain on a queue
    /// ends aborted, for its settlement; one held for the reset and an ended
    /// one keep the end they have.
    pub fn ended_by_reset(&mut self, reset: &TxStopReset) {
        let TxStopReset { .. } = reset;
        for air in &mut self.queues {
            let (chain, sent) = match *air {
                Air::Free => continue,
                Air::Sending { chain, ppdu } => (chain, aborted(ppdu)),
                Air::UntilReset { chain, sent } | Air::Ended { chain, sent } => (chain, sent),
            };
            *air = Air::Ended { chain, sent };
        }
    }

    /// The place's take-down at the MAC's reset: the rights back to it. A
    /// chain not settled is let go: its records are the book's, which the
    /// engine empties.
    pub fn retire(air: Occupied<'_, Self>, reset: TxStopReset) {
        let (air, _place) = Occupied::vacate(air);
        let Self { rights, .. } = air;
        reset.retire(rights);
    }

    /// The last thing the hardware did in this opening that it must not:
    /// the diagnostic record, which the reset leaves.
    pub fn anomaly(&self) -> Option<TxAnomalyRecord> {
        self.anomaly
    }
}

/// The device, lent for one call of the book: the MAC, the installation,
/// its place, the image's program, the power table, the counter of the
/// abort's settle and the one told of an anomaly.
pub struct TxDevice<'a, 'm, M, P, K, R, C, S, A, const N: usize, const BYTES: usize>
where
    M: MacPlacement,
    K: SettleCounter + ?Sized,
{
    /// The MAC.
    pub mac: &'a mut WifiMacHal<'m, M>,
    /// The installation.
    pub installation: &'a mut TxInstallation<N, BYTES>,
    /// The device's place.
    pub air: &'a mut TxAir<C, S, A>,
    /// The PPDU's program.
    pub program: &'a P,
    /// The calibrated powers, given at the port's start and at a channel
    /// change by the one that holds the PHY's answer.
    pub powers: &'a MacTxPowerTable,
    /// The counter the abort's settle is held on.
    pub counter: &'a K,
    /// The one told of an anomaly.
    pub indication: &'a mut R,
}

/// The view of one queue: the device, lent, and the queue. Two words.
pub struct TxView<'d, 'a, 'm, M, P, K, R, C, S, A, const N: usize, const BYTES: usize>
where
    M: MacPlacement,
    K: SettleCounter + ?Sized,
{
    device: &'d mut TxDevice<'a, 'm, M, P, K, R, C, S, A, N, BYTES>,
    queue: Index<TX_QUEUES>,
}

impl<M, P, K, R, C, S, A, const N: usize, const BYTES: usize>
    TxView<'_, '_, '_, M, P, K, R, C, S, A, N, BYTES>
where
    M: MacPlacement,
    K: SettleCounter + ?Sized,
{
    /// The queue as the MAC names it.
    fn mac_queue(&self) -> MacTxQueueIndex {
        self.queue.read(&MacTxQueueIndex::ALL)
    }

    /// The queue's air is `air` from now on.
    fn becomes(&mut self, air: Air<C, S, A>) {
        *self.queue.slot(&mut self.device.air.queues) = air;
    }

    /// The hardware did what it must not, as `observed`: the queue holds
    /// `chain`, whose end is `sent`, until the MAC's reset, the observation
    /// goes to the diagnostic, and the one who ends the port's life is told.
    fn held_until_reset(&mut self, chain: C, sent: TxSent<S, A>, observed: TxAnomaly)
    where
        R: TxIndication,
    {
        self.becomes(Air::UntilReset { chain, sent });
        self.device.air.anomaly = Some(TxAnomalyRecord {
            queue: self.queue,
            observed,
        });
        self.device.indication.raise();
    }
}

/// The view of a free queue.
pub struct TxFree<'d, 'a, 'm, M, P, K, R, C, S, A, const N: usize, const BYTES: usize>(
    TxView<'d, 'a, 'm, M, P, K, R, C, S, A, N, BYTES>,
)
where
    M: MacPlacement,
    K: SettleCounter + ?Sized;

/// A chain linked from `head` with its publication, not yet started; its
/// frames go as `interface`.
pub struct TxLinked<'d, 'a, 'm, M, P, K, R, C, S, A, const N: usize, const BYTES: usize>
where
    M: MacPlacement,
    K: SettleCounter + ?Sized,
{
    view: TxView<'d, 'a, 'm, M, P, K, R, C, S, A, N, BYTES>,
    head: Index<N>,
    interface: MacInterface,
    linked: Ppdu<(S, TxFrame<BYTES>), (A, TxAmpdu)>,
}

/// The view of an ended chain, and who ended it. Its value and its plan lie
/// in its queue's state, how it went in the MAC: a view let go took
/// nothing.
pub struct TxEnded<'d, 'a, 'm, M, P, K, R, C, S, A, const N: usize, const BYTES: usize>
where
    M: MacPlacement,
    K: SettleCounter + ?Sized,
{
    view: TxView<'d, 'a, 'm, M, P, K, R, C, S, A, N, BYTES>,
    by: EndedBy,
}

impl<M, P, K, R, C, S, A, const N: usize, const BYTES: usize> DeviceTypes
    for TxDevice<'_, '_, M, P, K, R, C, S, A, N, BYTES>
where
    M: MacPlacement,
    K: SettleCounter + ?Sized,
{
    type Link<I: InterfaceRole> = TxLink<I>;
    type Ack = MacAckSnr;
    type BlockAck = MacAckSnr;
    type Denial = NoDenial;
    type Laid = TxLaid<BYTES>;
}

/// The hardware queues, in order.
fn queues() -> impl Iterator<Item = Index<TX_QUEUES>> {
    core::iter::successors(Some(Index::constant::<0>()), |queue| queue.next())
}

impl<M, P, K, R, C, S, A, const N: usize, const BYTES: usize>
    TxDevice<'_, '_, M, P, K, R, C, S, A, N, BYTES>
where
    M: MacPlacement,
    K: SettleCounter + ?Sized,
{
    /// The first queue whose chain ended, and who ended it. The MAC's two
    /// words of the four queues' ends are read once, and only with a chain
    /// on the air.
    fn ended_queue(&self) -> Option<(Index<TX_QUEUES>, EndedBy)> {
        let mut on_air = false;
        for queue in queues() {
            match queue.entry(&self.air.queues) {
                Air::Ended { .. } => return Some((queue, EndedBy::Reset)),
                Air::Sending { .. } => on_air = true,
                Air::Free | Air::UntilReset { .. } => {}
            }
        }
        if !on_air {
            // After its reset the MAC may not be clocked: it is not asked.
            return None;
        }
        let mut ends = self.mac.tx_ends();
        queues().find_map(|queue| match queue.entry(&self.air.queues) {
            Air::Sending { .. } => ends
                .take(queue.read(&MacTxQueueIndex::ALL))
                .map(|end| (queue, EndedBy::Mac(end))),
            Air::Free | Air::Ended { .. } | Air::UntilReset { .. } => None,
        })
    }
}

impl<'a, 'm, M, P, K, R, C, S, A, const N: usize, const BYTES: usize>
    Device<N, BYTES, TX_QUEUES, C, S, A> for TxDevice<'a, 'm, M, P, K, R, C, S, A, N, BYTES>
where
    M: MacPlacement,
    P: QueueProgram<S, A>,
    K: SettleCounter + ?Sized,
    R: TxIndication,
    C: Copy,
    S: Copy,
    A: Copy,
{
    type Free<'d>
        = TxFree<'d, 'a, 'm, M, P, K, R, C, S, A, N, BYTES>
    where
        Self: 'd;
    type Ended<'d>
        = TxEnded<'d, 'a, 'm, M, P, K, R, C, S, A, N, BYTES>
    where
        Self: 'd;

    fn air_is(&self, hardware: Index<TX_QUEUES>) -> AirIs<C> {
        match *hardware.entry(&self.air.queues) {
            Air::Free => AirIs::Free,
            Air::Sending { chain, .. } | Air::UntilReset { chain, .. } => AirIs::Sending(chain),
            Air::Ended { chain, .. } => AirIs::Ended(chain),
        }
    }

    fn free(&mut self, hardware: Index<TX_QUEUES>) -> Option<Self::Free<'_>> {
        match hardware.entry(&self.air.queues) {
            Air::Free => Some(TxFree(TxView {
                device: self,
                queue: hardware,
            })),
            Air::Sending { .. } | Air::Ended { .. } | Air::UntilReset { .. } => None,
        }
    }

    fn ended(&mut self) -> Option<Self::Ended<'_>> {
        let (queue, by) = self.ended_queue()?;
        Some(TxEnded {
            view: TxView {
                device: self,
                queue,
            },
            by,
        })
    }

    fn lay<I: InterfaceRole>(
        &mut self,
        buffer: Index<N>,
        link: &TxLink<I>,
        write: impl FnOnce(&mut [u8]) -> Length<BYTES>,
    ) -> TxLaid<BYTES> {
        TxLaid {
            interface: interface(I::ROLE),
            psdu: self.installation.lay(buffer, link.mic, write),
        }
    }
}

/// The MAC's interface of a role: the station's context and the access
/// point's, as the vendor's callers select them (the model's dictionary).
const fn interface(role: VifRole) -> MacInterface {
    match role {
        VifRole::Station => MacInterface::Station,
        VifRole::AccessPoint => MacInterface::AccessPoint,
    }
}

impl<'d, 'a, 'm, M, P, K, R, C, S, A, const N: usize, const BYTES: usize> Free<N, C, S, A>
    for TxFree<'d, 'a, 'm, M, P, K, R, C, S, A, N, BYTES>
where
    M: MacPlacement,
    P: QueueProgram<S, A>,
    K: SettleCounter + ?Sized,
    R: TxIndication,
    C: Copy,
    S: Copy,
    A: Copy,
{
    type Linked = TxLinked<'d, 'a, 'm, M, P, K, R, C, S, A, N, BYTES>;
    type Laid = TxLaid<BYTES>;

    fn rewrite(&mut self, buffer: Index<N>, write: impl FnOnce(&mut [u8])) {
        // The descriptor's control word and the entry stay as the lay wrote
        // them: the MAC leaves them unchanged through a completion
        // (tasks/701, the singles' run of 2026-12-21: 0 of 320 completed
        // frames changed).
        write(self.0.device.installation.mpdu(buffer));
    }

    fn link_single(self, (first, laid): (Index<N>, TxLaid<BYTES>), plan: &S) -> Self::Linked {
        let Self(view) = self;
        // A single of a non-HE PPDU: no HE container, no delimiters.
        view.device
            .installation
            .publish(first, TxPublication::default());
        view.device.installation.link(first, None);
        TxLinked {
            view,
            head: first,
            interface: laid.interface,
            linked: Ppdu::Single((*plan, TxFrame { psdu: laid.psdu })),
        }
    }

    fn link_aggregate(
        self,
        (first, laid): (Index<N>, TxLaid<BYTES>),
        rest: impl Iterator<Item = (Index<N>, TxLaid<BYTES>)>,
        plan: &A,
    ) -> Self::Linked {
        let Self(view) = self;
        let device = &mut *view.device;
        let minimum = device.program.minimum(plan);
        let installation = &mut *device.installation;
        let mut length = AmpduLength::of_head(octets(laid.psdu));
        let mut after_head = Length::<REST>::ZERO;
        let mut last = first;
        for (at, TxLaid { psdu, .. }) in rest {
            let empty = length.empty_delimiters(minimum.get());
            installation.publish(
                last,
                TxPublication {
                    container: TxContainer::Mpdu,
                    delimiters: extra_delimiters(empty),
                },
            );
            installation.link(last, Some(at));
            length = length.with(empty, octets(psdu));
            after_head = after_head.increment();
            last = at;
        }
        // Nothing follows the last: neither a frame nor a delimiter.
        installation.publish(last, TxPublication::default());
        installation.link(last, None);
        TxLinked {
            view,
            head: first,
            interface: laid.interface,
            linked: Ppdu::Aggregate((
                *plan,
                TxAmpdu {
                    length: MacHtLength::of_ampdu(length.octets()),
                    count: MacTxDescriptorCount::of_head_and(after_head),
                    minimum,
                },
            )),
        }
    }
}

/// The most frames of an aggregate after its head.
const REST: usize = CHAIN_FRAMES.saturating_sub(1);

/// The octets of a PSDU, which HT-SIG's LENGTH holds for every buffer.
const fn octets<const BYTES: usize>(psdu: TxPsdu<BYTES>) -> u16 {
    MacHtLength::of_psdu(psdu).get()
}

/// `empty` empty delimiters, counted of a [`MacMinimumMpduLength`], as an
/// entry holds them.
const fn extra_delimiters(empty: u32) -> TxExtraDelimiters {
    const {
        // The shortest subframe holds its own delimiter already.
        if AmpduLength::of_head(0).empty_delimiters(MacMinimumMpduLength::MAX) > u8::MAX as u32 {
            panic!("an entry's field holds the delimiters of the largest minimum");
        }
    }
    // Every bit past the eight is zero, by the check above.
    let [count, ..] = empty.to_le_bytes();
    TxExtraDelimiters::new(count)
}

/// The settings of a queue's start: the device's.
fn settings<K: Ieee80211Capabilities>(
    contention: Contention<K>,
    lifetime: RemainingLifetime,
    interface: MacInterface,
) -> MacTxQueueSettings {
    MacTxQueueSettings {
        // The frames' remaining lifetime the engine gave: on its timeout
        // edge the vendor's abort disables the queue
        // (`libpp[lmac.o]::lmacProcessTxTimeout`). When the hardware begins
        // counting (at the publication or at the first attempt) is not
        // known.
        timeout: MacTxTimeout::time_units(lifetime.time_units()),
        // SOURCE: the earlier backend's direct-MPDU profile (scheduler
        // priority, packet priority and count 1), which every transmit run
        // on the stand used (tasks/158, tasks/701); the fields are those of
        // `libpp[hal_coex.o]::hal_set_tx_pti`. The vendor's value a
        // category is not read.
        scheduler_priority: MacPti::from_bits(U32::constant::<1>()),
        packet_priority: MacPti::from_bits(U32::constant::<1>()),
        priority_count: MacTxPtiCount::from_bits(U32::constant::<1>()),
        aifsn: MacAifsn::slots(contention.aifsn),
        backoff: MacBackoff::slots(contention.backoff.field::<{ MacBackoff::WIDTH }>()),
        interface,
        key: MacTxKey::entry(MacKeyEntryIndex::ZERO),
    }
}

impl<'d, 'a, 'm, M, P, K, R, C, S, A, const N: usize, const BYTES: usize> Linked<C>
    for TxLinked<'d, 'a, 'm, M, P, K, R, C, S, A, N, BYTES>
where
    M: MacPlacement,
    P: QueueProgram<S, A>,
    K: SettleCounter + ?Sized,
    R: TxIndication,
    C: Copy,
{
    fn start<Caps: Ieee80211Capabilities>(
        self,
        chain: C,
        contention: Contention<Caps>,
        lifetime: RemainingLifetime,
    ) {
        let Self {
            mut view,
            head,
            interface,
            linked,
        } = self;
        let queue = view.mac_queue();
        let device = &mut *view.device;
        let settings = settings(contention, lifetime, interface);
        let (program, ppdu) = match linked {
            Ppdu::Single((plan, frame)) => {
                let Programmed {
                    program,
                    rate,
                    solicits,
                } = device.program.single(&plan, frame, settings, device.powers);
                (
                    program,
                    Ppdu::Single(TxSingle {
                        plan,
                        rate,
                        solicits,
                    }),
                )
            }
            Ppdu::Aggregate((plan, ampdu)) => {
                let ProgrammedAggregate { program, rate } =
                    device
                        .program
                        .aggregate(&plan, ampdu, settings, device.powers);
                (program, Ppdu::Aggregate(TxAggregate { plan, rate }))
            }
        };
        device
            .mac
            .start_chain_tx(queue, device.installation.head(head), program);
        view.becomes(Air::Sending { chain, ppdu });
    }
}

/// How a chain ended, by its kind alone: what is read of its completion
/// before its queue is taken down. The outcome is made of it once, where it
/// is answered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EndIs {
    /// The MAC ended it as sent.
    Sent,
    /// It went and nothing answered.
    AckTimeout,
    /// Its RTS was not answered.
    CtsTimeout,
    /// It did not go: another queue won the internal contention, or its
    /// lifetime ran out in its queue.
    NotSent,
    /// Its key was refused.
    KeyRefused,
    /// The stop cut it.
    Aborted,
}

/// What a completion is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Read {
    /// An end of the contract.
    End(EndIs),
    /// What the hardware must not give.
    Anomaly,
}

/// What the completion `tx` says: the status by its dictionary, the detail
/// by the dictionary the status chooses.
///
/// SOURCE: `BLOB_LMAC_TX_COMPLETE_STATUS_DISPATCH_20261221` and
/// `BLOB_LMAC_TX_COMPLETE_DETAIL_DISPATCH_20261221` (the model's
/// dictionaries); `TX_ERROR_DETAIL`'s `REFUSED_BEFORE_AIR_16` and `_24`,
/// which the vendor's branches send to the ACK timeout, are what the stand
/// saw for a frame the MAC refused before the air
/// (`HW_WIFIMAC_TX_ENTRY_REQUIRED_20261117`, tasks/158 runs 12 to 18):
/// never an ACK timeout, so never a retry, but an anomaly; 4/4 is the frame
/// the stop cut (`research/699`, P13).
fn read(tx: &MacTxCompletionObservation) -> Read {
    let detail = U32::<8>::field::<0>(u32::from(tx.detail()));
    match tx.status() {
        MacTxCompletionStatus::Named(TxCompletionStatus::Success) => Read::End(EndIs::Sent),
        MacTxCompletionStatus::Named(TxCompletionStatus::RtsError) => {
            match RtsErrorDetail::from_bits(detail) {
                Some(RtsErrorDetail::SecurityKeyIndexError) => Read::End(EndIs::KeyRefused),
                Some(_) => Read::End(EndIs::NotSent),
                // The vendor only logs it: no handler ends the frame.
                None => Read::Anomaly,
            }
        }
        MacTxCompletionStatus::Named(TxCompletionStatus::CtsTimeout) => {
            Read::End(EndIs::CtsTimeout)
        }
        MacTxCompletionStatus::Named(TxCompletionStatus::TxError) => {
            match TxErrorDetail::from_bits(detail) {
                Some(TxErrorDetail::CtsTimeout) => Read::End(EndIs::CtsTimeout),
                Some(TxErrorDetail::AckTimeout) => Read::End(EndIs::AckTimeout),
                Some(TxErrorDetail::Collision4) => Read::End(EndIs::Aborted),
                Some(
                    TxErrorDetail::Collision1
                    | TxErrorDetail::Collision3
                    | TxErrorDetail::Collision5,
                ) => Read::End(EndIs::NotSent),
                Some(TxErrorDetail::SecurityKeyIndexError) => Read::End(EndIs::KeyRefused),
                Some(TxErrorDetail::RefusedBeforeAir16 | TxErrorDetail::RefusedBeforeAir24) => {
                    Read::Anomaly
                }
                None => Read::End(EndIs::AckTimeout),
            }
        }
        MacTxCompletionStatus::Named(TxCompletionStatus::AckTimeout) => {
            Read::End(EndIs::AckTimeout)
        }
        MacTxCompletionStatus::Unnamed(_) => Read::Anomaly,
    }
}

/// The outcome of a single that ended as `is` at `rate`, with the response
/// it solicited, if one came.
fn outcome(
    is: EndIs,
    response: Option<SingleResponse<MacAckSnr>>,
    rate: PhyRate,
) -> TxSingleOutcome {
    TxOutcome::Ended(match is {
        EndIs::Sent => match response {
            Some(response) => SingleEnd::Delivered {
                air: once(rate),
                response,
            },
            None => SingleEnd::AckTimeout(once(rate)),
        },
        EndIs::AckTimeout => SingleEnd::AckTimeout(once(rate)),
        EndIs::CtsTimeout => SingleEnd::CtsTimeout(None),
        EndIs::NotSent => SingleEnd::ContentionLimit(None),
        EndIs::KeyRefused => {
            return TxOutcome::Indeterminate(IndeterminateCause::KeyRefused);
        }
        EndIs::Aborted => return TxOutcome::Indeterminate(IndeterminateCause::Aborted),
    })
}

/// The outcome of an aggregate that ended as `is` at `rate`, with what the
/// MAC captured of its BlockAck: without its bit none answered.
fn aggregate_outcome(
    is: EndIs,
    block_ack: &MacHtAmpduCompletionObservation,
    rate: PhyRate,
) -> TxAggregateOutcome {
    TxOutcome::Ended(match is {
        EndIs::Sent if block_ack.block_ack_received() => AggregateEnd::Delivered {
            air: once(rate),
            report: report(block_ack),
            ack: block_ack.tx().ack_snr(),
        },
        EndIs::Sent | EndIs::AckTimeout => AggregateEnd::AckTimeout(once(rate)),
        EndIs::CtsTimeout => AggregateEnd::CtsTimeout(None),
        EndIs::NotSent => AggregateEnd::ContentionLimit(None),
        EndIs::KeyRefused => {
            return TxOutcome::Indeterminate(IndeterminateCause::KeyRefused);
        }
        EndIs::Aborted => return TxOutcome::Indeterminate(IndeterminateCause::Aborted),
    })
}

impl<'d, 'a, 'm, M, P, K, R, C, S, A, const N: usize, const BYTES: usize> Ended<C>
    for TxEnded<'d, 'a, 'm, M, P, K, R, C, S, A, N, BYTES>
where
    M: MacPlacement,
    K: SettleCounter + ?Sized,
    R: TxIndication,
    C: Copy,
    S: Copy,
    A: Copy,
{
    type Free = TxFree<'d, 'a, 'm, M, P, K, R, C, S, A, N, BYTES>;
    type Sent = TxSent<S, A>;

    fn settle(self) -> Option<Settled<Self::Free, C, TxSent<S, A>>> {
        let Self { mut view, by } = self;
        let queue = view.mac_queue();
        match (view.queue.entry(&view.device.air.queues), by) {
            (&Air::Sending { chain, ppdu }, EndedBy::Mac(MacTxEnd::Completed(completed))) => {
                let mac = &mut *view.device.mac;
                let (tx, sent) = match ppdu {
                    Ppdu::Single(TxSingle {
                        plan,
                        rate,
                        solicits,
                    }) => {
                        let (tx, response) = match solicits {
                            Solicits::Nothing => (
                                mac.take_tx_completion(completed),
                                Some(SingleResponse::Unsolicited),
                            ),
                            Solicits::Ack => {
                                let tx = mac.take_tx_completion(completed);
                                (tx, Some(SingleResponse::Ack(tx.ack_snr())))
                            }
                            Solicits::BlockAck => {
                                let block_ack = mac.take_block_ack_completion(completed);
                                (block_ack.tx(), answered(&block_ack))
                            }
                        };
                        let sent = match read(&tx) {
                            Read::End(is) => Some(Sent::Single {
                                plan,
                                outcome: outcome(is, response, rate),
                            }),
                            Read::Anomaly => None,
                        };
                        (tx, sent)
                    }
                    Ppdu::Aggregate(TxAggregate { plan, rate }) => {
                        let block_ack = mac.take_block_ack_completion(completed);
                        let tx = block_ack.tx();
                        let sent = match read(&tx) {
                            Read::End(is) => Some(Sent::Aggregate {
                                plan,
                                outcome: aggregate_outcome(is, &block_ack, rate),
                            }),
                            Read::Anomaly => None,
                        };
                        (tx, sent)
                    }
                };
                let Some(sent) = sent else {
                    view.held_until_reset(chain, aborted(ppdu), TxAnomaly::Completion(tx));
                    return None;
                };
                if mac.detach_completed_tx(queue).is_err() {
                    view.held_until_reset(chain, sent, TxAnomaly::DetachStuck);
                    return None;
                }
                view.becomes(Air::Free);
                Some(Settled {
                    free: TxFree(view),
                    chain,
                    sent,
                })
            }
            (&Air::Sending { chain, ppdu }, EndedBy::Mac(MacTxEnd::TimedOut(timed_out))) => {
                let device = &mut *view.device;
                match device
                    .mac
                    .abort_tx_queue(timed_out, device.counter, |_aborted| ())
                {
                    // The queue's lifetime ran out before the chain went:
                    // disabled with nothing on the air.
                    MacTxAbortOutcome::Aborted(()) => {}
                    // The chain went on the air: its completion ends it.
                    MacTxAbortOutcome::OnAir => return None,
                }
                view.becomes(Air::Free);
                Some(Settled {
                    free: TxFree(view),
                    chain,
                    sent: kept_by_contention(ppdu),
                })
            }
            (&Air::Ended { chain, sent }, EndedBy::Reset) => {
                view.becomes(Air::Free);
                Some(Settled {
                    free: TxFree(view),
                    chain,
                    sent,
                })
            }
            // The view is made of these alone.
            _ => None,
        }
    }
}
