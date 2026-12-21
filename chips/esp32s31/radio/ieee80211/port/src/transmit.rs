//! The port's transmit device: the book's [`Device`] over the MAC's four
//! ordinary queues and the installation's buffers.
//!
//! The book (`oer-chips-family-radio-ieee80211-transmit-book`) keeps the
//! order of the buffers and lends the device for each call; the device
//! writes the buffers and the queues and keeps what only its hardware
//! holds, in its place ([`TxAir`]): the chain each queue carries and, a
//! buffer, the interface its frame goes as and its PSDU. What each call
//! writes:
//! - a lay ([`Device::lay`]): the frame, through the installation, open or
//!   with the MIC its link names ([`TxLink`]);
//! - a link ([`Free::link_single`]): the frame's entry fields of the PPDU
//!   and its descriptor's link word, zero: a single is its chain's last;
//! - a start ([`Linked::start`]): the queue's program, then ENABLE|VALID.
//!   The PPDU's part is the image's ([`QueueProgram`]); the queue's
//!   settings are the device's: the lifetime and the contention the
//!   publication gave, the interface of the chain's head, key entry 0 and
//!   the profile's priorities;
//! - an end ([`OnAir::ended`]): the queue's completion, taken with the
//!   BlockAck its program solicits; with none, the queue's timeout edge,
//!   on which the vendor's abort disables the queue;
//! - a settlement ([`Ended::settle`]): the detach of a completed queue.
//!
//! A completion the hardware must not give, and a detach that leaves the
//! queue enabled, raise one indication ([`TxIndication`]); the queue's
//! chain stays where it is, and gives nothing, until the MAC's reset ends
//! it ([`TxAir::ended_by_reset`]).
//!
//! This device sends singles: its aggregate is [`NoAggregate`], which has
//! no value, until the chain of an aggregate names its acknowledged frames
//! (tasks/712, question A of 2026-12-21).

use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::num::NonZeroU16;

use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::{
    TxInstallation, TxMic, TxPsdu, TxPublication,
};
use oer_chips_esp32s31_hal::radio::ieee80211::mac::WifiMacHal;
use oer_chips_esp32s31_hal::radio::ieee80211::registers::{
    MacAifsn, MacBackoff, MacHtAmpduCompletionObservation, MacInterface, MacKeyEntryIndex,
    MacPlacement, MacPti, MacTxAbortCause, MacTxAbortOutcome, MacTxCompletionObservation,
    MacTxCompletionStatus, MacTxKey, MacTxPowerTable, MacTxProgram, MacTxPtiCount,
    MacTxQueueSettings, MacTxTimeout, RtsErrorDetail, TxCompletionStatus, TxErrorDetail,
};
use oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::{TxQueues, TxStopReset};
use oer_chips_esp32s31_hal::types::MacTxQueueIndex;
use oer_chips_family_radio_ieee80211_transmit_book::{
    AirIs, AirNow, Device, DeviceTypes, Ended, Free, Linked, Observation, OnAir, Settled,
};
use oer_portable_bounded::bits::U32;
use oer_portable_bounded::{Index, Length};
use oer_portable_memory::Occupied;
use oer_portable_settle::SettleCounter;
use oer_protocols_ieee80211_contracts_port::{
    AggregateEnd, AggregateOutcome, Air as AirTaken, BlockAckReport, Contention, FrameSet,
    Ieee80211Capabilities, IndeterminateCause, InterfaceRole, PhyRate, RemainingLifetime,
    SingleEnd, SingleOutcome, SingleResponse, TxOutcome, VifRole,
};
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

/// The aggregate of a device that sends singles alone: no value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoAggregate {}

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

/// A start's program and what its end is read by.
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

/// The PPDU's program of a single's plan `S`: the image's stage, which
/// knows the plan. The device gives the queue's settings and the power
/// table the start writes with.
pub trait QueueProgram<S> {
    /// The program of the single `plan` publishes, whose frame is `frame`,
    /// with the queue's `settings` and the calibrated `powers`.
    fn single<const BYTES: usize>(
        &self,
        plan: &S,
        frame: TxFrame<BYTES>,
        settings: MacTxQueueSettings,
        powers: &MacTxPowerTable,
    ) -> Programmed;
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

/// What the hardware observed of a chain's end: how it ended, with the
/// rate its program sent at where the frame went.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxObservation {
    /// The frame went and solicited nothing.
    Unsolicited(PhyRate),
    /// An ACK answered: the completion is its evidence.
    Acked(PhyRate, MacTxCompletionObservation),
    /// A BlockAck answered.
    BlockAcked(PhyRate, MacHtAmpduCompletionObservation),
    /// No ACK or BlockAck answered.
    AckTimeout(PhyRate),
    /// No CTS answered the protection; the MPDU did not go.
    CtsTimeout,
    /// Another queue's frame won the internal contention; the MPDU did not
    /// go.
    Collision,
    /// The MAC refused the frame's key entry.
    KeyRefused,
    /// The MAC's stop cut the frame on the air (4/4): whether it went is
    /// not known.
    Cut,
    /// The queue's lifetime ran out before the chain went: the vendor's
    /// abort disabled the queue with nothing on the air.
    TimedOut,
    /// The MAC's reset ended the chain: whether it went is not known.
    Aborted,
}

/// The one transmission a start makes at `rate`: the MAC repeats no single
/// on its own.
///
/// SOURCE: the radio pair's case `silent`, run
/// `radio-pair-1797884814417827078` of 2026-12-21: over 200 singles to an
/// address no board holds the receiver's MAC counted 223 unicast frames of
/// other stations, 41 over an equal window with the sender quiet. One
/// repeat of each would have made at least 400.
const fn once(rate: PhyRate) -> AirTaken {
    AirTaken {
        transmissions: NonZeroU16::MIN,
        rate,
    }
}

impl Observation for TxObservation {
    type Ack = MacTxCompletionObservation;
    type BlockAck = MacHtAmpduCompletionObservation;
    type Denial = NoDenial;

    fn single(self) -> SingleOutcome<Self::Ack, Self::Denial> {
        match self {
            Self::Unsolicited(rate) => TxOutcome::Ended(SingleEnd::Delivered {
                air: once(rate),
                response: SingleResponse::Unsolicited,
            }),
            Self::Acked(rate, ack) => TxOutcome::Ended(SingleEnd::Delivered {
                air: once(rate),
                response: SingleResponse::Ack(ack),
            }),
            Self::BlockAcked(rate, block_ack) => TxOutcome::Ended(SingleEnd::Delivered {
                air: once(rate),
                response: SingleResponse::BlockAck {
                    report: report(block_ack),
                    ack: block_ack.tx(),
                },
            }),
            Self::AckTimeout(rate) => TxOutcome::Ended(SingleEnd::AckTimeout(once(rate))),
            Self::CtsTimeout => TxOutcome::Ended(SingleEnd::CtsTimeout(None)),
            Self::Collision | Self::TimedOut => TxOutcome::Ended(SingleEnd::ContentionLimit(None)),
            Self::KeyRefused => TxOutcome::Indeterminate(IndeterminateCause::KeyRefused),
            Self::Cut | Self::Aborted => TxOutcome::Indeterminate(IndeterminateCause::Aborted),
        }
    }

    fn aggregate(self) -> (AggregateOutcome<Self::BlockAck, Self::Denial>, FrameSet) {
        // This device links no aggregate ([`NoAggregate`]): the book asks
        // this of no chain of it. The end is read as an aggregate's all
        // the same, and names no frame acknowledged.
        let outcome = match self {
            Self::BlockAcked(rate, ack) => TxOutcome::Ended(AggregateEnd::Delivered {
                air: once(rate),
                report: report(ack),
                ack,
            }),
            Self::Unsolicited(rate) | Self::Acked(rate, _) | Self::AckTimeout(rate) => {
                TxOutcome::Ended(AggregateEnd::AckTimeout(once(rate)))
            }
            Self::CtsTimeout => TxOutcome::Ended(AggregateEnd::CtsTimeout(None)),
            Self::Collision | Self::TimedOut => {
                TxOutcome::Ended(AggregateEnd::ContentionLimit(None))
            }
            Self::KeyRefused => TxOutcome::Indeterminate(IndeterminateCause::KeyRefused),
            Self::Cut | Self::Aborted => TxOutcome::Indeterminate(IndeterminateCause::Aborted),
        };
        (outcome, FrameSet::EMPTY)
    }
}

/// The BlockAck's window: its starting sequence number, the low twelve
/// bits of the captured word, as the earlier backend read it, and its
/// bitmap.
fn report(block_ack: MacHtAmpduCompletionObservation) -> BlockAckReport {
    BlockAckReport::new(
        SequenceNumber::ZERO.wrapping_add(block_ack.block_ack_starting_sequence()),
        block_ack.block_ack_bitmap(),
    )
}

/// What the program of a start solicits and its rate: what its end is
/// read by.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Awaited {
    rate: PhyRate,
    solicits: Solicits,
}

/// A queue's air: the chain value `C` the last start put on it.
#[derive(Clone, Copy)]
enum Air<C> {
    /// No chain.
    Free,
    /// The chain is on the queue, its end awaited.
    Sending { chain: C, awaited: Awaited },
    /// The chain ended, not yet settled.
    Ended {
        chain: C,
        observation: TxObservation,
    },
    /// The chain has no end to wait for: it stays until the MAC's reset
    /// ends it.
    UntilReset { chain: C },
}

/// What a lay leaves of its buffer for the start of a chain it heads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Laid<const BYTES: usize> {
    interface: MacInterface,
    psdu: TxPsdu<BYTES>,
}

/// The device's place for the MAC's opening: each queue's air, each
/// buffer's lay, the diagnostic of the last anomaly, and the queues' rights
/// of the opening, given back at its reset ([`TxAir::retire`]).
pub struct TxAir<C, const N: usize, const BYTES: usize> {
    queues: [Air<C>; TX_QUEUES],
    laid: [Laid<BYTES>; N],
    /// The last anomaly: a record for [`Self::anomaly`], which no
    /// transition reads.
    anomaly: Option<TxAnomalyRecord>,
    rights: TxQueues,
}

impl<C: Copy, const N: usize, const BYTES: usize> TxAir<C, N, BYTES> {
    /// The place, built in `place` from the opening's rights: every queue
    /// free. A buffer no lay wrote reads as an empty open frame of the
    /// station; no chain starts from one (the book's order).
    pub fn build(place: &mut MaybeUninit<Self>, rights: TxQueues) -> Occupied<'_, Self> {
        Occupied::fill(
            place,
            Self {
                queues: [Air::Free; TX_QUEUES],
                laid: [Laid {
                    interface: MacInterface::Station,
                    psdu: TxPsdu::of(Length::ZERO, TxMic::None),
                }; N],
                anomaly: None,
                rights,
            },
        )
    }

    /// The MAC's reset ended every queue's chain
    /// (`HW_WIFIMAC_RESET_TX_CHAIN_UNCHANGED_20261118`): a chain on a queue
    /// or held for the reset ends aborted, for its settlement; an ended one
    /// keeps what was observed.
    pub fn ended_by_reset(&mut self, reset: &TxStopReset) {
        let TxStopReset { .. } = reset;
        for air in &mut self.queues {
            if let Air::Sending { chain, .. } | Air::UntilReset { chain } = *air {
                *air = Air::Ended {
                    chain,
                    observation: TxObservation::Aborted,
                };
            }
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
pub struct TxDevice<'a, 'm, M, P, K, R, C, const N: usize, const BYTES: usize>
where
    M: MacPlacement,
    K: SettleCounter + ?Sized,
{
    /// The MAC.
    pub mac: &'a mut WifiMacHal<'m, M>,
    /// The installation.
    pub installation: &'a mut TxInstallation<N, BYTES>,
    /// The device's place.
    pub air: &'a mut TxAir<C, N, BYTES>,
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

/// The view of one queue: the device, lent, and the queue. Two words, for
/// the book asks each queue's at every poll.
pub struct TxView<'d, 'a, 'm, M, P, K, R, C, const N: usize, const BYTES: usize>
where
    M: MacPlacement,
    K: SettleCounter + ?Sized,
{
    device: &'d mut TxDevice<'a, 'm, M, P, K, R, C, N, BYTES>,
    queue: Index<TX_QUEUES>,
}

impl<M, P, K, R, C, const N: usize, const BYTES: usize> TxView<'_, '_, '_, M, P, K, R, C, N, BYTES>
where
    M: MacPlacement,
    K: SettleCounter + ?Sized,
{
    /// The queue as the MAC names it.
    fn mac_queue(&self) -> MacTxQueueIndex {
        self.queue.read(&MacTxQueueIndex::ALL)
    }

    /// The queue's air is `air` from now on.
    fn becomes(&mut self, air: Air<C>) {
        *self.queue.slot(&mut self.device.air.queues) = air;
    }

    /// The hardware did what it must not, as `observed`: the queue holds
    /// `chain` until the MAC's reset, the observation goes to the
    /// diagnostic, and the one who ends the port's life is told.
    fn held_until_reset(&mut self, chain: C, observed: TxAnomaly)
    where
        R: TxIndication,
    {
        self.becomes(Air::UntilReset { chain });
        self.device.air.anomaly = Some(TxAnomalyRecord {
            queue: self.queue,
            observed,
        });
        self.device.indication.raise();
    }
}

/// The view of a free queue.
pub struct TxFree<'d, 'a, 'm, M, P, K, R, C, const N: usize, const BYTES: usize>(
    TxView<'d, 'a, 'm, M, P, K, R, C, N, BYTES>,
)
where
    M: MacPlacement,
    K: SettleCounter + ?Sized;

/// A single linked at `head` with its plan, not yet started.
pub struct TxLinked<'d, 'a, 'm, M, P, K, R, C, S, const N: usize, const BYTES: usize>
where
    M: MacPlacement,
    K: SettleCounter + ?Sized,
{
    view: TxView<'d, 'a, 'm, M, P, K, R, C, N, BYTES>,
    head: Index<N>,
    plan: S,
}

/// Where a chain on the air stands.
#[derive(Clone, Copy)]
enum OnAirIs {
    /// Its end is awaited.
    Awaiting(Awaited),
    /// It has no end to wait for before the MAC's reset.
    UntilReset,
}

/// The view of a chain on the air, with the value its start carried.
pub struct TxOnAir<'d, 'a, 'm, M, P, K, R, C, const N: usize, const BYTES: usize>
where
    M: MacPlacement,
    K: SettleCounter + ?Sized,
{
    view: TxView<'d, 'a, 'm, M, P, K, R, C, N, BYTES>,
    chain: C,
    is: OnAirIs,
}

/// The view of an ended chain, with its value and what ended it.
pub struct TxEnded<'d, 'a, 'm, M, P, K, R, C, const N: usize, const BYTES: usize>
where
    M: MacPlacement,
    K: SettleCounter + ?Sized,
{
    view: TxView<'d, 'a, 'm, M, P, K, R, C, N, BYTES>,
    chain: C,
    observation: TxObservation,
}

impl<M, P, K, R, C, const N: usize, const BYTES: usize> DeviceTypes
    for TxDevice<'_, '_, M, P, K, R, C, N, BYTES>
where
    M: MacPlacement,
    K: SettleCounter + ?Sized,
{
    type Link<I: InterfaceRole> = TxLink<I>;
    type Observation = TxObservation;
}

impl<'a, 'm, M, P, K, R, C, S, const N: usize, const BYTES: usize>
    Device<N, BYTES, TX_QUEUES, C, S, NoAggregate> for TxDevice<'a, 'm, M, P, K, R, C, N, BYTES>
where
    M: MacPlacement,
    P: QueueProgram<S>,
    K: SettleCounter + ?Sized,
    R: TxIndication,
    C: Copy,
    S: Copy,
{
    type Free<'d>
        = TxFree<'d, 'a, 'm, M, P, K, R, C, N, BYTES>
    where
        Self: 'd;
    type OnAir<'d>
        = TxOnAir<'d, 'a, 'm, M, P, K, R, C, N, BYTES>
    where
        Self: 'd;
    type Ended<'d>
        = TxEnded<'d, 'a, 'm, M, P, K, R, C, N, BYTES>
    where
        Self: 'd;

    fn air_is(&self, hardware: Index<TX_QUEUES>) -> AirIs<C> {
        match *hardware.entry(&self.air.queues) {
            Air::Free => AirIs::Free,
            Air::Sending { chain, .. } | Air::UntilReset { chain } => AirIs::Sending(chain),
            Air::Ended { chain, .. } => AirIs::Ended(chain),
        }
    }

    fn air(
        &mut self,
        hardware: Index<TX_QUEUES>,
    ) -> AirNow<Self::Free<'_>, Self::OnAir<'_>, Self::Ended<'_>> {
        match *hardware.entry(&self.air.queues) {
            Air::Free => AirNow::Free(TxFree(TxView {
                device: self,
                queue: hardware,
            })),
            Air::Sending { chain, awaited } => AirNow::OnAir(TxOnAir {
                view: TxView {
                    device: self,
                    queue: hardware,
                },
                chain,
                is: OnAirIs::Awaiting(awaited),
            }),
            Air::UntilReset { chain } => AirNow::OnAir(TxOnAir {
                view: TxView {
                    device: self,
                    queue: hardware,
                },
                chain,
                is: OnAirIs::UntilReset,
            }),
            Air::Ended { chain, observation } => AirNow::Ended(TxEnded {
                view: TxView {
                    device: self,
                    queue: hardware,
                },
                chain,
                observation,
            }),
        }
    }

    fn lay<I: InterfaceRole>(
        &mut self,
        buffer: Index<N>,
        link: &TxLink<I>,
        write: impl FnOnce(&mut [u8]) -> Length<BYTES>,
    ) {
        let psdu = self.installation.lay(buffer, link.mic, write);
        *buffer.slot(&mut self.air.laid) = Laid {
            interface: interface(I::ROLE),
            psdu,
        };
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

impl<'d, 'a, 'm, M, P, K, R, C, S, const N: usize, const BYTES: usize> Free<N, C, S, NoAggregate>
    for TxFree<'d, 'a, 'm, M, P, K, R, C, N, BYTES>
where
    M: MacPlacement,
    P: QueueProgram<S>,
    K: SettleCounter + ?Sized,
    R: TxIndication,
    C: Copy,
    S: Copy,
{
    type Linked = TxLinked<'d, 'a, 'm, M, P, K, R, C, S, N, BYTES>;
    type OnAir = TxOnAir<'d, 'a, 'm, M, P, K, R, C, N, BYTES>;

    fn rewrite(&mut self, buffer: Index<N>, write: impl FnOnce(&mut [u8])) {
        // The descriptor's control word and the entry stay as the lay wrote
        // them: the MAC leaves them unchanged through a completion
        // (tasks/701, the singles' run of 2026-12-21: 0 of 320 completed
        // frames changed).
        write(self.0.device.installation.mpdu(buffer));
    }

    fn link_single(self, first: Index<N>, plan: &S) -> Self::Linked {
        let Self(view) = self;
        // A single of a non-HE PPDU: no HE container, no delimiters.
        view.device
            .installation
            .publish(first, TxPublication::default());
        view.device.installation.link(first, None);
        TxLinked {
            view,
            head: first,
            plan: *plan,
        }
    }

    fn link_aggregate(
        self,
        _first: Index<N>,
        _rest: impl Iterator<Item = Index<N>>,
        plan: &NoAggregate,
    ) -> Self::Linked {
        match *plan {}
    }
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

impl<'d, 'a, 'm, M, P, K, R, C, S, const N: usize, const BYTES: usize> Linked<C>
    for TxLinked<'d, 'a, 'm, M, P, K, R, C, S, N, BYTES>
where
    M: MacPlacement,
    P: QueueProgram<S>,
    K: SettleCounter + ?Sized,
    R: TxIndication,
    C: Copy,
{
    type OnAir = TxOnAir<'d, 'a, 'm, M, P, K, R, C, N, BYTES>;

    fn start<Caps: Ieee80211Capabilities>(
        self,
        chain: C,
        contention: Contention<Caps>,
        lifetime: RemainingLifetime,
    ) -> Self::OnAir {
        let Self {
            mut view,
            head,
            plan,
        } = self;
        let queue = view.mac_queue();
        let device = &mut *view.device;
        let laid = head.read(&device.air.laid);
        let Programmed {
            program,
            rate,
            solicits,
        } = device.program.single(
            &plan,
            TxFrame { psdu: laid.psdu },
            settings(contention, lifetime, laid.interface),
            device.powers,
        );
        device
            .mac
            .start_chain_tx(queue, device.installation.head(head), program);
        let awaited = Awaited { rate, solicits };
        view.becomes(Air::Sending { chain, awaited });
        TxOnAir {
            view,
            chain,
            is: OnAirIs::Awaiting(awaited),
        }
    }
}

/// What a completion is.
enum Read {
    /// An end of the contract.
    End(TxObservation),
    /// What the hardware must not give.
    Anomaly(TxAnomaly),
}

/// The completion `tx` of a start that solicited `solicits`, with the
/// BlockAck it captured when it solicited one: the status by its
/// dictionary, the detail by the dictionary the status chooses.
///
/// SOURCE: `BLOB_LMAC_TX_COMPLETE_STATUS_DISPATCH_20261221` and
/// `BLOB_LMAC_TX_COMPLETE_DETAIL_DISPATCH_20261221` (the model's
/// dictionaries); `TX_ERROR_DETAIL`'s `REFUSED_BEFORE_AIR_16` and `_24`,
/// which the vendor's branches send to the ACK timeout, are what the stand
/// saw for a frame the MAC refused before the air
/// (`HW_WIFIMAC_TX_ENTRY_REQUIRED_20261117`, tasks/158 runs 12 to 18):
/// never an ACK timeout, so never a retry, but an anomaly; 4/4 is the frame
/// the stop cut (`research/699`, P13).
fn read(
    tx: MacTxCompletionObservation,
    block_ack: Option<MacHtAmpduCompletionObservation>,
    awaited: Awaited,
) -> Read {
    let Awaited { rate, solicits } = awaited;
    let anomaly = Read::Anomaly(TxAnomaly::Completion(tx));
    let detail = U32::<8>::field::<0>(u32::from(tx.detail()));
    match tx.status() {
        MacTxCompletionStatus::Named(TxCompletionStatus::Success) => {
            Read::End(match (solicits, block_ack) {
                (Solicits::Nothing, _) => TxObservation::Unsolicited(rate),
                (Solicits::Ack, _) => TxObservation::Acked(rate, tx),
                (Solicits::BlockAck, Some(block_ack)) if block_ack.block_ack_received() => {
                    TxObservation::BlockAcked(rate, block_ack)
                }
                // The BlockAck words are not to be trusted without their bit
                // (the HAL's observation): no BlockAck answered.
                (Solicits::BlockAck, _) => TxObservation::AckTimeout(rate),
            })
        }
        MacTxCompletionStatus::Named(TxCompletionStatus::RtsError) => {
            match RtsErrorDetail::from_bits(detail) {
                Some(RtsErrorDetail::SecurityKeyIndexError) => Read::End(TxObservation::KeyRefused),
                Some(_) => Read::End(TxObservation::Collision),
                // The vendor only logs it: no handler ends the frame.
                None => anomaly,
            }
        }
        MacTxCompletionStatus::Named(TxCompletionStatus::CtsTimeout) => {
            Read::End(TxObservation::CtsTimeout)
        }
        MacTxCompletionStatus::Named(TxCompletionStatus::TxError) => {
            match TxErrorDetail::from_bits(detail) {
                Some(TxErrorDetail::CtsTimeout) => Read::End(TxObservation::CtsTimeout),
                Some(TxErrorDetail::AckTimeout) => Read::End(TxObservation::AckTimeout(rate)),
                Some(TxErrorDetail::Collision4) => Read::End(TxObservation::Cut),
                Some(
                    TxErrorDetail::Collision1
                    | TxErrorDetail::Collision3
                    | TxErrorDetail::Collision5,
                ) => Read::End(TxObservation::Collision),
                Some(TxErrorDetail::SecurityKeyIndexError) => Read::End(TxObservation::KeyRefused),
                Some(TxErrorDetail::RefusedBeforeAir16 | TxErrorDetail::RefusedBeforeAir24) => {
                    anomaly
                }
                None => Read::End(TxObservation::AckTimeout(rate)),
            }
        }
        MacTxCompletionStatus::Named(TxCompletionStatus::AckTimeout) => {
            Read::End(TxObservation::AckTimeout(rate))
        }
        MacTxCompletionStatus::Unnamed(_) => anomaly,
    }
}

impl<'d, 'a, 'm, M, P, K, R, C, const N: usize, const BYTES: usize> OnAir
    for TxOnAir<'d, 'a, 'm, M, P, K, R, C, N, BYTES>
where
    M: MacPlacement,
    K: SettleCounter + ?Sized,
    R: TxIndication,
    C: Copy,
{
    type Ended = TxEnded<'d, 'a, 'm, M, P, K, R, C, N, BYTES>;

    fn ended(self) -> Result<Self::Ended, Self> {
        let Self {
            mut view,
            chain,
            is,
        } = self;
        let OnAirIs::Awaiting(awaited) = is else {
            return Err(Self { view, chain, is });
        };
        let queue = view.mac_queue();
        let device = &mut *view.device;
        let taken = match awaited.solicits {
            Solicits::BlockAck => device
                .mac
                .take_block_ack_completion(queue)
                .map(|block_ack| (block_ack.tx(), Some(block_ack))),
            Solicits::Nothing | Solicits::Ack => {
                device.mac.take_tx_completion(queue).map(|tx| (tx, None))
            }
        };
        let read = match taken {
            Some((tx, block_ack)) => read(tx, block_ack, awaited),
            None => match device.mac.abort_tx_queue(
                queue,
                MacTxAbortCause::TimeoutEdge,
                device.counter,
                |_aborted| (),
            ) {
                MacTxAbortOutcome::Aborted(()) => Read::End(TxObservation::TimedOut),
                // No edge, or the chain went on the air: its completion
                // ends it.
                MacTxAbortOutcome::NoEdge | MacTxAbortOutcome::OnAir => {
                    return Err(Self { view, chain, is });
                }
            },
        };
        match read {
            Read::End(observation) => {
                view.becomes(Air::Ended { chain, observation });
                Ok(TxEnded {
                    view,
                    chain,
                    observation,
                })
            }
            Read::Anomaly(observed) => {
                view.held_until_reset(chain, observed);
                Err(Self {
                    view,
                    chain,
                    is: OnAirIs::UntilReset,
                })
            }
        }
    }
}

impl<'d, 'a, 'm, M, P, K, R, C, const N: usize, const BYTES: usize> Ended<C>
    for TxEnded<'d, 'a, 'm, M, P, K, R, C, N, BYTES>
where
    M: MacPlacement,
    K: SettleCounter + ?Sized,
    R: TxIndication,
    C: Copy,
{
    type Free = TxFree<'d, 'a, 'm, M, P, K, R, C, N, BYTES>;
    type Observation = TxObservation;

    fn settle(self) -> Result<Settled<Self::Free, C, TxObservation>, Self> {
        let Self {
            mut view,
            chain,
            observation,
        } = self;
        let queue = view.mac_queue();
        // A completed queue is detached; a timed-out one the abort
        // disabled, an aborted one the MAC's reset ended.
        let completed = !matches!(
            observation,
            TxObservation::TimedOut | TxObservation::Aborted
        );
        if completed && view.device.mac.detach_completed_tx(queue).is_err() {
            view.held_until_reset(chain, TxAnomaly::DetachStuck);
            return Err(Self {
                view,
                chain,
                observation,
            });
        }
        view.becomes(Air::Free);
        Ok(Settled {
            free: TxFree(view),
            chain,
            observation,
        })
    }
}
