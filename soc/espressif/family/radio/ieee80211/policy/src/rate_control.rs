//! The Espressif station's transmit rate control: the per-association
//! schedule selection and its adaptation, recovered from the pinned
//! ESP32-S31 `libpp.a[trc.o]`.
//!
//! The controller walks the schedule arenas of [`crate::rate_schedule`]: it
//! selects the association's schedules (`rcUpdatePhyMode`), lowers the
//! ordinary schedule under retry pressure (`rcTxUpdatePer`), moves the
//! independent A-MPDU schedule from BlockAck windows
//! (`rcUpdateTxDoneAmpdu2`), filters ACK SNR (`rcUpdateAckSnr`) and selects
//! the beamforming report rate (`trc_set_bf_report_rate`). It holds values
//! only: its callers turn selected records into admitted PHY rates, and the
//! backend receives each attempt's rate.

use core::cmp::Ordering;
use core::marker::PhantomData;
use core::num::{NonZeroU16, NonZeroU32};

use crate::rate_record::{
    RateCode, RateScheduleKind, RateScheduleRecordState, RateScheduleRef, RecordIndex,
};
use crate::rate_schedule::{schedule_attempts, schedule_state};
use crate::retry_ladder::ordinary_retry_rate;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Set;
use oer_portable_values_power::Snr;
use oer_protocols_ieee80211_contracts_lower_mac::{
    Band, Ieee80211Capabilities, LinkMetric, RateSupport, RetryPlan, RetryStage, SoundingReport,
    Width,
};
use oer_protocols_ieee80211_core_upper_mac::phy_mode::PeerFormat;
use oer_protocols_ieee80211_core_upper_mac::rate_control::{
    BlockAckTally, MpduOutcome, NegotiatedLegacyRates, RateControl, RatePeer,
};
use oer_protocols_ieee80211_wire::{
    channel::ChannelWidth,
    he::{HeDcmConstellation, HeMcsNssSupport},
    ht::HtPeerCapabilities,
    phy::{
        Dcm, FecCoding, HeGiLtf, HeMcs, HeRate, HtGuardInterval, HtMcs, HtRate, LegacyRate,
        PhyRate, PpduBandwidth,
    },
};

impl RateScheduleState {
    fn of(reference: RateScheduleRef, standing: Standing) -> Self {
        Self {
            reference,
            retry_limit: schedule_state(reference).retry_limit,
            standing,
        }
    }
}

/// Instruction-evidenced fields of one 12-byte rate schedule record.
///
/// The remaining bytes select the actual PHY rate and retry sequence. They
/// are outside this reviewed projection; only the mutable schedule state used
/// by TX completion is owned here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RateScheduleState {
    pub reference: RateScheduleRef,
    pub retry_limit: u8,
    pub standing: Standing,
}

/// How the current record was come to: bit 0 of the record's octet 11, which no
/// record of an arena has set.
///
/// SOURCE(esp32s31): `libpp[trc.o]::rcUpSched+0x26..+0x2e` sets it in the faster
/// record that it goes to; `rcClearCurSched` and `rcUpdateRate+0x21e` clear it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Standing {
    Settled,
    /// A faster record that is tried.
    Trial,
}

/// A share of what was sent, in 128 parts: the vendor's Q7.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[repr(transparent)]
pub struct SuccessShare(u8);

impl SuccessShare {
    /// Nothing; the vendor's word for a share that was never evaluated too.
    pub const NONE: Self = Self(0);
    /// All of it.
    pub const ALL: Self = Self(128);

    /// `parts` of 128.
    pub const fn of_parts(parts: u8) -> Self {
        Self(parts)
    }

    /// Its parts of 128.
    pub const fn parts(self) -> u8 {
        self.0
    }

    /// This share less `margin`, and nothing below nothing.
    const fn less(self, margin: Self) -> Self {
        Self(self.0.saturating_sub(margin.0))
    }
}

/// Rust-owned two-sample ACK-SNR filter used by transmit rate control.
///
/// The vendor's sentinel `0x7f` is no measurement: both of its bytes begin at it,
/// which is none here, and a sample of it leaves the state unchanged. The two
/// rounding rules differ:
///
/// - the midpoint uses an arithmetic right shift, and therefore rounds a
///   negative odd sum toward negative infinity;
/// - the weighted average uses signed division, and therefore truncates
///   toward zero.
///
/// SOURCE(esp32s31): complete `libpp[trc.o]::rcUpdateAckSnr` (`0x42`
/// bytes). The body has no MMIO, callback or global-state access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AckSnrFilter {
    /// No sample came yet.
    Empty,
    /// The latest sample, and the filtered value, which every sample moves.
    Fed { latest: Snr, filtered: Snr },
}

impl AckSnrFilter {
    /// The vendor's sentinel.
    pub const UNMEASURED: Snr = Snr::new(0x7f);

    pub const fn new() -> Self {
        Self::Empty
    }

    /// Consume one already decoded signed ACK-SNR sample.
    pub fn update(&mut self, sample: Snr) {
        if sample == Self::UNMEASURED {
            return;
        }
        let filtered = match *self {
            // The vendor's midpoint without a sample before.
            Self::Empty => Snr::new(0),
            Self::Fed { latest, filtered } => {
                let (latest, sample) = (latest.db(), sample.db());
                // The floor of the mean (`rcUpdateAckSnr`, `srai a4, a5, 1`),
                // which lies between the two.
                let midpoint = (latest >> 1)
                    .wrapping_add(sample >> 1)
                    .wrapping_add(latest & sample & 1);
                // A weighted mean of two octets is one: the vendor's byte store
                // (`rcUpdateAckSnr`, `sb a5, 1(a0)`) loses nothing.
                let mean = i32::from(filtered.db())
                    .saturating_mul(3)
                    .saturating_add(i32::from(midpoint))
                    / 4;
                Snr::new(
                    oer_portable_values_bounded::bits::U8::<8>::field_u32::<0>(
                        mean.cast_unsigned(),
                    )
                    .get()
                    .cast_signed(),
                )
            }
        };
        *self = Self::Fed {
            latest: sample,
            filtered,
        };
    }

    pub const fn latest(self) -> Option<Snr> {
        match self {
            Self::Empty => None,
            Self::Fed { latest, .. } => Some(latest),
        }
    }

    pub const fn filtered(self) -> Option<Snr> {
        match self {
            Self::Empty => None,
            Self::Fed { filtered, .. } => Some(filtered),
        }
    }
}

impl Default for AckSnrFilter {
    fn default() -> Self {
        Self::new()
    }
}

/// When something was done last, if it ever was.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Last {
    Never,
    At(Instant),
}

impl Last {
    /// Whether more than `span` passed since; what never was is long ago.
    fn is_past(self, span: Duration, now: Instant) -> bool {
        match self {
            Self::Never => true,
            Self::At(at) => span < now.saturating_duration_since(at),
        }
    }
}

/// The share that the evaluations have found of the current record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Judged {
    /// None since the record was taken.
    Unjudged,
    Share(SuccessShare),
}

/// The rate of frames sent alone: the vendor's controller of one peer.
///
/// What an exchange's end does to it is `rcTxUpdatePer` ([`Self::update_tx_per`]);
/// what the ends together say is `rcUpdateRate` ([`Self::evaluate`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RateControlState {
    pub retry_pressure: u8,
    /// The exchanges since the last evaluation, and their transmissions, a
    /// failed one counted for one more: the vendor's `rc+48` and `rc+44`.
    pub exchanges: u32,
    pub transmissions: u32,
    /// The ends since then (`rc+64`).
    pub completed: u32,
    /// `rc+30`.
    pub judged: Judged,
    /// The evaluations made: a settled record is judged at every fourth.
    pub evaluations: u32,
    pub evaluated: Last,
    pub raised: Last,
    pub lowered: Last,
    /// How long after a raise the next may come. The aggregates' walk has the
    /// same wait (`rc+96`).
    pub raise_after: Duration,
    pub current_schedule: RateScheduleState,
    /// The fastest record the peer takes.
    pub fastest: RecordIndex,
    /// The slowest record the walk reaches: the vendor's legacy table at its
    /// greatest index.
    pub floor_schedule: RateScheduleRef,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScheduleSelection {
    Unchanged,
    Selected(RateScheduleRef),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxPerUpdate {
    pub schedule: ScheduleSelection,
}

/// Whether an evaluation walked the records, up or down. A walk up from the fastest record is one
/// too, though the record stays: what was counted is forgotten, and the vendor chooses the report anew.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Walk {
    Stands,
    Walked,
}

/// Result of one Rust-owned A-MPDU BlockAck rate-control observation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AmpduRateDecision {
    /// The vendor-sized observation window is not complete yet.
    Accumulating,
    /// One complete window was evaluated without changing its rate.
    Retain {
        raw_success_ratio: SuccessShare,
        filtered_success_ratio: SuccessShare,
    },
    /// Select the preceding (faster) record in the same schedule arena.
    Promote {
        from: RateScheduleRef,
        to: RateScheduleRef,
        raw_success_ratio: SuccessShare,
        filtered_success_ratio: SuccessShare,
    },
    /// Select the following (slower) record in the same schedule arena.
    Lower {
        from: RateScheduleRef,
        to: RateScheduleRef,
        raw_success_ratio: SuccessShare,
        filtered_success_ratio: SuccessShare,
    },
}

/// Independent rate state used by the vendor A-MPDU schedule getter.
///
/// This is intentionally not folded into [`RateControlState`]:
/// `rcGetAmpduSched` reads a separate rate byte, while `rcGetSched` reads the
/// ordinary current schedule pointer. Complete
/// `libpp.a[trc.o]::rcUpdateTxDoneAmpdu2` updates the former without
/// moving the latter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AmpduRateControlState {
    current_schedule: RateScheduleRef,
    /// The fastest record the peer takes.
    fastest: RecordIndex,
    attempted_mpdu: u32,
    acknowledged_mpdu: u32,
    evaluated: Last,
    lowered: Last,
    raised: Last,
    raw_success_ratio: SuccessShare,
    filtered_success_ratio: SuccessShare,
    evaluation_count: u32,
    promotion_probe: bool,
}

impl AmpduRateControlState {
    const COUNTER_RESCALE_LIMIT: u32 = 0x0200_0000;
    const EVALUATION_MPDU: u32 = 500;
    /// `rcUpdateTxDoneAmpdu2+0x192`, `0x1869f`: evaluated past it.
    const EVALUATION: Duration = Duration::from_micros(99_999);
    const LOWER_HOLDOFF: Duration = Duration::from_micros(100_000);
    const VENDOR_AMPDU_FLOOR_INDEX: RecordIndex = RecordIndex::constant::<8>();

    const fn new(initial: RateScheduleRef, fastest: RecordIndex) -> Self {
        Self {
            current_schedule: initial,
            fastest,
            attempted_mpdu: 0,
            acknowledged_mpdu: 0,
            evaluated: Last::Never,
            lowered: Last::Never,
            raised: Last::Never,
            raw_success_ratio: SuccessShare::NONE,
            filtered_success_ratio: SuccessShare::NONE,
            evaluation_count: 0,
            promotion_probe: false,
        }
    }

    pub const fn current_schedule(&self) -> RateScheduleRef {
        self.current_schedule
    }

    pub const fn raw_success_ratio(&self) -> Option<SuccessShare> {
        if self.evaluation_count == 0 {
            None
        } else {
            Some(self.raw_success_ratio)
        }
    }

    pub const fn filtered_success_ratio(&self) -> Option<SuccessShare> {
        if self.evaluation_count == 0 {
            None
        } else {
            Some(self.filtered_success_ratio)
        }
    }

    /// Consume one or more completed hardware A-MPDU attempts.
    ///
    /// Ratios use the blob's Q7 scale: 128 is a completely acknowledged
    /// window. `raise_after` is the wait that this walk shares with that of the
    /// frames sent alone ([`RateControlState::raise_after`]).
    ///
    /// This ports the complete scalar window/filter/adjacent-rate suffix at
    /// `rcUpdateTxDoneAmpdu2+0xb0..+0x2e4`. The earlier vendor-result layout
    /// decoder and the floor-index branch that also changes per-TID aggregate
    /// state remain outside this value API.
    pub fn observe_block_ack(
        &mut self,
        now: Instant,
        tally: BlockAckTally,
        filtered_ack_snr: Option<Snr>,
        raise_after: &mut Duration,
    ) -> AmpduRateDecision {
        let positive = NonZeroU32::from(tally.attempted());
        let acknowledged_mpdu = u32::from(tally.acknowledged());
        if self.acknowledged_mpdu.wrapping_add(acknowledged_mpdu) >= Self::COUNTER_RESCALE_LIMIT {
            self.attempted_mpdu >>= 1;
            self.acknowledged_mpdu >>= 1;
        }
        // Keep the input's nonzero witness through division. Accumulating
        // windows hold fewer than EVALUATION_MPDU (500) frames, and an input
        // holds at most u16::MAX: this sum cannot saturate a u32.
        let accumulated = positive.saturating_add(self.attempted_mpdu);
        self.attempted_mpdu = accumulated.get();
        self.acknowledged_mpdu = self.acknowledged_mpdu.wrapping_add(acknowledged_mpdu);

        if self.attempted_mpdu < Self::EVALUATION_MPDU
            && !self.evaluated.is_past(Self::EVALUATION, now)
        {
            return AmpduRateDecision::Accumulating;
        }

        // `rcUpdateTxDoneAmpdu2+0x1b2`, `andi a3, a5, 255`.
        let raw = oer_portable_values_bounded::bits::U8::<8>::field_u32::<0>(
            (self.acknowledged_mpdu << 7) / accumulated,
        )
        .get();
        let rate = schedule_state(self.current_schedule).rate;
        let down_threshold = ampdu_down_threshold(rate, filtered_ack_snr);
        let previous_filtered = self.filtered_success_ratio;
        let filtered = if previous_filtered == SuccessShare::NONE {
            // `rcUpdateTxDoneAmpdu2+0x1fe`, `andi a4, a0, 255`.
            let initial = oer_portable_values_bounded::bits::U8::<8>::field_u32::<0>(
                u32::from(down_threshold.parts())
                    .saturating_mul(3)
                    .saturating_add(128)
                    >> 2,
            )
            .get();
            if initial >= raw {
                initial
            } else {
                // A mean of two octets (`+0x210`, `srai a0, a0, 1`).
                initial.midpoint(raw)
            }
        } else {
            // A weighted mean of two octets is one: the vendor's byte store
            // (`+0x1cc`, `sb s1, 32(s0)`) loses nothing.
            oer_portable_values_bounded::bits::U8::<8>::field_u32::<0>(
                u32::from(previous_filtered.parts())
                    .saturating_mul(3)
                    .saturating_add(u32::from(raw))
                    >> 2,
            )
            .get()
        };

        let raw_success_ratio = SuccessShare(raw);
        let filtered_success_ratio = SuccessShare(filtered);
        self.evaluated = Last::At(now);
        self.raw_success_ratio = raw_success_ratio;
        self.filtered_success_ratio = filtered_success_ratio;
        self.evaluation_count = self.evaluation_count.wrapping_add(1);
        self.attempted_mpdu = 0;
        self.acknowledged_mpdu = 0;

        if filtered_success_ratio < down_threshold && previous_filtered < down_threshold {
            if self.promotion_probe {
                trial_failed(raise_after);
            }
            if self.lowered.is_past(Self::LOWER_HOLDOFF, now)
                && self.current_schedule.index() < Self::VENDOR_AMPDU_FLOOR_INDEX
            {
                let from = self.current_schedule;
                if let Some(to) = crate::rate_schedule::slower(from) {
                    self.current_schedule = to;
                    self.lowered = Last::At(now);
                    self.clear_after_schedule_change(raise_after);
                    return AmpduRateDecision::Lower {
                        from,
                        to,
                        raw_success_ratio,
                        filtered_success_ratio,
                    };
                }
            }
            return AmpduRateDecision::Retain {
                raw_success_ratio,
                filtered_success_ratio,
            };
        }

        if self.promotion_probe {
            self.promotion_probe = false;
            *raise_after = RAISE_AFTER;
            return AmpduRateDecision::Retain {
                raw_success_ratio,
                filtered_success_ratio,
            };
        }

        let up_threshold = ampdu_up_threshold(rate, filtered_ack_snr);
        if self.fastest < self.current_schedule.index()
            && up_threshold < filtered_success_ratio
            && up_threshold < previous_filtered
            && self.raised.is_past(*raise_after, now)
        {
            let from = self.current_schedule;
            if let Some(to) = crate::rate_schedule::faster(from) {
                self.current_schedule = to;
                self.raised = Last::At(now);
                self.promotion_probe = true;
                self.clear_after_schedule_change(raise_after);
                return AmpduRateDecision::Promote {
                    from,
                    to,
                    raw_success_ratio,
                    filtered_success_ratio,
                };
            }
        }

        AmpduRateDecision::Retain {
            raw_success_ratio,
            filtered_success_ratio,
        }
    }

    fn clear_after_schedule_change(&mut self, raise_after: &mut Duration) {
        *raise_after = RAISE_AFTER;
        self.attempted_mpdu = 0;
        self.acknowledged_mpdu = 0;
        self.raw_success_ratio = SuccessShare::NONE;
        self.filtered_success_ratio = SuccessShare::NONE;
        self.evaluation_count = 0;
    }
}

/// The wait after a raise, while no trial has failed.
const RAISE_AFTER: Duration = Duration::from_micros(500_000);
/// A wait up to this is doubled by a trial that failed, so the longest is 4 s.
///
/// SOURCE(esp32s31): `libpp[trc.o]::rcUpdateRate+0x16a..+0x178`, and the same of
/// the same word in `rcUpdateTxDoneAmpdu2+0x22c..+0x23a`: `0x3d08ff`.
const DOUBLED_UP_TO: Duration = Duration::from_micros(3_999_999);

/// A faster record was tried and is no better: the next trial waits twice as long.
fn trial_failed(raise_after: &mut Duration) {
    if *raise_after <= DOUBLED_UP_TO {
        *raise_after = raise_after.saturating_mul(2);
    }
}

/// What the ACK's SNR has above the need of the rate, as the part of the share
/// that a threshold gives back for it; nothing without a sample.
///
/// **An SNR below zero is above no need**, a departure from the vendor by the
/// owner's word of 2026-12-26: he stores a signed octet
/// (`libpp[trc.o]::rcUpdateTxDone+0x4a..+0x4c`, before `rcUpdateAckSnr`), loads it
/// without its sign (`TRC_PER_IS_GOOD+0xa`, `rcUpdateRate+0x144`, both `lbu`) and
/// compares it so, and -1 dB is 255, far above every need.
///
/// SOURCE(esp32s31): complete `libpp[trc.o]::rssi_margin`, its table of 36 codes.
const fn rssi_margin(rate: RateCode, filtered_ack_snr: Option<Snr>) -> SuccessShare {
    let need = match rate.get() {
        0x0b | 0x10 | 0x1a => 8,
        0x0f => 9,
        0x00 | 0x01 | 0x05 => 10,
        0x02 | 0x06 | 0x0a | 0x11 | 0x1b => 11,
        0x0e | 0x12 | 0x1c => 13,
        0x03 | 0x07 => 14,
        0x09 | 0x13 | 0x1d => 16,
        0x0d | 0x14 | 0x1e => 21,
        0x08 | 0x15 | 0x1f => 26,
        0x0c | 0x16 | 0x20 => 29,
        0x17 | 0x21 => 33,
        0x18 | 0x22 => 36,
        0x19 | 0x23 => 41,
        _ => return SuccessShare::NONE,
    };
    let over = match filtered_ack_snr {
        Some(snr) if snr.db() > need => snr.db().saturating_sub(need).cast_unsigned(),
        Some(_) | None => 0,
    };
    // `rssi_margin+0x38..+0x44`: the product's low octet (`andi a5, a5, 255`).
    let scaled = (over >> 1).wrapping_mul(3);
    SuccessShare(if scaled > 32 { 32 } else { scaled })
}

const fn ampdu_up_threshold(rate: RateCode, filtered_ack_snr: Option<Snr>) -> SuccessShare {
    let margin = rssi_margin(rate, filtered_ack_snr);
    match rate.get() {
        0x10..=0x12 => SuccessShare(111).less(margin),
        0x13 => SuccessShare(116).less(margin),
        0x14..=0x19 | 0x21..=0x23 => SuccessShare(121).less(margin),
        _ => SuccessShare(121),
    }
}

const fn ampdu_down_threshold(rate: RateCode, filtered_ack_snr: Option<Snr>) -> SuccessShare {
    let margin = rssi_margin(rate, filtered_ack_snr);
    match rate.get() {
        0x10 => SuccessShare(105).less(margin),
        0x11 => SuccessShare(106).less(margin),
        0x12 => SuccessShare(107).less(margin),
        0x13 => SuccessShare(108).less(margin),
        0x14 => SuccessShare(109).less(margin),
        0x15 | 0x17 => SuccessShare(115).less(margin),
        0x16 | 0x18..=0x19 | 0x21..=0x23 => SuccessShare(114).less(margin),
        _ => SuccessShare(114),
    }
}

/// The aggregates' record of a link that has evaluated one, and when it did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Aggregates {
    pub evaluated: Instant,
    pub schedule: RateScheduleRef,
}

impl RateControlState {
    const COUNTER_RESCALE_LIMIT: u32 = 0x0200_0000;
    /// An evaluation takes more ends than these, and more time than this has
    /// to be over (`rcUpdateRate+0x2a..+0x46`: 99, and `0x1e847`).
    const EVALUATION_ENDS: u32 = 99;
    const EVALUATION: Duration = Duration::from_micros(124_999);
    /// A record is lowered this long after it was raised or lowered
    /// (`rcUpdateRate+0x186..+0x190`, `0x1e848`).
    const LOWER_HOLDOFF: Duration = Duration::from_micros(125_000);

    /// The controller of a link that begins at `current`.
    pub fn new(
        current: RateScheduleRef,
        fastest: RecordIndex,
        floor_schedule: RateScheduleRef,
    ) -> Self {
        Self {
            retry_pressure: 0,
            exchanges: 0,
            transmissions: 0,
            completed: 0,
            judged: Judged::Unjudged,
            evaluations: 0,
            evaluated: Last::Never,
            raised: Last::Never,
            lowered: Last::Never,
            raise_after: RAISE_AFTER,
            current_schedule: RateScheduleState::of(current, Standing::Settled),
            fastest,
            floor_schedule,
        }
    }

    /// The end of an exchange with `retries` at `now`, by the scalar state
    /// transition of the pinned `libpp[trc.o]::rcTxUpdatePer` body.
    ///
    /// Arithmetic intentionally follows the RISC-V body: the per-result
    /// penalty is truncated to a byte before it is accumulated, retry pressure
    /// is a wrapping byte, and large counters are halved together.
    pub fn update_tx_per(&mut self, now: Instant, retries: u32) -> TxPerUpdate {
        // `rcUpdateTxDone+0x24..+0x2a`.
        self.completed = self.completed.wrapping_add(1);
        let limit = self.current_schedule.retry_limit;
        let penalty = match u8::try_from(retries) {
            // `rcTxUpdatePer+0x14`, `andi a5, a5, 255`.
            Ok(retries) if retries <= limit => retries.wrapping_add(1),
            _ => limit.wrapping_add(2),
        };

        if self.exchanges.wrapping_add(1) >= Self::COUNTER_RESCALE_LIMIT {
            self.exchanges >>= 1;
            self.transmissions >>= 1;
        }
        self.exchanges = self.exchanges.wrapping_add(1);
        self.transmissions = self.transmissions.wrapping_add(u32::from(penalty));

        match retries {
            0..=2 => self.retry_pressure = 0,
            3..=4 => {}
            5..=7 => self.retry_pressure = self.retry_pressure.wrapping_add(1),
            _ => self.retry_pressure = self.retry_pressure.wrapping_add(2),
        }

        if self.retry_pressure <= 6 {
            return TxPerUpdate {
                schedule: ScheduleSelection::Unchanged,
            };
        }
        self.lower(now);
        TxPerUpdate {
            schedule: ScheduleSelection::Selected(self.current_schedule.reference),
        }
    }

    /// What the ends since the last evaluation say of the record: `rcUpdateRate`.
    ///
    /// - An evaluation takes a hundred ends and an eighth of a second. While it is
    ///   not due, the record is the aggregates' ([`Self::follow`]).
    /// - The share of the transmissions that succeeded is averaged with the one
    ///   before. The first of a record is held against a start value and moves
    ///   nothing.
    /// - **Up**, one record, as a trial: the share is good
    ///   ([`Self::is_good`]) and the wait since the last raise is over.
    /// - A trial is judged each time, and a settled record at every fourth
    ///   evaluation: at its threshold a trial is settled; below it a trial's wait
    ///   doubles, and the record goes **down** by one, unless it moved within the
    ///   last eighth of a second.
    ///
    /// Where ours departs from the vendor:
    ///
    /// - It is asked at an exchange's end, and the vendor asks as he picks the
    ///   next frame's schedule (`rcGetSched+0x4a`). Behind a pause the vendor's
    ///   verdict has the pause in it, and ours was made before it.
    /// - Each peer counts its own evaluations; the vendor has one count for all
    ///   (the owner's word, 2026-12-26).
    ///
    /// SOURCE(esp32s31): complete `libpp[trc.o]::rcUpdateRate`, but for the two rates of
    /// Espressif's Long Range and the flag `rc+135` that guards them, which no
    /// link of ours has.
    pub fn evaluate(
        &mut self,
        now: Instant,
        filtered_ack_snr: Option<Snr>,
        aggregates: Option<Aggregates>,
    ) -> Walk {
        if self.completed <= Self::EVALUATION_ENDS || !self.evaluated.is_past(Self::EVALUATION, now)
        {
            if let Some(aggregates) = aggregates {
                self.follow(aggregates);
            }
            return Walk::Stands;
        }
        // `rcUpdateRate+0xd4..+0xfe`: at most 128, since an exchange has a
        // transmission.
        let parts = self
            .exchanges
            .wrapping_shl(7)
            .checked_div(self.transmissions)
            .unwrap_or(0);
        let share = oer_portable_values_bounded::bits::U8::<8>::field_u32::<0>(parts).get();
        self.evaluated = Last::At(now);
        self.evaluations = self.evaluations.wrapping_add(1);
        let state = schedule_state(self.current_schedule.reference);
        let walk = match self.judged {
            Judged::Unjudged => {
                // `+0x1ba..+0x1e0`.
                let start = oer_portable_values_bounded::bits::U8::<8>::field_u32::<0>(
                    u32::from(state.threshold.parts())
                        .saturating_mul(3)
                        .saturating_add(128)
                        >> 2,
                )
                .get();
                self.judged = Judged::Share(SuccessShare(if start < share {
                    start.midpoint(share)
                } else {
                    start
                }));
                Walk::Stands
            }
            Judged::Share(before) => {
                let share = SuccessShare(before.parts().midpoint(share));
                self.judged = Judged::Share(share);
                self.judge(now, share, state, filtered_ack_snr)
            }
        };
        self.exchanges = 0;
        self.transmissions = 0;
        self.completed = 0;
        walk
    }

    /// Move the record by its `share`.
    fn judge(
        &mut self,
        now: Instant,
        share: SuccessShare,
        state: RateScheduleRecordState,
        filtered_ack_snr: Option<Snr>,
    ) -> Walk {
        if is_good(state, share, filtered_ack_snr) && self.raised.is_past(self.raise_after, now) {
            self.raise(now);
            return Walk::Walked;
        }
        let trial = self.current_schedule.standing == Standing::Trial;
        if !trial && !self.evaluations.is_multiple_of(4) {
            return Walk::Stands;
        }
        // `+0x140..+0x160`: half of what a good signal gives back.
        let margin = SuccessShare(rssi_margin(state.rate, filtered_ack_snr).parts() >> 1);
        if share >= state.threshold.less(margin) {
            if trial {
                self.current_schedule.standing = Standing::Settled;
                self.raise_after = RAISE_AFTER;
            }
            return Walk::Stands;
        }
        if trial {
            trial_failed(&mut self.raise_after);
        }
        if self.lowered.is_past(Self::LOWER_HOLDOFF, now)
            && self.raised.is_past(Self::LOWER_HOLDOFF, now)
        {
            self.lower(now);
            return Walk::Walked;
        }
        Walk::Stands
    }

    /// Take the aggregates' record, unless their evaluation lies within an eighth
    /// of a second behind ours: theirs is of this link too, and newer or the only
    /// one that goes on.
    ///
    /// SOURCE(esp32s31): `libpp[trc.o]::rcUpdateRate+0x4a..+0xd2`. The vendor subtracts the
    /// two words, so an evaluation before ours counts as one long behind it.
    fn follow(&mut self, aggregates: Aggregates) {
        if let Last::At(ours) = self.evaluated
            && let Some(behind) = aggregates.evaluated.checked_duration_since(ours)
            && behind <= Self::EVALUATION
        {
            return;
        }
        let before = self.current_schedule.reference.index();
        self.clear();
        self.current_schedule = RateScheduleState::of(aggregates.schedule, Standing::Settled);
        self.evaluated = Last::At(aggregates.evaluated);
        let after = aggregates.schedule.index();
        match before.cmp(&after) {
            Ordering::Less => self.lowered = self.evaluated,
            Ordering::Greater => self.raised = self.evaluated,
            Ordering::Equal => {}
        }
    }

    /// `rcUpSched`: the faster record as a trial, where the peer takes one. What
    /// was counted is forgotten either way.
    fn raise(&mut self, now: Instant) {
        self.clear();
        let current = self.current_schedule.reference;
        if self.fastest < current.index()
            && let Some(faster) = crate::rate_schedule::faster(current)
        {
            self.current_schedule = RateScheduleState::of(faster, Standing::Trial);
            self.raised = Last::At(now);
        }
    }

    /// `rcLowerSched+0x14..+0x2c` and `+0x62`: the next record while its index is
    /// no greater than the maximum, or the legacy table's at the maximum. Both are
    /// of the floor's arena.
    fn lower(&mut self, now: Instant) {
        self.clear();
        self.current_schedule = RateScheduleState::of(
            crate::rate_schedule::lowered_toward(
                self.current_schedule.reference,
                self.floor_schedule,
            ),
            Standing::Settled,
        );
        self.lowered = Last::At(now);
    }

    /// Exact scalar part of `rcClearCurSched`.
    fn clear(&mut self) {
        self.current_schedule.standing = Standing::Settled;
        self.raise_after = RAISE_AFTER;
        self.transmissions = 0;
        self.exchanges = 0;
        self.completed = 0;
        self.judged = Judged::Unjudged;
        self.retry_pressure = 0;
    }
}

/// Whether `share` is good enough for a faster record.
///
/// SOURCE(esp32s31): complete `libpp[trc.o]::TRC_PER_IS_GOOD`.
pub fn is_good(
    state: RateScheduleRecordState,
    share: SuccessShare,
    filtered_ack_snr: Option<Snr>,
) -> bool {
    let margin = rssi_margin(state.rate, filtered_ack_snr);
    let above = |parts: u8| SuccessShare(parts).less(margin).parts() < share.parts();
    match state.threshold.parts() {
        0 => above(90),
        1..=64 => above(100),
        threshold => above(100) && above(threshold.saturating_add(2)),
    }
}

/// Recovered PHY-family discriminator stored in a rate-control record, and
/// its rate-code callbacks: the Espressif family's policy data.
pub(crate) use crate::rate_schedule::RateIndexMap;
#[cfg(test)]
use crate::rate_schedule::rate_to_schedule_index;

/// Protocol-level PHY family used to create one associated STA rate context.
///
/// The blob has four internal HT/HE variants (numeric values 2 through 5),
/// but complete `rcUpdatePhyMode` applies the same schedule policy to all of
/// them. The open owner therefore does not expose those unowned numeric ABI
/// tags.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaRateControlPhy {
    Dot11B,
    Dot11G,
    Ht,
    He,
    Lora,
}

/// Exact HE peer capabilities consumed by the low-link-metric report branch.
///
/// SOURCE(esp32s31): complete `libnet80211[wl_cnx.o]::ic_set_sta` copies
/// `!node[0x35c].bit(10)` and `node[0x348].bits(4:3)` into the scalar TRC
/// input. Complete `ieee80211_parse_heopr` names the former source
/// `ER-SU-Disable`; complete `ieee80211_parse_hecap` names the latter
/// `dcm rx constellation`. Complete
/// `libpp[if_hwctrl.o]::ic_set_trc` stores those values at vendor
/// record offsets `0x8f` and `0x90`, where `libpp[trc.o]::trc_set_bf_report_rate` tests
/// them for nonzero. He does not ask for the last one.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HeLowMetricReportFeatures {
    pub dcm_receive: DcmReceive,
    pub extended_range_single_user_permitted: bool,
    pub ofdm_6m: Ofdm6M,
}

/// Whether OFDM at 6 Mb/s is among the peer's rates.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Ofdm6M {
    #[default]
    Supported,
    Unsupported,
}

/// Whether the peer receives DCM (its HE capabilities' DCM Max
/// Constellation Rx).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DcmReceive {
    #[default]
    Unsupported,
    Supported,
}

/// Whether the association is an infrastructure one or peer to peer: the
/// vendor policy keeps P2P schedules of its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Peering {
    Infrastructure,
    PeerToPeer,
}

impl Peering {
    const fn is_p2p(self) -> bool {
        matches!(self, Self::PeerToPeer)
    }
}

/// Whether the peer's vendor LR rate list holds at least one local rate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LongRangeRates {
    Absent,
    Present,
}

impl LongRangeRates {
    const fn present(self) -> bool {
        matches!(self, Self::Present)
    }
}

/// Which family an HT-class schedule comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HtFamily {
    Ht,
    He,
}

/// Highest peer rate supplied to the association-time vendor rate policy.
///
/// The scalar is deliberately private: the values consumed by
/// `rcGetHighestRateIdx` are data rates in half-megabit units, not PHY rate
/// bytes or MCS indices. Constructors keep that temporary blob convention out
/// of the application and make the negotiated capability family explicit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaRateControlPeerHighestRate(u32);

impl StaRateControlPeerHighestRate {
    /// Construct the one-spatial-stream HE20 maximum selected from the peer's
    /// negotiated HE RX MCS/NSS map.
    ///
    /// A peer maximum above MCS 9 takes the MCS 9 value, the highest the
    /// recovered table encodes. The finite values below are the
    /// rounded half-megabit encodings accepted by complete
    /// `libpp[trc.o]::rcGetHighestRateIdx` and
    /// `libpp[trc.o]::rc11AXRate2SchedIdx`: `17,34,51,68,104,137,154,172,206,229`.
    pub const fn he20_one_spatial_stream(maximum_mcs: HeMcs) -> Self {
        Self(match maximum_mcs.index() {
            0 => 17,
            1 => 34,
            2 => 51,
            3 => 68,
            4 => 104,
            5 => 137,
            6 => 154,
            7 => 172,
            8 => 206,
            _ => 229,
        })
    }

    const fn vendor_half_mbps(self) -> u32 {
        self.0
    }
}

/// Value-only association input to the recovered per-peer rate policy.
///
/// The [`LinkMetric`] is the signed octet the vendor makes: the RSSI less the
/// noise floor, narrowed (`libpp[if_hwctrl.o]::ic_set_trc+0xca..+0xce`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaRateControlAssociationInput {
    pub phy: StaRateControlPhy,
    pub link_metric: LinkMetric,
    pub p2p: Peering,
    pub peer_highest_rate: Option<StaRateControlPeerHighestRate>,
    /// Whether the peer's vendor LR rate list contains at least one local rate.
    ///
    /// Complete `libnet80211.a[ieee80211_phy.o]::
    /// ieee80211_setup_lr_rates` owns the count at node offset `0x84`;
    /// `ic_set_trc` copies it to record offset `0x8b`. It is not an HE
    /// capability or a generic request for more schedules.
    pub long_range_rates: LongRangeRates,
    pub he_low_metric_report: HeLowMetricReportFeatures,
}

/// Rust-owned result of the vendor post-association rate-control transition.
///
/// SOURCE(esp32s31): complete `libnet80211[wl_cnx.o]::ic_set_sta`
/// constructs the per-peer input and calls
/// `libpp[if_hwctrl.o]::ic_set_trc`. Complete `ic_set_trc`
/// invokes `rcUpdatePhyMode` after copying only scalar peer state, and
/// complete `libpp[trc.o]::rcUpdatePhyMode` selects the schedule
/// references before calling `libpp[trc.o]::trc_set_bf_report_rate` at instruction 0x26c.
/// This owner preserves that value and hardware-programming order without the
/// vendor 0x98-byte record or its C offsets.
#[derive(Debug, Eq, PartialEq)]
pub struct StaRateControlAssociation {
    fallback: RateScheduleRef,
    schedule_count: u8,
    report: Reports,
    ack_snr: AckSnrFilter,
    runtime: RateControlState,
    /// The A-MPDU walk, which every link has. One that sends no aggregates never
    /// moves it.
    ampdu_runtime: AmpduRateControlState,
}

/// The reports of a link's soundings.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Reports {
    /// A link without HE, which nobody sounds.
    Never,
    /// How they go now, and what of the peer the choice asks.
    At(SoundingReport, HeLowMetricReportFeatures),
}

impl StaRateControlAssociation {
    pub fn new(input: StaRateControlAssociationInput) -> Self {
        let selection = select_phy_mode(PhyModeSelectionInput {
            phy: input.phy,
            metric: input.link_metric,
            p2p: input.p2p,
            peer_highest_rate: input.peer_highest_rate,
            long_range_rates: input.long_range_rates,
        });
        let report = match input.phy {
            StaRateControlPhy::He => Reports::At(
                sounding_report(input.link_metric.snr(), input.he_low_metric_report),
                input.he_low_metric_report,
            ),
            _ => Reports::Never,
        };
        Self {
            fallback: selection.fallback,
            schedule_count: selection.schedule_count,
            report,
            ack_snr: AckSnrFilter::new(),
            runtime: RateControlState::new(selection.current, selection.fastest, selection.floor),
            ampdu_runtime: AmpduRateControlState::new(selection.ampdu, selection.fastest),
        }
    }

    pub const fn current_schedule(&self) -> RateScheduleRef {
        self.runtime.current_schedule.reference
    }

    pub const fn fallback_schedule(&self) -> RateScheduleRef {
        self.fallback
    }

    pub const fn maximum_schedule_index(&self) -> RecordIndex {
        self.runtime.floor_schedule.index()
    }

    pub const fn schedule_count(&self) -> u8 {
        self.schedule_count
    }

    pub const fn current_ampdu_schedule(&self) -> RateScheduleRef {
        self.ampdu_runtime.current_schedule()
    }

    /// How the reports of the peer's soundings go: chosen by the link's metric, and anew at each move
    /// of either rate, that of the frames sent alone and the aggregates'. None on a link without HE.
    pub const fn report(&self) -> Option<SoundingReport> {
        match self.report {
            Reports::At(profile, _) => Some(profile),
            Reports::Never => None,
        }
    }

    /// The report's profile by the answers' signal-to-noise ratio as it is now; as it was, where none
    /// was measured.
    ///
    /// Two differences from the vendor. He does it at the moves of the frames sent alone, and none of
    /// the aggregates' does: a link whose data goes in aggregates would keep the profile of its
    /// association. And his metric is another: `rcUpSched` and `rcLowerSched` take the noise floor, in dBm, from the filtered ratio and
    /// narrow the difference to a signed octet. The ratio has a noise of -96 dBm in it already
    /// (`rcUpdateTxDone`), so his metric is the level plus 96 less the floor: at a floor of -95 dBm a level
    /// of -63 dBm and above wraps to a bad link, and one below it is a good one. Ours is the ratio alone,
    /// against the same 13 dB, as he has it at the association.
    /// SOURCE(esp32s31): complete `libpp[trc.o]::rcUpSched`+0x3c..+0x5e and
    /// `libpp[trc.o]::rcLowerSched`+0x36..+0x5a, whose callers are `rcTxUpdatePer` and `rcUpdateRate`.
    fn report_anew(&mut self) {
        if let (Reports::At(profile, features), Some(snr)) =
            (&mut self.report, self.ack_snr.filtered())
        {
            *profile = sounding_report(snr, *features);
        }
    }

    /// Update the running ACK-SNR estimate with one decoded successful result.
    ///
    /// The caller owns completion classification: failures have no valid ACK
    /// sample and must not call this method.
    pub fn update_ack_snr(&mut self, sample: Snr) {
        self.ack_snr.update(sample);
    }

    pub const fn latest_ack_snr(&self) -> Option<Snr> {
        self.ack_snr.latest()
    }

    pub const fn filtered_ack_snr(&self) -> Option<Snr> {
        self.ack_snr.filtered()
    }

    /// The end of an exchange sent alone, with its retries: what it does by itself,
    /// and then what the ends together say ([`RateControlState::evaluate`]).
    pub fn update_tx_per(&mut self, now: Instant, retries: u32) -> TxPerUpdate {
        let update = self.runtime.update_tx_per(now, retries);
        let aggregates = match self.ampdu_runtime.evaluated {
            Last::At(evaluated) => Some(Aggregates {
                evaluated,
                schedule: self.ampdu_runtime.current_schedule,
            }),
            Last::Never => None,
        };
        let walk = self
            .runtime
            .evaluate(now, self.ack_snr.filtered(), aggregates);
        if walk == Walk::Walked || matches!(update.schedule, ScheduleSelection::Selected(_)) {
            self.report_anew();
        }
        update
    }

    /// Apply a checked aggregate observation.
    ///
    /// An unmeasured BlockAck leaves the ACK-SNR filter as it is, and the
    /// window and rate decision run on the current filtered SNR. This is a
    /// reviewed difference from the vendor.
    /// On a BlockAck whose hardware status is not success, the vendor still
    /// feeds the filter: `ppResortTxAMPDU` copies the descriptor, sets the
    /// copy's success byte `0x13` to 1 before each call (+0x10c, +0x26e) and
    /// keeps its ACK-SNR byte `0xd`; `rcUpdateTxDoneAmpdu2` passes
    /// `desc[0xd] + wDevCtrl[0x2e]` to `rcUpdateAckSnr` (+0x66..+0x7c). Only
    /// the success branch of `lmacProcessTxSuccess` writes a measurement into
    /// `0xd` (+0xe8); it and `lmacProcessTxopQComplete` write the sentinel
    /// 0x7f otherwise (+0x8e, +0x4c), and the error branches leave the byte
    /// untouched. The vendor sample is then the sentinel plus 0x60, −33 dB,
    /// which the filter accepts because its sentinel check runs before the
    /// addition, or a stale byte of an earlier transmission: no measurement.
    /// A failed aggregate still reaches the rate decision through its window.
    ///
    /// SOURCE(esp32s31): `libpp[pp.o]::ppResortTxAMPDU`,
    /// `libpp[trc.o]::rcUpdateTxDoneAmpdu2`, `libpp[lmac.o]::lmacProcessTxSuccess`,
    /// `libpp[lmac.o]::lmacProcessTxopQComplete` and `libpp[trc.o]::rcUpdateAckSnr`.
    pub fn observe_ampdu_block_ack(
        &mut self,
        now: Instant,
        tally: BlockAckTally,
        snr: Option<Snr>,
    ) -> AmpduRateDecision {
        if let Some(sample) = snr {
            self.ack_snr.update(sample);
        }
        let decision = self.ampdu_runtime.observe_block_ack(
            now,
            tally,
            self.ack_snr.filtered(),
            &mut self.runtime.raise_after,
        );
        if matches!(
            decision,
            AmpduRateDecision::Promote { .. } | AmpduRateDecision::Lower { .. }
        ) {
            // Exact scalar side effect of `rcClearCurAMPDUSched`.
            self.runtime.current_schedule.standing = Standing::Settled;
            self.report_anew();
        }
        decision
    }

    pub const fn ampdu_runtime(&self) -> &AmpduRateControlState {
        &self.ampdu_runtime
    }

    pub const fn runtime(&self) -> &RateControlState {
        &self.runtime
    }
}

/// Value-only input to the recovered `rcUpdatePhyMode` policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PhyModeSelectionInput {
    pub phy: StaRateControlPhy,
    pub metric: LinkMetric,
    pub p2p: Peering,
    pub peer_highest_rate: Option<StaRateControlPeerHighestRate>,
    pub long_range_rates: LongRangeRates,
}

/// Complete scalar and schedule result of `rcUpdatePhyMode`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PhyModeSelection {
    pub current: RateScheduleRef,
    pub secondary: RateScheduleRef,
    pub fallback: RateScheduleRef,
    /// The legacy table's record at the greatest index the walk reaches.
    pub floor: RateScheduleRef,
    /// The fastest record the peer takes.
    pub fastest: RecordIndex,
    pub schedule_count: u8,
    pub index_map: RateIndexMap,
    /// The initial A-MPDU record: of HT and HE the current one, or the vendor's
    /// floor of it; of a format without aggregates the current one.
    pub ampdu: RateScheduleRef,
}

// Constant schedules are constructed only from literal compile-time values.
// The array equality proves the record bound without a runtime panic path.
macro_rules! literal_schedule {
    ($kind:expr, $index:expr) => {{
        const KIND: RateScheduleKind = $kind;
        const INDEX: RecordIndex = RecordIndex::constant::<{ $index }>();
        const _: [(); 1] = [(); (INDEX.get() < crate::rate_schedule::record_count(KIND)) as usize];
        const SCHEDULE: RateScheduleRef = match crate::rate_schedule::rate_schedule(KIND, INDEX) {
            Some(schedule) => schedule,
            None => panic!("a literal schedule is outside its arena"),
        };
        SCHEDULE
    }};
}

/// The literal schedule records the selection names, checked at build.
const LORA_0: RateScheduleRef = literal_schedule!(RateScheduleKind::Lora, 0);
const LORA_1: RateScheduleRef = literal_schedule!(RateScheduleKind::Lora, 1);
const P2P_DOT11G_7: RateScheduleRef = literal_schedule!(RateScheduleKind::P2pDot11G, 7);
const BASIC_OFDM_0: RateScheduleRef = literal_schedule!(RateScheduleKind::BasicOfdm, 0);
const DOT11B_3: RateScheduleRef = literal_schedule!(RateScheduleKind::Dot11B, 3);
const DOT11B_0: RateScheduleRef = literal_schedule!(RateScheduleKind::Dot11B, 0);

// Both arms are independently checked literals: a runtime family choice
// never creates a raw index that needs a fallback record.
macro_rules! g_schedule {
    ($p2p:expr, $index:expr) => {
        if $p2p.is_p2p() {
            literal_schedule!(RateScheduleKind::P2pDot11G, $index)
        } else {
            literal_schedule!(RateScheduleKind::Dot11G, $index)
        }
    };
}

macro_rules! ht_schedule {
    ($he:expr, $index:expr) => {
        if $he {
            literal_schedule!(RateScheduleKind::Dot11Ax, $index)
        } else {
            literal_schedule!(RateScheduleKind::Dot11N, $index)
        }
    };
}

const fn highest_dot11b(rate: StaRateControlPeerHighestRate) -> RateScheduleRef {
    match rate.vendor_half_mbps() {
        2 => literal_schedule!(RateScheduleKind::Dot11B, 3),
        4 => literal_schedule!(RateScheduleKind::Dot11B, 2),
        11 => literal_schedule!(RateScheduleKind::Dot11B, 1),
        _ => DOT11B_0,
    }
}

const fn highest_dot11g(rate: StaRateControlPeerHighestRate, p2p: Peering) -> RateScheduleRef {
    match rate.vendor_half_mbps() {
        12 => g_schedule!(p2p, 7),
        18 => g_schedule!(p2p, 6),
        24 => g_schedule!(p2p, 5),
        36 => g_schedule!(p2p, 4),
        48 => g_schedule!(p2p, 3),
        72 => g_schedule!(p2p, 2),
        96 => g_schedule!(p2p, 1),
        _ => g_schedule!(p2p, 0),
    }
}

const fn highest_dot11n(rate: StaRateControlPeerHighestRate) -> RateScheduleRef {
    match rate.vendor_half_mbps() {
        13 => literal_schedule!(RateScheduleKind::Dot11N, 8),
        26 => literal_schedule!(RateScheduleKind::Dot11N, 7),
        39 => literal_schedule!(RateScheduleKind::Dot11N, 6),
        52 => literal_schedule!(RateScheduleKind::Dot11N, 5),
        78 => literal_schedule!(RateScheduleKind::Dot11N, 4),
        104 => literal_schedule!(RateScheduleKind::Dot11N, 3),
        117 => literal_schedule!(RateScheduleKind::Dot11N, 2),
        130 => literal_schedule!(RateScheduleKind::Dot11N, 1),
        _ => literal_schedule!(RateScheduleKind::Dot11N, 0),
    }
}

/// The first record of an HE link by the peer's highest rate: where the link begins, and
/// what neither of its walks rises past.
///
/// SOURCE(esp32s31): `libpp[trc.o]::rcGet11AXHighestRateIdx`, but for a peer of HE-MCS 0
/// to 7, a departure from the vendor by the owner's word of 2026-12-26: he answers record
/// 2, which is HE-MCS 8, and ours is record 3, HE-MCS 7. IEEE Std 802.11-2024, 26.15.4.1,
/// lets a station send a peer no HE-MCS that it does not receive. The pair `rate-highest`
/// of `cargo vendor-run` shows both.
const fn highest_dot11ax(rate: StaRateControlPeerHighestRate) -> RateScheduleRef {
    match rate.vendor_half_mbps() {
        17 => literal_schedule!(RateScheduleKind::Dot11Ax, 9),
        34 => literal_schedule!(RateScheduleKind::Dot11Ax, 8),
        51 => literal_schedule!(RateScheduleKind::Dot11Ax, 7),
        68 => literal_schedule!(RateScheduleKind::Dot11Ax, 6),
        104 => literal_schedule!(RateScheduleKind::Dot11Ax, 5),
        137 => literal_schedule!(RateScheduleKind::Dot11Ax, 4),
        154 => literal_schedule!(RateScheduleKind::Dot11Ax, 3),
        172 => literal_schedule!(RateScheduleKind::Dot11Ax, 3),
        206 => literal_schedule!(RateScheduleKind::Dot11Ax, 1),
        _ => literal_schedule!(RateScheduleKind::Dot11Ax, 0),
    }
}

/// The record selected by `rcGetHighestRateIdx` and its finite helpers.
/// Unknown wire rate encodings deliberately select the vendor's record zero;
/// the resulting reference is already valid for its selected arena.
const fn highest_rate_schedule(input: PhyModeSelectionInput) -> RateScheduleRef {
    match (input.phy, input.peer_highest_rate) {
        (StaRateControlPhy::Dot11B, None) => DOT11B_0,
        (StaRateControlPhy::Dot11B, Some(rate)) => highest_dot11b(rate),
        (StaRateControlPhy::Dot11G, None) => g_schedule!(input.p2p, 0),
        (StaRateControlPhy::Dot11G, Some(rate)) => highest_dot11g(rate, input.p2p),
        (StaRateControlPhy::Ht, None) => literal_schedule!(RateScheduleKind::Dot11N, 1),
        (StaRateControlPhy::Ht, Some(rate)) => highest_dot11n(rate),
        (StaRateControlPhy::He, None) => literal_schedule!(RateScheduleKind::Dot11Ax, 1),
        (StaRateControlPhy::He, Some(rate)) => highest_dot11ax(rate),
        (StaRateControlPhy::Lora, _) => LORA_0,
    }
}

/// Compare the unadjusted HT threshold with the peer's highest record,
/// then select the checked HT record or its HE record two places lower.
const fn ht_metric_schedule(
    metric: LinkMetric,
    family: HtFamily,
    highest: RateScheduleRef,
) -> RateScheduleRef {
    let he = matches!(family, HtFamily::He);
    macro_rules! threshold {
        ($index:expr) => {
            if $index <= highest.index().get() {
                highest
            } else if he {
                literal_schedule!(RateScheduleKind::Dot11Ax, $index + 2)
            } else {
                literal_schedule!(RateScheduleKind::Dot11N, $index)
            }
        };
    }
    match metric.snr().db() {
        ..=8 => threshold!(11),
        9..=11 => threshold!(8),
        12..=13 => threshold!(7),
        14..=16 => threshold!(6),
        17..=21 => threshold!(5),
        22..=26 => threshold!(4),
        27..=29 => threshold!(3),
        30..=33 => threshold!(2),
        34..=36 => threshold!(1),
        _ => highest,
    }
}

/// Safe schedule selector recovered from `libpp[trc.o]::rcUpdatePhyMode`.
///
/// The result contains values only and is retained directly by the
/// Rust-owned association; no vendor record projection remains.
#[inline(never)]
pub(crate) fn select_phy_mode(input: PhyModeSelectionInput) -> PhyModeSelection {
    let highest = highest_rate_schedule(input);
    let lora_fallback = LORA_1;

    let metric = input.metric.snr().db();
    let (current, secondary, floor, schedule_count, index_map, ampdu) = match input.phy {
        StaRateControlPhy::Dot11B => {
            let current = if input.peer_highest_rate.is_some() {
                highest
            } else {
                DOT11B_3
            };
            (
                current,
                DOT11B_3,
                if input.long_range_rates.present() {
                    literal_schedule!(RateScheduleKind::Dot11B, 5)
                } else {
                    DOT11B_3
                },
                6,
                RateIndexMap::Dot11B,
                current,
            )
        }
        StaRateControlPhy::Dot11G => {
            let current = if input.peer_highest_rate.is_some() {
                highest
            } else if metric <= 11 {
                if input.p2p.is_p2p() {
                    P2P_DOT11G_7
                } else {
                    literal_schedule!(RateScheduleKind::Dot11G, 10)
                }
            } else if metric <= 16 {
                g_schedule!(input.p2p, 5)
            } else if metric <= 21 {
                g_schedule!(input.p2p, 3)
            } else if metric < 30 {
                g_schedule!(input.p2p, 2)
            } else {
                g_schedule!(input.p2p, 0)
            };
            (
                current,
                if input.p2p.is_p2p() {
                    P2P_DOT11G_7
                } else {
                    BASIC_OFDM_0
                },
                if input.p2p.is_p2p() {
                    P2P_DOT11G_7
                } else if input.long_range_rates.present() {
                    literal_schedule!(RateScheduleKind::Dot11G, 12)
                } else {
                    literal_schedule!(RateScheduleKind::Dot11G, 10)
                },
                if input.p2p.is_p2p() { 8 } else { 13 },
                RateIndexMap::Dot11G,
                current,
            )
        }
        StaRateControlPhy::Ht | StaRateControlPhy::He => {
            let he = matches!(input.phy, StaRateControlPhy::He);
            let metric_schedule = ht_metric_schedule(
                input.metric,
                if he { HtFamily::He } else { HtFamily::Ht },
                highest,
            );
            let current = if input.peer_highest_rate.is_some() {
                highest
            } else if input.p2p.is_p2p() && metric_schedule.index().get() > 7 {
                ht_schedule!(he, 7)
            } else {
                metric_schedule
            };
            let limit_schedule = if current.index().get() > 8 {
                ht_schedule!(he, 8)
            } else {
                current
            };
            (
                current,
                if input.p2p.is_p2p() {
                    P2P_DOT11G_7
                } else {
                    BASIC_OFDM_0
                },
                match (he, input.long_range_rates.present()) {
                    (true, true) => literal_schedule!(RateScheduleKind::Dot11Ax, 15),
                    (true, false) => literal_schedule!(RateScheduleKind::Dot11Ax, 13),
                    (false, true) => literal_schedule!(RateScheduleKind::Dot11N, 13),
                    (false, false) => literal_schedule!(RateScheduleKind::Dot11N, 11),
                },
                if he { 16 } else { 14 },
                if he {
                    RateIndexMap::Dot11Ax
                } else {
                    RateIndexMap::Dot11N
                },
                limit_schedule,
            )
        }
        StaRateControlPhy::Lora => (LORA_0, LORA_0, LORA_1, 2, RateIndexMap::Lora, LORA_0),
    };

    PhyModeSelection {
        current,
        secondary,
        fallback: if input.long_range_rates.present() {
            lora_fallback
        } else {
            secondary
        },
        floor,
        fastest: highest.index(),
        schedule_count,
        index_map,
        ampdu,
    }
}

/// The report's profile at a link's signal-to-noise ratio: mode one with code 16, mode two with
/// code 16, DCM and the extended range, or mode zero with code 11.
///
/// SOURCE(esp32s31): complete `libpp[trc.o]::trc_set_bf_report_rate`, as
/// `rcLowerSched`, `rcUpSched` and `rcUpdatePhyMode` call it with the signed
/// metric.
///
/// It takes OFDM at 6 Mb/s for each bad link that has not both features. Ours takes it for a peer that
/// has the rate, and the lowest index for another: a station shall not send at a rate that its receiver
/// does not support (IEEE Std 802.11-2024, 10.6.5.8).
pub const fn sounding_report(snr: Snr, features: HeLowMetricReportFeatures) -> SoundingReport {
    // Record offsets 0x8f and 0x90: the DCM receive and the ER SU
    // permission.
    if snr.db() > 13 {
        SoundingReport::LowestIndex
    } else if matches!(features.dcm_receive, DcmReceive::Supported)
        && features.extended_range_single_user_permitted
    {
        SoundingReport::DcmExtendedRange
    } else {
        match features.ofdm_6m {
            Ofdm6M::Supported => SoundingReport::Ofdm6M,
            Ofdm6M::Unsupported => SoundingReport::LowestIndex,
        }
    }
}

/// The Espressif controller behind the rate-control seam: the vendor's
/// per-association rate control, its schedules decoded as portable rates
/// within what the link negotiated. It was recovered from the vendor
/// station; an access point keeps one per associated station with it, a
/// use of ours.
///
/// A schedule's HT rate takes the width it is asked with, the link's at the
/// most, and, whatever guard interval
/// the schedule names, the short one wherever the peer supports it at that
/// width and the long one otherwise; an HE rate
/// takes 0.8 us with one HE-LTF where the peer supports it, two otherwise,
/// LDPC where the peer receives it and the port sends it, and no MCS above
/// the port's. A schedule
/// without a portable rate (the vendor's Long Range modes) sends at the
/// vendor station's fallback: 54 Mb/s legacy, or HT MCS 7 with the long
/// guard interval.
///
/// The records were recovered from a chip without a 5 GHz band, where 1 Mb/s
/// DSSS is not allowed: a port with one builds no controller, nor one without the
/// DSSS, CCK and OFDM rates that every schedule ends with. HT, HE and LDPC a port
/// may lack: no link has a format that it does not send.
///
/// ```compile_fail,E0080
/// # use oer_portable_values_bounded::Set;
/// # use oer_soc_espressif_family_radio_ieee80211_policy::rate_control::EspressifRateControl;
/// # use oer_protocols_ieee80211_contracts_lower_mac::*;
/// # use oer_protocols_ieee80211_wire::phy::{HeMcs, HtMcs};
/// # use oer_protocols_ieee80211_core_upper_mac::rate_control::{RateControl, RatePeer};
/// # const fn caps(bands: Set<Band>) -> LowerMacCapabilities {
/// #     LowerMacCapabilities {
/// #         bands, formats: oer_protocols_ieee80211_contracts_lower_mac::FormatWidths { non_ht: Width::Mhz20.set(), ht: Width::Mhz20.set(), he: Width::Mhz20.set() },
/// #         rates: RateSupport { dsss_cck: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported, ofdm: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported, ht_max_mcs: HtMcs::new(7), ht_short_guard: oer_protocols_ieee80211_contracts_lower_mac::Width::Mhz20.set(),
/// #             he_max_mcs: HeMcs::new(9), he_dcm: oer_protocols_ieee80211_contracts_lower_mac::Support::Unsupported,
/// #             he_ldpc: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported, spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE },
/// #         ampdu: oer_protocols_ieee80211_contracts_lower_mac::AmpduCapabilities::NONE, max_mpdu_length: oer_protocols_ieee80211_contracts_lower_mac::MpduOctets::constant::<2304>(),
/// #         station_receive_filters: ReceiveRule::BSS_MEMBER,
/// #         access_point_receive_filters: ReceiveRule::BSS_MEMBER,
/// #         rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<0>(), rx_block_ack_max_window: None,
/// #         rx_amsdu_in_ampdu: false,
/// #         edca_max_aifsn: oer_portable_values_bounded::bits::U8::constant::<15>(), edca_max_cw_exponent: oer_portable_values_bounded::bits::U8::constant::<10>(),
/// #         edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(u16::MAX),
/// #     }
/// # }
/// struct DualBand;
/// impl Ieee80211Capabilities for DualBand {
///     const CAPS: LowerMacCapabilities = caps(Band::Ghz2_4.set().union(Band::Ghz5.set()));
/// }
/// fn link(peer: &RatePeer, port: &RateSupport, metric: LinkMetric) {
///     let _controller = <EspressifRateControl<DualBand> as RateControl>::new((), peer, port, metric);
/// }
/// # core::hint::black_box(link as fn(&RatePeer, &RateSupport, LinkMetric));
/// ```
///
/// The same port without its 5 GHz band builds one:
///
/// ```
/// # use oer_portable_values_bounded::Set;
/// # use oer_soc_espressif_family_radio_ieee80211_policy::rate_control::EspressifRateControl;
/// # use oer_protocols_ieee80211_contracts_lower_mac::*;
/// # use oer_protocols_ieee80211_wire::phy::{HeMcs, HtMcs};
/// # use oer_protocols_ieee80211_core_upper_mac::rate_control::{RateControl, RatePeer};
/// # const fn caps(bands: Set<Band>) -> LowerMacCapabilities {
/// #     LowerMacCapabilities {
/// #         bands, formats: oer_protocols_ieee80211_contracts_lower_mac::FormatWidths { non_ht: Width::Mhz20.set(), ht: Width::Mhz20.set(), he: Width::Mhz20.set() },
/// #         rates: RateSupport { dsss_cck: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported, ofdm: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported, ht_max_mcs: HtMcs::new(7), ht_short_guard: oer_protocols_ieee80211_contracts_lower_mac::Width::Mhz20.set(),
/// #             he_max_mcs: HeMcs::new(9), he_dcm: oer_protocols_ieee80211_contracts_lower_mac::Support::Unsupported,
/// #             he_ldpc: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported, spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE },
/// #         ampdu: oer_protocols_ieee80211_contracts_lower_mac::AmpduCapabilities::NONE, max_mpdu_length: oer_protocols_ieee80211_contracts_lower_mac::MpduOctets::constant::<2304>(),
/// #         station_receive_filters: ReceiveRule::BSS_MEMBER,
/// #         access_point_receive_filters: ReceiveRule::BSS_MEMBER,
/// #         rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<0>(), rx_block_ack_max_window: None,
/// #         rx_amsdu_in_ampdu: false,
/// #         edca_max_aifsn: oer_portable_values_bounded::bits::U8::constant::<15>(), edca_max_cw_exponent: oer_portable_values_bounded::bits::U8::constant::<10>(),
/// #         edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(u16::MAX),
/// #     }
/// # }
/// struct SingleBand;
/// impl Ieee80211Capabilities for SingleBand {
///     const CAPS: LowerMacCapabilities = caps(Band::Ghz2_4.set());
/// }
/// fn link(peer: &RatePeer, port: &RateSupport, metric: LinkMetric) {
///     let _controller = <EspressifRateControl<SingleBand> as RateControl>::new((), peer, port, metric);
/// }
/// # core::hint::black_box(link as fn(&RatePeer, &RateSupport, LinkMetric));
/// ```
pub struct EspressifRateControl<K> {
    association: StaRateControlAssociation,
    decode: RateDecode,
    port: PhantomData<fn() -> K>,
}

/// What a port must carry for the vendor's records.
struct Port<K>(PhantomData<fn() -> K>);

impl<K: Ieee80211Capabilities> Port<K> {
    const CHECKED: () = {
        if K::CAPS.bands.includes(Band::Ghz5.set()) {
            panic!("the vendor's rate records are recovered for 2.4 GHz only");
        }
        let rates = K::CAPS.rates;
        if !(rates.dsss_cck.is_supported() && rates.ofdm.is_supported()) {
            panic!("the vendor's records name DSSS/CCK and OFDM rates");
        }
        if let Some(mcs) = rates.ht_max_mcs
            && mcs.index() < 7
        {
            panic!("the vendor's HT records name MCS 0-7");
        }
    };
}

/// What turns a schedule into a rate the association can send.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct RateDecode {
    legacy_rates: NegotiatedLegacyRates,
    /// The link's width.
    width: Width,
    ht: Option<HtPeerCapabilities>,
    /// The widths at which the port has the short guard interval.
    ht_short_guard: Set<Width>,
    he_800ns_gi_ltf: HeGiLtf,
    he_ldpc: bool,
    /// The highest HE MCS that the port sends.
    he_most: Option<HeMcs>,
}

/// An HT rate's bandwidth and guard interval.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct HtForm {
    bandwidth: PpduBandwidth,
    guard: HtGuardInterval,
}

impl RateDecode {
    /// The form of an HT rate `width` wide at the most: never wider than the link.
    fn ht_form(self, width: Width) -> HtForm {
        let (bandwidth, channel) = match (self.width, width) {
            (Width::Mhz40, Width::Mhz40) => (PpduBandwidth::Mhz40, ChannelWidth::Mhz40Above),
            (Width::Mhz20, _) | (_, Width::Mhz20) => (PpduBandwidth::Mhz20, ChannelWidth::Mhz20),
        };
        // As the peer receives it and the port sends it.
        let port =
            Width::of_bandwidth(bandwidth).is_some_and(|width| self.ht_short_guard.contains(width));
        let short = port
            && self
                .ht
                .is_some_and(|ht| ht.supports_short_guard_interval(channel));
        HtForm {
            bandwidth,
            guard: if short {
                HtGuardInterval::Short
            } else {
                HtGuardInterval::Normal
            },
        }
    }

    fn rate(self, schedule: RateScheduleRef, width: Width) -> PhyRate {
        let form = self.ht_form(width);
        let code = schedule_state(schedule).rate;
        let decoded =
            crate::rate_code::phy_rate(schedule.kind(), code, form.bandwidth, self.he_800ns_gi_ltf);
        match decoded {
            // A rate with no such form goes at the vendor station's
            // fallback, as one without a portable rate does.
            Some(PhyRate::Ht(rate)) => HtRate::new(rate.mcs(), form.bandwidth, form.guard)
                .map_or_else(|| self.fallback(form), PhyRate::Ht),
            Some(PhyRate::He(rate)) => HeRate::new(
                match self.he_most {
                    Some(most) if most.index() < rate.mcs().index() => most,
                    Some(_) | None => rate.mcs(),
                },
                rate.spatial_streams(),
                rate.bandwidth(),
                rate.gi_ltf(),
                if self.he_ldpc {
                    FecCoding::Ldpc
                } else {
                    FecCoding::Bcc
                },
                if rate.dcm() { Dcm::Used } else { Dcm::NotUsed },
            )
            .map_or_else(|| self.fallback(form), PhyRate::He),
            Some(rate) => self.negotiated(rate),
            None => self.fallback(form),
        }
    }

    /// A rate of the ladder within what the link negotiated.
    fn negotiated(self, rate: PhyRate) -> PhyRate {
        match rate {
            PhyRate::Legacy(rate) => PhyRate::Legacy(self.legacy_rates.constrain(rate)),
            rate => rate,
        }
    }

    /// The vendor station's fallback: HT MCS 7 with the long guard interval
    /// on an HT association, or the highest negotiated legacy
    /// rate no faster than 54 Mb/s.
    fn fallback(self, form: HtForm) -> PhyRate {
        let ht = HtRate::new(
            HtMcs::SINGLE_STREAM_MAX,
            form.bandwidth,
            HtGuardInterval::Normal,
        );
        match ht {
            Some(rate) if self.ht.is_some() => PhyRate::Ht(rate),
            _ => self.negotiated(PhyRate::Legacy(LegacyRate::Ofdm54M)),
        }
    }
}

impl<K: Ieee80211Capabilities + 'static> RateControl for EspressifRateControl<K> {
    type Config = ();

    /// Inlined, so that it is written where the link keeps it: a radio of two roles calls this from two places.
    #[inline(always)]
    fn new((): (), peer: &RatePeer, port: &RateSupport, link_metric: LinkMetric) -> Self {
        let () = Port::<K>::CHECKED;
        let he = peer.format.he();
        let phy = match &peer.format {
            PeerFormat::NonHt if !peer.legacy_rates.has_ofdm() => StaRateControlPhy::Dot11B,
            PeerFormat::NonHt => StaRateControlPhy::Dot11G,
            PeerFormat::Ht { .. } => StaRateControlPhy::Ht,
            PeerFormat::He { .. } => StaRateControlPhy::He,
        };
        // As the vendor station: an HE peer's maximum one-stream MCS, capped
        // at MCS 9.
        let peer_highest_rate = he
            .and_then(|he| match he.capabilities.receive_nss1() {
                HeMcsNssSupport::Mcs0To7 => HeMcs::new(7),
                HeMcsNssSupport::Mcs0To9 | HeMcsNssSupport::Mcs0To11 => HeMcs::new(9),
                HeMcsNssSupport::NotSupported => None,
            })
            .map(StaRateControlPeerHighestRate::he20_one_spatial_stream);
        let association = StaRateControlAssociation::new(StaRateControlAssociationInput {
            phy,
            link_metric,
            p2p: Peering::Infrastructure,
            peer_highest_rate,
            long_range_rates: LongRangeRates::Absent,
            he_low_metric_report: HeLowMetricReportFeatures {
                dcm_receive: if he.is_some_and(|he| {
                    he.capabilities.dcm_receive() != HeDcmConstellation::NotSupported
                }) {
                    DcmReceive::Supported
                } else {
                    DcmReceive::Unsupported
                },
                extended_range_single_user_permitted: he
                    .is_some_and(|he| he.state.extended_range_single_user_permitted()),
                ofdm_6m: if peer.legacy_rates.contains(LegacyRate::Ofdm6M) {
                    Ofdm6M::Supported
                } else {
                    Ofdm6M::Unsupported
                },
            },
        });
        Self {
            association,
            decode: RateDecode {
                legacy_rates: peer.legacy_rates,
                width: peer.format.mode().width(),
                ht: peer.format.ht().copied(),
                ht_short_guard: port.ht_short_guard,
                he_800ns_gi_ltf: if he.is_some_and(|he| he.capabilities.supports_one_ltf_800ns_gi())
                {
                    HeGiLtf::Ltf1xGi800Ns
                } else {
                    HeGiLtf::Ltf2xGi800Ns
                },
                he_ldpc: port.he_ldpc.is_supported()
                    && he.is_some_and(|he| he.capabilities.supports_ldpc_coding_in_payload()),
                he_most: port.he_max_mcs,
            },
            port: PhantomData,
        }
    }

    /// The current record's rate, and down the vendor's retry ladder
    /// ([`ordinary_retry_rate`]) by the record's own attempts. A rate the ladder has
    /// no record of stays for all of them, as the vendor's retry state keeps it.
    fn alone(&self, width: Width) -> RetryPlan<PhyRate> {
        let schedule = self.association.current_schedule();
        let initial = self.decode.rate(schedule, width);
        let [first, second, third, fourth] = schedule_attempts(schedule);
        let after = |failures, transmissions| RetryStage {
            rate: ordinary_retry_rate(initial, failures)
                .map_or(initial, |rate| self.decode.negotiated(rate)),
            transmissions,
        };
        let behind_second = first.saturating_add(second.get());
        let behind_third = behind_second.saturating_add(third.get());
        RetryPlan::of(
            RetryStage {
                rate: initial,
                transmissions: first,
            },
            [
                Some(after(first.get(), second)),
                Some(after(behind_second.get(), third)),
                Some(after(behind_third.get(), fourth)),
            ],
        )
    }

    fn aggregate(&self, width: Width) -> PhyRate {
        self.decode
            .rate(self.association.current_ampdu_schedule(), width)
    }

    fn report(&self) -> Option<SoundingReport> {
        self.association.report()
    }

    fn alone_ended(
        &mut self,
        now: Instant,
        attempts: NonZeroU16,
        outcome: MpduOutcome,
        snr: Option<Snr>,
    ) {
        if outcome == MpduOutcome::Acknowledged
            && let Some(sample) = snr
        {
            self.association.update_ack_snr(sample);
        }
        // Not zero, so this is the retries' number.
        let retries = attempts.get().saturating_sub(1);
        self.association.update_tx_per(now, u32::from(retries));
    }

    fn aggregate_ended(&mut self, now: Instant, tally: BlockAckTally, snr: Option<Snr>) {
        self.association.observe_ampdu_block_ack(now, tally, snr);
    }
}

impl<K> EspressifRateControl<K> {
    /// The association's rate control, as the vendor holds it.
    pub const fn association(&self) -> &StaRateControlAssociation {
        &self.association
    }
}

#[cfg(test)]
mod tests;
