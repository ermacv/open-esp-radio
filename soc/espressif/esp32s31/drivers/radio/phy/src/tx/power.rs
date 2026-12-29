//! Rust-owned ESP32-S31 TX power-control calibration.
//!
//! This module replaces the mandatory 154-byte archive root
//! `phy_tx_pwctrl_init`, its 396-byte archive child
//! `phy_tx_pwctrl_init_cal_new`, and the complete 462-byte ROM search
//! `phy_rfcal_pwrctrl`. Diagnostic formatting branches are intentionally
//! absent. Every tone/SAR measurement, RFPLL operation, PHY-I2C write, PBus
//! command and cleanup edge remains independently completed by the async
//! executor.

use crate::{
    analog::{
        i2c::{Address, analog_i2c},
        rfpll::{TableFrequency, table_frequency},
    },
    calibration::estimator::{QuarterDb, SixteenthDb},
    fault::PhyFault,
    tx::calibration::{PhyTxCalibrationParameters, ToneAttenuation, phy_tx_power_db},
    tx::gain::GainAdjustment,
    tx::power_detector::{REFERENCE_CONTROLS, ReferenceCodes},
};
use oer_ip_espressif_fe_block::power_detector::SarCode;
use oer_ip_espressif_wifi_mac_block::{
    TX_POWER_ENTRY_COUNT, TxPowerEntry, TxPowerIndex, TxPowerPair,
};
use oer_portable_values_bounded::Index;
use oer_protocols_radio_regulatory::QuarterDbm;

/// Number of signed quarter-unit targets consumed by the rev0 rate mapping.
pub const PHY_TX_TARGET_POWER_COUNT: usize = 18;

/// The cap that channel 14 with its option on puts on every rate's target, beside the
/// application's maximum. The PHY answers it from the channel it tuned
/// ([`crate::PhyState::channel_power_cap`]); nothing keeps it.
///
/// SOURCE: pinned `libphy.a`, `phy_chan14_mic_cfg_new`: with channel 14's
/// option on (`phy_param[38]`), a switch to channel 14 calls
/// `libphy[phy_feature.o]::phy_set_most_tpw` with `phy_param[36]`, which is 0x30 in
/// the library's `.data`, written by nobody; any other channel calls it with
/// `phy_param[6]`. It stores its argument
/// into `phy_param[6]`, which the ROM's `phy_get_chan_target_power` reads as
/// every rate's maximum (`phy_wifi_get_target_power`, `phy_get_most_tpw`;
/// BLOB_LIBPHY_CHANNEL_14_BRANCH_20261212).
///
/// **What the vendor does otherwise, and ours does not.** The vendor keeps
/// the cap in the application's own cell: after one switch to channel 14
/// the maximum stays 0x30 on every channel until the application calls
/// `wifi_set_max_tpw` again. Ours keeps the application's maximum
/// ([`PhyTxTargetPowerProfile`]) and the channel's cap apart and takes the
/// lesser where the table is built, so on channels 1 to 13 after a visit to
/// 14 the maximum is the application's. On channels 1 to 13 without a visit
/// to 14 the two agree. The owner's word, 2026-12-12. Not shown
/// on a board: no frame is sent on channel 14 without the owner's word.
pub(crate) const CHANNEL_14_CAP: QuarterDbm = QuarterDbm::new(0x30);

/// The targets `quarters`, in quarters of a dBm.
const fn quarters(
    quarters: [i8; PHY_TX_TARGET_POWER_COUNT],
) -> [QuarterDbm; PHY_TX_TARGET_POWER_COUNT] {
    let mut targets = [QuarterDbm::new(0); PHY_TX_TARGET_POWER_COUNT];
    let (mut into, mut from): (&mut [_], &[i8]) = (&mut targets, &quarters);
    while let ([place, later @ ..], [target, rest @ ..]) = (into, from) {
        *place = QuarterDbm::new(*target);
        (into, from) = (later, rest);
    }
    targets
}

/// Rust-owned replacement for the target-power part of `phy_get_max_pwr`.
///
/// SOURCE\[`ROM_REV0_PHY_GET_MAX_PWR`]: complete rev0 ROM
/// `phy_get_max_pwr` (0x2f82_49fe), `phy_get_target_pwr` (0x2f82_4976),
/// `phy_wifi_get_target_power` (0x2f82_70fa), and `phy_rate_to_index`
/// (0x2f82_491e), recovered from `esp32s31_rev0_rom.elf`.
///
/// The profile owns the vendor's `phy_param` inputs. It contains no pointer to
/// the cold state and never reads the vendor `phy_param` pointer cell or
/// `s_phy_get_max_pwr`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxTargetPowerProfile {
    maximum: QuarterDbm,
    target: [QuarterDbm; PHY_TX_TARGET_POWER_COUNT],
}

impl PhyTxTargetPowerProfile {
    /// The profile the product transmits with: the vendor init data's
    /// per-rate targets in quarter dBm, and their calibrated maximum.
    ///
    /// SOURCE: the maximum is `phy_param[6]` = 0x54
    /// (BLOB_LIBPHY_PHY_PARAM_INITIAL_20261223), read by
    /// `phy_chan14_mic_cfg_new` and stored by `phy_set_most_tpw`; the
    /// targets are the profile the vendor init selects.
    pub const PRODUCTION: Self = Self {
        maximum: QuarterDbm::new(0x54),
        target: quarters([
            0x50, 0x50, 0x50, 0x50, 0x4c, 0x48, 0x50, 0x50, 0x4c, 0x48, 0x40, 0x3c, 0x3c, 0x3c,
            0x4c, 0x4c, 0x48, 0x44,
        ]),
    };

    #[cfg(test)]
    pub(crate) const fn new(maximum: i8, target: [i8; PHY_TX_TARGET_POWER_COUNT]) -> Self {
        Self {
            maximum: QuarterDbm::new(maximum),
            target: quarters(target),
        }
    }

    /// The largest calibrated target power over every rate: the most the PHY tunes any
    /// transmission to.
    pub fn highest(&self) -> QuarterDbm {
        // The targets are eighteen: the fold's start is below or equal to
        // every one of them, so the result is the largest target.
        self.target
            .iter()
            .copied()
            .fold(QuarterDbm::new(i8::MIN), QuarterDbm::max)
    }

    /// The profile whose calibrated maximum is at most `maximum`.
    #[must_use]
    pub fn with_maximum(mut self, maximum: QuarterDbm) -> Self {
        self.maximum = self.maximum.min(maximum);
        self
    }

    /// The two calibrated indices that the ROM's root returns for the MAC's table `entry`, every
    /// target under the calibrated maximum and `ceiling`: the least of the regulatory domain's
    /// limit, the board's, the device owner's and the tuned channel's cap
    /// ([`crate::PhyState::channel_power_cap`]).
    ///
    /// The ceiling is the source-owned equivalent of the limit installed by
    /// `esp_wifi_set_max_tx_power`: the smaller of it and the init data's maximum bounds every rate
    /// before `phy_get_max_pwr` converts it to the integer power code.
    ///
    /// The ROM takes a rate byte, of which 32 to 40 map past the recovered 18
    /// targets and index outside them. An entry is one of 0 to 25, and each
    /// has its target.
    ///
    /// SOURCE: `esp32s31_rev0_rom.elf::phy_get_target_pwr` clamps the
    /// signed per-rate target before `phy_get_max_pwr` arithmetic-shifts it by
    /// two; `libpp.a[hal_mac_tx.o]::hal_set_tx_pwr` publishes the
    /// resulting per-rate byte. The pinned ESP32-S31 vendor stack running on
    /// hardware confirms that a quarter-dBm limit of 20 produces table byte 5
    /// and `TX_Q0_POWER=0x0505_0005`.
    pub fn pair(&self, entry: TxPowerEntry, ceiling: QuarterDbm) -> TxPowerPair {
        let slots = entry.index().read(&ENTRY_TARGETS);
        let maximum = self.maximum.min(ceiling);
        let index = |slot: TargetSlot| TxPowerIndex::new(self.at(slot).min(maximum).get() >> 2);
        TxPowerPair {
            primary: index(slots.primary),
            alternate: index(slots.alternate),
        }
    }

    /// The target of `slot`: each slot names one element of the array.
    const fn at(&self, slot: TargetSlot) -> QuarterDbm {
        let [
            t0,
            t1,
            t2,
            t3,
            t4,
            t5,
            t6,
            t7,
            t8,
            t9,
            t10,
            t11,
            t12,
            t13,
            t14,
            t15,
            t16,
            t17,
        ] = self.target;
        match slot {
            TargetSlot::T0 => t0,
            TargetSlot::T1 => t1,
            TargetSlot::T2 => t2,
            TargetSlot::T3 => t3,
            TargetSlot::T4 => t4,
            TargetSlot::T5 => t5,
            TargetSlot::T6 => t6,
            TargetSlot::T7 => t7,
            TargetSlot::T8 => t8,
            TargetSlot::T9 => t9,
            TargetSlot::T10 => t10,
            TargetSlot::T11 => t11,
            TargetSlot::T12 => t12,
            TargetSlot::T13 => t13,
            TargetSlot::T14 => t14,
            TargetSlot::T15 => t15,
            TargetSlot::T16 => t16,
            TargetSlot::T17 => t17,
        }
    }
}

/// One of the [`PHY_TX_TARGET_POWER_COUNT`] per-rate targets.
#[derive(Clone, Copy)]
enum TargetSlot {
    T0,
    T1,
    T2,
    T3,
    T4,
    T5,
    T6,
    T7,
    T8,
    T9,
    T10,
    T11,
    T12,
    T13,
    T14,
    T15,
    T16,
    T17,
}

impl TargetSlot {
    /// The slot of array index `index`, if there is one.
    const fn of(index: usize) -> Option<Self> {
        const SLOTS: [TargetSlot; PHY_TX_TARGET_POWER_COUNT] = [
            TargetSlot::T0,
            TargetSlot::T1,
            TargetSlot::T2,
            TargetSlot::T3,
            TargetSlot::T4,
            TargetSlot::T5,
            TargetSlot::T6,
            TargetSlot::T7,
            TargetSlot::T8,
            TargetSlot::T9,
            TargetSlot::T10,
            TargetSlot::T11,
            TargetSlot::T12,
            TargetSlot::T13,
            TargetSlot::T14,
            TargetSlot::T15,
            TargetSlot::T16,
            TargetSlot::T17,
        ];
        match SLOTS.split_at_checked(index) {
            Some((_, [slot, ..])) => Some(*slot),
            _ => None,
        }
    }
}

/// An entry's two target slots: the primary and its alternate.
#[derive(Clone, Copy)]
struct TargetSlots {
    primary: TargetSlot,
    alternate: TargetSlot,
}

/// Each entry of the MAC's power table with its slots; built in a const item,
/// so a mapping past the targets fails the build.
const ENTRY_TARGETS: [TargetSlots; TX_POWER_ENTRY_COUNT] = {
    let mut table = [TargetSlots {
        primary: TargetSlot::T0,
        alternate: TargetSlot::T0,
    }; TX_POWER_ENTRY_COUNT];
    // Each entry's place in turn, walked as a slice.
    let mut rest: &mut [TargetSlots] = &mut table;
    let mut entry = 0;
    while let [place, later @ ..] = rest {
        // SOURCE: `ROM_REV0_PHY_GET_MAX_PWR`, `phy_rate_to_index`.
        let index = match entry {
            0..=7 => (entry >> 1) & 1,
            8 | 12 => 5,
            9 | 13 => 4,
            10 | 14 => 3,
            11 | 15 => 2,
            16..=23 => ((entry >> 1) & 7) + 6,
            24 | 25 => entry - 14,
            _ => panic!("the power table has 26 entries"),
        };
        // The alternate of indices 6..=9 is the target eight further
        // on, as the profile's `pair` read it before this table.
        let alternate = if index >= 6 && index <= 9 {
            index + 8
        } else {
            index
        };
        *place = match (TargetSlot::of(index), TargetSlot::of(alternate)) {
            (Some(primary), Some(alternate)) => TargetSlots { primary, alternate },
            _ => panic!("an entry maps past the recovered targets"),
        };
        entry += 1;
        rest = later;
    }
    table
};

const TX_CAP_ADDRESS: Address = analog_i2c::txrf::tx_stage_capacitors::ADDRESS;
/// The channels the power control's points are measured on: 1, 6, 11.
const CHANNEL_FREQUENCIES: [TableFrequency; 3] = [
    table_frequency!(1),
    table_frequency!(6),
    table_frequency!(11),
];
/// Channel six: the TX capacitance's channel outside the points.
const CHANNEL_SIX: TableFrequency = table_frequency!(6);

type PointChannel = Index<{ CHANNEL_FREQUENCIES.len() }>;
const POWER_CONTROL_MAX_ITERATIONS: u8 = 10;

/// The mean of two measured powers in quarters of a decibel, rounded to the nearest and not below
/// zero, as `phy_rfcal_pwrctrl` takes it (+0xec..+0xfe).
const fn average_measured_power(first: SixteenthDb, second: SixteenthDb) -> QuarterDb {
    let average = first.get().wrapping_add(second.get()).wrapping_add(4) >> 3;
    QuarterDb::new(if average < 0 { 0 } else { average })
}

/// Channel six's TX capacitance written, whole, as vendor
/// `phy_bt_tx_gain_init` does before its Bluetooth calibration children.
///
/// # Errors
///
/// [`PhyFault`]: the write's bus wait ran out; the record keeps
/// [`crate::record::WaitSite::BluetoothTxCapField`].
pub(crate) fn bluetooth_tx_cap<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess,
    capacitance: crate::tx::calibration::TxCapacitances,
    record: &mut crate::record::PhyRecord,
) -> Result<(), PhyFault> {
    crate::analog::i2c::write_byte(
        counter,
        registers,
        TX_CAP_BYTE,
        capacitance.at(CHANNEL_SIX).command().get(),
        record,
        crate::record::WaitSite::BluetoothTxCapField,
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyPowerControlPointRequest {
    pub target: QuarterDb,
    pub tone_selector: crate::hardware::ToneSelector,
    pub base_attenuation: ToneAttenuation,
    /// What the point's first tone asks for.
    pub initial_attenuation: ToneAttenuation,
    pub reference_codes: ReferenceCodes,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyPowerControlPointOutcome {
    pub correction: CurvePoint,
    pub attenuation: ToneAttenuation,
    pub iterations: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxPowerParameters {
    pub environment: PhyTxCalibrationParameters,
    pub capacitance: crate::tx::calibration::TxCapacitances,
    pub initial_attenuation: ToneAttenuation,
    /// Existing SAR reference codes. Wi-Fi replaces these during its
    /// reference phase; Bluetooth consumes the values established earlier in
    /// the shared cold-calibration graph.
    pub reference_codes: ReferenceCodes,
}

/// How far a point's tone lies from its base, in the attenuation's quarters of a decibel.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct CurvePoint(i8);

impl CurvePoint {
    pub(crate) const ZERO: Self = Self(0);

    /// A point of so many quarters, for a test.
    #[cfg(test)]
    pub(crate) const fn new(quarters: i8) -> Self {
        Self(quarters)
    }

    /// The quarters of a decibel.
    pub const fn get(self) -> i8 {
        self.0
    }
}

/// The transmit gain's calibration curve: what each channel's gain lies off by, measured on
/// channels 1, 6 and 11. Between two points it is a line; past channel 11 there is no point, and
/// 12 to 14 take channel 11's plus [`Self::PAST_CHANNEL_11`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GainCurve {
    pub channel_1: CurvePoint,
    pub channel_6: CurvePoint,
    pub channel_11: CurvePoint,
}

impl GainCurve {
    /// What channels 12 to 14 add to channel 11's point.
    ///
    /// SOURCE(esp32s31): rev0 ROM `phy_set_chan_cal_interp`.
    const PAST_CHANNEL_11: i32 = 2;

    /// The curve through the points of channels 1, 6 and 11, in order.
    pub(crate) const fn of([channel_1, channel_6, channel_11]: [CurvePoint; 3]) -> Self {
        Self {
            channel_1,
            channel_6,
            channel_11,
        }
    }

    /// The curve through points of so many quarters, for a test.
    #[cfg(test)]
    pub(crate) fn quarters(points: [i8; 3]) -> Self {
        Self::of(points.map(CurvePoint::new))
    }

    /// The points of channels 1, 6 and 11, in order.
    pub const fn points(self) -> [i8; 3] {
        [self.channel_1.0, self.channel_6.0, self.channel_11.0]
    }

    /// The curve at `channel`, by the ROM's 32-bit arithmetic: bytes and a channel's difference,
    /// no wrap.
    pub(crate) const fn at(self, channel: crate::channel::ChannelNumber) -> CurvePoint {
        let step = channel.number().wrapping_sub(1);
        let value = if step <= 5 {
            line(self.channel_1, self.channel_6, step)
        } else if step <= 10 {
            line(self.channel_6, self.channel_11, step.wrapping_sub(5))
        } else {
            (self.channel_11.0 as i32).wrapping_add(Self::PAST_CHANNEL_11)
        };
        // The ROM's byte store of its 32-bit interpolation.
        CurvePoint(crate::calibration::math::low_i8(value))
    }
}

/// The point `fifths` of the way from `low` to `high`, the ROM's division toward zero.
const fn line(low: CurvePoint, high: CurvePoint, fifths: u16) -> i32 {
    let (low, high) = (low.0 as i32, high.0 as i32);
    (high.wrapping_sub(low).wrapping_mul(fifths as i32) / 5).wrapping_add(low)
}

/// What the TX power's points moved the attenuation by, on channels 1, 6 and 11 in order: the
/// curve before its own adjustments. No calculation reads it; the vendor keeps it behind the
/// curve, and the calibration's report has it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CurveCorrections([CurvePoint; 3]);

impl CurveCorrections {
    pub(crate) const fn of(points: [CurvePoint; 3]) -> Self {
        Self(points)
    }

    /// The corrections of so many quarters, for a test.
    #[cfg(test)]
    pub(crate) fn quarters(points: [i8; 3]) -> Self {
        Self::of(points.map(CurvePoint::new))
    }

    /// The corrections of channels 1, 6 and 11, in order.
    pub const fn points(self) -> [i8; 3] {
        let [channel_1, channel_6, channel_11] = self.0;
        [channel_1.0, channel_6.0, channel_11.0]
    }
}

/// The TX power's place, twelve bytes: written whole by [`tx_power`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PhyTxPowerOutcome {
    pub reference_codes: ReferenceCodes,
    pub power_curve: GainCurve,
    pub point_corrections: CurveCorrections,
    pub power_adjustment: GainAdjustment,
    pub final_attenuation: ToneAttenuation,
}

impl PhyTxPowerOutcome {
    /// The place before its calibration: zero, as the vendor's initial
    /// data, but the attenuation the calibration starts from.
    pub const UNMEASURED: Self = Self {
        reference_codes: ReferenceCodes::UNMEASURED,
        power_curve: GainCurve::of([CurvePoint::ZERO; 3]),
        point_corrections: CurveCorrections::of([CurvePoint::ZERO; 3]),
        power_adjustment: GainAdjustment::new(0),
        final_attenuation: crate::tx::calibration::INITIAL_ATTENUATION,
    };
}

/// The proof that [`tx_power`] wrote its place; a reader borrows the
/// place from it.
#[derive(Debug)]
pub struct TxPowerWritten<'a> {
    place: &'a PhyTxPowerOutcome,
}

impl TxPowerWritten<'_> {
    /// The written place, to read.
    pub const fn place(&self) -> &PhyTxPowerOutcome {
        self.place
    }
}

/// Which branch of `phy_tx_pwctrl_init_cal_new` runs.
/// The adjustment of the TX power's target: the point's target is 56
/// minus it.
///
/// SOURCE: `phy_param[43]` = 0 (BLOB_LIBPHY_PHY_PARAM_INITIAL_20261223),
/// read by `phy_tx_pwctrl_init_cal_new` (+0x24).
const TARGET_ADJUSTMENT: u8 = 0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PhyTxPowerMode {
    /// Mode zero, `phy_tx_pwctrl_init`'s: in its own environment, the
    /// reference codes measured, the TX capacitance of each channel.
    Wifi,
    /// Mode one, `phy_bt_tx_pwctrl_init`'s: the parent owns the
    /// environment; channel six's capacitance once, the reference codes
    /// given.
    Bluetooth,
}

impl PhyTxPowerMode {
    /// Where the mode's field writes are recorded.
    const fn field_site(self) -> crate::record::WaitSite {
        match self {
            Self::Wifi => crate::record::WaitSite::TxPowerField,
            Self::Bluetooth => crate::record::WaitSite::BluetoothTxPowerField,
        }
    }

    /// Where the mode's table frequencies are recorded.
    const fn frequency_site(self) -> crate::record::WaitSite {
        match self {
            Self::Wifi => crate::record::WaitSite::TxPowerFrequency,
            Self::Bluetooth => crate::record::WaitSite::BluetoothTxPowerFrequency,
        }
    }

    const fn base_attenuation(self) -> ToneAttenuation {
        ToneAttenuation::from_quarters(match self {
            Self::Wifi => 52,
            Self::Bluetooth => 8,
        })
    }

    const fn tone_selector(self) -> crate::hardware::ToneSelector {
        match self {
            Self::Wifi => crate::hardware::ToneSelector::Calibration,
            Self::Bluetooth => crate::hardware::ToneSelector::Bluetooth,
        }
    }

    const fn adjustment_center(self) -> CurvePoint {
        CurvePoint(match self {
            Self::Wifi => 12,
            Self::Bluetooth => 10,
        })
    }

    const fn accepted_first_power(self) -> core::ops::RangeInclusive<CurvePoint> {
        CurvePoint::ZERO..=CurvePoint(match self {
            Self::Wifi => 16,
            Self::Bluetooth => 22,
        })
    }
}

/// The four tone conversions of a reference code.
const FOUR_SAMPLES: core::num::NonZeroU8 = match core::num::NonZeroU8::new(4) {
    Some(samples) => samples,
    None => panic!("four is not zero"),
};

/// The two tone conversions of each of a point's two measurements.
const TWO_SAMPLES: core::num::NonZeroU8 = match core::num::NonZeroU8::new(2) {
    Some(samples) => samples,
    None => panic!("two is not zero"),
};

/// The TX capacitance's byte, written whole.
const TX_CAP_BYTE: crate::analog::i2c::Byte = routed_byte!(TX_CAP_ADDRESS);

/// The most that a point asks for.
const MOST_REQUESTED: ToneAttenuation = ToneAttenuation::from_quarters(100);

/// The attenuation a point asks for: its base and its serial error,
/// within 0 to [`MOST_REQUESTED`].
const fn requested_attenuation(base: ToneAttenuation, serial_error: QuarterDb) -> ToneAttenuation {
    ToneAttenuation::from_quarters(crate::calibration::math::saturate_i8(
        (base.quarters() as i16).wrapping_add(serial_error.get()) as i32,
        MOST_REQUESTED.quarters(),
        0,
    ))
}

/// One point of `phy_rfcal_pwrctrl`, whole: up to ten iterations of the
/// tone at the requested attenuation and two measurements of two tone
/// conversions each, the serial error moved by the measured error until it
/// converges or the attenuation reaches its limit; then the tone stopped.
///
/// SOURCE: complete rev0 ROM `phy_rfcal_pwrctrl`, 462 bytes.
///
/// # Errors
///
/// [`PhyFault`]: a conversion's poll never saw ready; the tone
/// is not stopped and the record keeps `site`.
pub(crate) fn power_control_point<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess,
    request: PhyPowerControlPointRequest,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyPowerControlPointOutcome, PhyFault> {
    // SOURCE: `phy_tx_pwctrl_init_cal_new` forces the vendor's
    // `phy_param[0x1aa] = 1` around all three point searches: the point's
    // conversions clear the arm after ready.
    let arm = crate::tx::sar::ToneArm::Cleared;
    let base = i16::from(request.base_attenuation.quarters());
    let mut serial_error = i16::from(request.initial_attenuation.quarters()).wrapping_sub(base);
    let mut previous_error = 2_i16;
    let mut iteration = 0_u8;
    loop {
        let requested =
            requested_attenuation(request.base_attenuation, QuarterDb::new(serial_error));
        crate::hardware::configure_phy_power_control_tone(
            registers,
            request.tone_selector,
            requested,
        );
        let mut powers = [SixteenthDb::new(0); 2];
        for power in &mut powers {
            let sample = crate::tx::sar::tone_sar::<K>(
                counter,
                registers,
                TWO_SAMPLES,
                crate::tx::sar::ReadyPoll::Tone,
                arm,
                record,
                site,
            )?;
            *power = phy_tx_power_db(sample, request.reference_codes);
        }
        let [first, second] = powers;
        let error = crate::calibration::math::saturate_i16(
            i32::from(
                average_measured_power(first, second)
                    .above(request.target)
                    .get(),
            ),
            24,
            -24,
        );
        let converged = (error == 0 && iteration != 0) || (error == -1 && previous_error == 1);
        let hit_limit = (requested == ToneAttenuation::ZERO && error < 0)
            || (requested == MOST_REQUESTED && error > 0);
        if converged || hit_limit || iteration.wrapping_add(1) == POWER_CONTROL_MAX_ITERATIONS {
            crate::hardware::stop_phy_power_detector_tone(registers);
            // Complete ROM `phy_rfcal_pwrctrl` saturates only values below
            // -24. Wi-Fi's baseline 52 naturally caps the positive side at
            // 48, while Bluetooth's baseline 8 legitimately reaches 92.
            let raw = i16::from(requested.quarters()).wrapping_sub(base);
            return Ok(PhyPowerControlPointOutcome {
                // The ROM's byte store of the correction, -24 at least.
                correction: CurvePoint(crate::calibration::math::low_i8(i32::from(raw.max(-24)))),
                attenuation: requested,
                iterations: iteration.wrapping_add(1),
            });
        }
        let mut serial = serial_error.wrapping_add(error);
        if !(-2..=2).contains(&error) {
            serial = serial.wrapping_sub(error >> 2);
        }
        serial_error = serial;
        previous_error = error;
        iteration = iteration.wrapping_add(1);
    }
}

/// What the points of a calibration found so far.
struct Points {
    reference_codes: ReferenceCodes,
    power_curve: [CurvePoint; 3],
    point_corrections: [CurvePoint; 3],
    attenuation: ToneAttenuation,
}

/// `phy_tx_pwctrl_init`, whole: `phy_tx_pwctrl_init_cal_new` in `mode`,
/// its result written into `place`.
/// Wi-Fi in the TX calibration's environment
/// ([`crate::tx::calibration::TxCalibration`]): for each of channels 1, 6
/// and 11 its table frequency and its capacitance, on the first the two
/// reference codes, then its point ([`power_control_point`]). Bluetooth,
/// in its parent's environment: channel six's capacitance, then for each
/// channel its table frequency and its point. Then the power adjustment
/// from the first point.
///
/// # Errors
///
/// [`PhyFault`]: a force test of the environment ran out;
/// [`PhyFault`] or [`PhyFault`]: a table
/// frequency or the capacitance's write; [`PhyFault`]: a
/// conversion, the record keeping `site`. The environment is left on
/// every way out.
pub(crate) fn tx_power<
    'a,
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
    parameters: &PhyTxPowerParameters,
    mode: PhyTxPowerMode,
    place: &'a mut PhyTxPowerOutcome,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<TxPowerWritten<'a>, PhyFault> {
    let points = match mode {
        PhyTxPowerMode::Wifi => crate::scope::within(
            crate::tx::calibration::TxCalibration::<K, _>::new(
                counter,
                registers,
                record,
                parameters.environment,
                crate::record::WaitSite::TxPowerEnvironment,
            ),
            |environment| {
                let (registers, record) = environment.parts();
                calibrate::<K>(counter, registers, parameters, mode, record, site)
            },
        )?,
        PhyTxPowerMode::Bluetooth => {
            calibrate::<K>(counter, registers, parameters, mode, record, site)?
        }
    };
    // The first point outside the mode's accepted range shifts every
    // point and the adjustment by its distance from the mode's centre.
    let shift = shift_of(mode, points.power_curve[0]);
    let power_curve = GainCurve::of(
        points
            .power_curve
            .map(|point| CurvePoint(point.0.wrapping_sub(shift.0))),
    );
    // The ROM's byte store of the adjustment.
    let power_adjustment = GainAdjustment::new(crate::calibration::math::low_i8(i32::from(
        56_i16
            .wrapping_sub(i16::from(TARGET_ADJUSTMENT))
            .wrapping_add(i16::from(shift.0)),
    )));
    *place = PhyTxPowerOutcome {
        reference_codes: points.reference_codes,
        power_curve,
        point_corrections: CurveCorrections::of(points.point_corrections),
        power_adjustment,
        final_attenuation: points.attenuation,
    };
    Ok(TxPowerWritten { place })
}

/// The shift of every point when the first lies outside the mode's
/// accepted range: its distance from the mode's centre, within ±40.
fn shift_of(mode: PhyTxPowerMode, first: CurvePoint) -> CurvePoint {
    if mode.accepted_first_power().contains(&first) {
        CurvePoint::ZERO
    } else {
        CurvePoint(crate::calibration::math::saturate_i8(
            // Two bytes: no wrap.
            i32::from(first.0).wrapping_sub(i32::from(mode.adjustment_center().0)),
            40,
            -40,
        ))
    }
}

/// `phy_tx_pwctrl_init_cal_new`'s channels, in the environment its mode
/// names.
fn calibrate<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess,
    parameters: &PhyTxPowerParameters,
    mode: PhyTxPowerMode,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<Points, PhyFault> {
    let mut points = Points {
        reference_codes: parameters.reference_codes,
        power_curve: [CurvePoint::ZERO; 3],
        point_corrections: [CurvePoint::ZERO; 3],
        attenuation: parameters.initial_attenuation,
    };
    if let PhyTxPowerMode::Bluetooth = mode {
        crate::analog::i2c::write_byte(
            counter,
            registers,
            TX_CAP_BYTE,
            parameters.capacitance.at(CHANNEL_SIX).command().get(),
            record,
            mode.field_site(),
        )?;
    }
    let mut channel = Some(PointChannel::FIRST);
    while let Some(this) = channel {
        crate::analog::rfpll::set_table_frequency::<K>(
            counter,
            registers,
            this.read(&CHANNEL_FREQUENCIES),
            record,
            mode.frequency_site(),
        )?;
        if mode == PhyTxPowerMode::Wifi {
            crate::analog::i2c::write_byte(
                counter,
                registers,
                TX_CAP_BYTE,
                parameters
                    .capacitance
                    .at(this.read(&CHANNEL_FREQUENCIES))
                    .command()
                    .get(),
                record,
                mode.field_site(),
            )?;
            if this == PointChannel::FIRST {
                // REDUNDANT: the reference codes measured again: the power
                // detector measured them as the TX chain's second procedure
                // (`tx::power_detector::pwdet`), and Wi-Fi's TX power
                // replaces them here, before its first control point, so it
                // uses only its own (Bluetooth's mode keeps the given ones).
                // Not known: whether the first set would serve; this one is
                // measured under another state (the capacitance written, the
                // first point's channel), so it stays.
                points.reference_codes = reference_codes::<K>(counter, registers, record, site)?;
                // SOURCE: libphy `phy_tx_pwctrl_init` calls
                // `phy_set_channel_rfpll_freq_new` and `phy_set_txcap_reg`,
                // then `phy_pwdet_ref_code`, then `phy_tx_pwctrl_init_cal_new`,
                // which calls them again before its first point
                // (`phy_rfcal_pwrctrl`): the channel switched again, its enable
                // pulse (`phy_freq_chan_en_sw`) a strobe of the frequency
                // control, and the capacitance written again. Repeated as the
                // vendor's: that the strobe after the reference tone changes
                // nothing is not shown.
                crate::analog::rfpll::set_table_frequency::<K>(
                    counter,
                    registers,
                    this.read(&CHANNEL_FREQUENCIES),
                    record,
                    mode.frequency_site(),
                )?;
                crate::analog::i2c::write_byte(
                    counter,
                    registers,
                    TX_CAP_BYTE,
                    parameters
                        .capacitance
                        .at(this.read(&CHANNEL_FREQUENCIES))
                        .command()
                        .get(),
                    record,
                    mode.field_site(),
                )?;
            }
        }
        let base_attenuation = mode.base_attenuation();
        let outcome = power_control_point::<K>(
            counter,
            registers,
            PhyPowerControlPointRequest {
                target: QuarterDb::new(56_i16.wrapping_sub(i16::from(TARGET_ADJUSTMENT))),
                tone_selector: mode.tone_selector(),
                base_attenuation,
                initial_attenuation: points.attenuation,
                reference_codes: points.reference_codes,
            },
            record,
            site,
        )?;
        *this.slot(&mut points.point_corrections) = outcome.correction;
        let point = if this.get() == 1 {
            CurvePoint(outcome.correction.0.wrapping_add(2))
        } else {
            outcome.correction
        };
        *this.slot(&mut points.power_curve) = point;
        // The ROM's byte store of the sum.
        points.attenuation =
            ToneAttenuation::from_quarters(point.0.wrapping_add(base_attenuation.quarters()));
        channel = this.next();
    }
    Ok(points)
}

/// The SAR's two reference codes: the reference tone, then for each code
/// its control written and four tone conversions; then the last control.
fn reference_codes<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<ReferenceCodes, PhyFault> {
    let [first, second, last] = REFERENCE_CONTROLS;
    crate::hardware::configure_phy_power_control_tone(
        registers,
        crate::hardware::ToneSelector::Calibration,
        ToneAttenuation::from_quarters(0x50),
    );
    let mut codes = [SarCode::new(0); 2];
    for (code, control) in codes.iter_mut().zip([first, second]) {
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
            .set_power_detector_reference(control);
        *code = crate::tx::sar::tone_sar::<K>(
            counter,
            registers,
            FOUR_SAMPLES,
            crate::tx::sar::ReadyPoll::Tone,
            crate::tx::calibration::TONE_ARM,
            record,
            site,
        )?;
    }
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .set_power_detector_reference(last);
    Ok(ReferenceCodes::of(codes))
}

#[cfg(test)]
mod tests;
