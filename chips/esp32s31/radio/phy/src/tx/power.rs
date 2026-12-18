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
    fault::PhyFault,
    tx::calibration::{PhyTxCalibrationParameters, phy_tx_power_db},
};
use oer_portable_bounded::Index;

/// Number of signed quarter-unit targets consumed by the rev0 rate mapping.
pub const PHY_TX_TARGET_POWER_COUNT: usize = 18;

/// Calibrated PHY gain-table indices for one MAC rate.
///
/// These are signed table indices after division of the PHY quarter-unit
/// target by four. They are not dBm.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxTargetPowerPair {
    pub primary: i8,
    pub alternate: i8,
}

impl PhyTxTargetPowerPair {
    pub const ZERO: Self = Self {
        primary: 0,
        alternate: 0,
    };
}

/// The cap the tuned channel puts on every rate's target, beside the
/// application's maximum: none, or channel 14's with its option on.
/// The PHY answers it from the channel it tuned
/// ([`crate::PhyState::channel_power_cap`]); nothing keeps it.
///
/// SOURCE: pinned `libphy.a`, `phy_chan14_mic_cfg_new`: with channel 14's
/// option on (`phy_param[38]`), a switch to channel 14 calls
/// `phy_set_most_tpw(phy_param[36])`, and `phy_param[36]` is 0x30 in the
/// library's `.data`, written by nobody; any other channel calls
/// `phy_set_most_tpw(phy_param[6])`. `phy_set_most_tpw` stores its
/// argument into `phy_param[6]`, which the ROM's `phy_get_chan_target_power`
/// reads as every rate's maximum (`phy_wifi_get_target_power`,
/// `phy_get_most_tpw`; oer-notes
/// `research/633-channel-14-branch-cells-2026-12-12.md`).
///
/// **What the vendor does otherwise, and ours does not.** The vendor keeps
/// the cap in the application's own cell: after one switch to channel 14
/// the maximum stays 0x30 on every channel until the application calls
/// `wifi_set_max_tpw` again. Ours keeps the application's maximum
/// ([`PhyTxTargetPowerProfile`]) and the channel's cap apart and takes the
/// lesser where the table is built, so on channels 1 to 13 after a visit to
/// 14 the maximum is the application's. On channels 1 to 13 without a visit
/// to 14 the two agree. The owner's word, 2026-12-12 (tasks/633). Not shown
/// on a board: no frame is sent on channel 14 without the owner's word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyChannelPowerCap {
    /// No cap beyond the application's maximum.
    None,
    /// Channel 14 with its option on: `phy_param[36]`, 0x30 quarter dBm.
    Channel14Mic,
}

impl PhyChannelPowerCap {
    /// The cap in quarter dBm, the unit of [`PhyTxTargetPowerProfile`]'s
    /// targets; none for no cap.
    const fn quarter_dbm(self) -> Option<i8> {
        match self {
            Self::None => None,
            Self::Channel14Mic => Some(0x30),
        }
    }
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
    maximum: i8,
    target: [i8; PHY_TX_TARGET_POWER_COUNT],
}

impl PhyTxTargetPowerProfile {
    /// The profile the product transmits with: the vendor init data's
    /// per-rate targets in quarter dBm, and their calibrated maximum.
    ///
    /// SOURCE: the maximum is `phy_param[6]` = 0x54 of the pinned libphy
    /// `phy_init.o`, read by `phy_chan14_mic_cfg_new` and stored by
    /// `phy_set_most_tpw` (oer-notes/research/620-step2-2026-12-07.md,
    /// section 1); the targets are the profile the vendor init selects.
    pub const PRODUCTION: Self = Self {
        maximum: 0x54,
        target: [
            0x50, 0x50, 0x50, 0x50, 0x4c, 0x48, 0x50, 0x50, 0x4c, 0x48, 0x40, 0x3c, 0x3c, 0x3c,
            0x4c, 0x4c, 0x48, 0x44,
        ],
    };

    #[cfg(test)]
    pub(crate) const fn new(maximum: i8, target: [i8; PHY_TX_TARGET_POWER_COUNT]) -> Self {
        Self { maximum, target }
    }

    /// The largest calibrated target power over every rate, in quarter dBm:
    /// the most the PHY tunes any transmission to.
    pub fn highest_quarter_dbm(&self) -> i8 {
        // The targets are eighteen: the fold's start is below or equal to
        // every one of them, so the result is the largest target.
        self.target.iter().copied().fold(i8::MIN, i8::max)
    }

    /// Apply the transmit-power ceiling expressed in quarter-dBm: the least of
    /// the regulatory domain's, the board's and the chip's limits.
    ///
    /// This is the source-owned equivalent of the limit installed by
    /// `esp_wifi_set_max_tx_power`: the PHY init-data ceiling and the runtime
    /// ceiling are both quarter-dBm values and the smaller one bounds every
    /// rate before `phy_get_max_pwr` converts it to the integer power code.
    ///
    /// SOURCE: `esp32s31_rev0_rom.elf::phy_get_target_pwr` clamps the
    /// signed per-rate target before `phy_get_max_pwr` arithmetic-shifts it by
    /// two; `libpp.a[hal_mac_tx.o]::hal_set_tx_pwr` publishes the
    /// resulting per-rate byte. The pinned ESP32-S31 vendor stack running on
    /// hardware confirms that a quarter-dBm limit of 20 produces table byte 5
    /// and `TX_Q0_POWER=0x0505_0005`.
    pub fn with_maximum_quarter_dbm(mut self, maximum_quarter_dbm: i8) -> Self {
        self.maximum = self.maximum.min(maximum_quarter_dbm);
        self
    }

    /// Produce the two calibrated indices returned by the ROM root for a
    /// rate, every target under the application's maximum and `cap`, the
    /// tuned channel's.
    ///
    /// Codes 32..=40 map beyond the recovered 18-byte target array and are
    /// reserved by the current MAC tables. They fail closed to zero instead of
    /// indexing outside owned state as the ROM routine can.
    pub fn pair(&self, rate: u8, cap: PhyChannelPowerCap) -> PhyTxTargetPowerPair {
        let Some(slots) = RATE_TARGETS.get(usize::from(rate)).copied().flatten() else {
            return PhyTxTargetPowerPair::ZERO;
        };
        // The calibrated maximum, lowered by the regulatory ceiling
        // (`with_maximum_quarter_dbm`) and by the channel's cap, bounds every
        // signed target.
        let maximum = match cap.quarter_dbm() {
            Some(cap) => self.maximum.min(cap),
            None => self.maximum,
        };
        let target = |slot: TargetSlot| self.at(slot).min(maximum);
        PhyTxTargetPowerPair {
            primary: target(slots.primary) >> 2,
            alternate: target(slots.alternate) >> 2,
        }
    }

    /// The target of `slot`: each slot names one element of the array.
    const fn at(&self, slot: TargetSlot) -> i8 {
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

/// A rate's two target slots: the primary and its alternate.
#[derive(Clone, Copy)]
struct TargetSlots {
    primary: TargetSlot,
    alternate: TargetSlot,
}

/// Every MAC rate code up to the last mapped one (42), each with its slots
/// or `None` for the reserved codes; built in a const item, so a mapping
/// past the targets fails the build.
const RATE_TARGETS: [Option<TargetSlots>; 43] = {
    let mut table = [None; 43];
    // Each rate's place in turn, walked as a slice.
    let mut rest: &mut [Option<TargetSlots>] = &mut table;
    let mut rate = 0;
    while let [place, later @ ..] = rest {
        if let Some(index) = rate_to_target_index(rate) {
            // The alternate of indices 6..=9 is the target eight further
            // on, as the profile's `pair` read it before this table.
            let alternate = if index >= 6 && index <= 9 {
                index + 8
            } else {
                index
            };
            *place = match (TargetSlot::of(index), TargetSlot::of(alternate)) {
                (Some(primary), Some(alternate)) => Some(TargetSlots { primary, alternate }),
                _ => panic!("a rate maps past the recovered targets"),
            };
        }
        rate += 1;
        rest = later;
    }
    table
};

const fn rate_to_target_index(rate: u8) -> Option<usize> {
    let index = match rate {
        0..=7 => ((rate >> 1) & 1) as usize,
        8 => 5,
        9 => 4,
        10 => 3,
        11 => 2,
        12 => 5,
        13 => 4,
        14 => 3,
        15 => 2,
        // Three bits plus six, and a rate of at least 24 less 14: no wrap.
        // The ROM shifts the rate as a signed byte; below 128 that shift is
        // the unsigned one.
        16..=23 => (((rate >> 1) & 7).wrapping_add(6)) as usize,
        24..=31 => rate.wrapping_sub(14) as usize,
        41 | 42 => 0,
        _ => return None,
    };
    Some(index)
}

const TX_CAP_ADDRESS: Address = analog_i2c::txrf::tx_capacitor_low::ADDRESS;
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

const fn average_measured_power(first: i16, second: i16) -> i16 {
    let average = first.wrapping_add(second).wrapping_add(4) >> 3;
    if average < 0 { 0 } else { average }
}

/// Channel six's TX capacitance written, whole, as vendor
/// `phy_bt_tx_gain_init` does before its Bluetooth calibration children.
///
/// # Errors
///
/// [`PhyFault`]: the write's bus wait ran out; the record keeps
/// [`crate::record::WaitSite::BluetoothTxCapField`].
pub(crate) fn bluetooth_tx_cap<
    K: oer_portable_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    capacitance: [u8; 6],
    record: &mut crate::record::PhyRecord,
) -> Result<(), PhyFault> {
    crate::analog::i2c::write_byte(
        counter,
        registers,
        TX_CAP_BYTE,
        crate::channel::tx_cap_value(CHANNEL_SIX, capacitance),
        record,
        crate::record::WaitSite::BluetoothTxCapField,
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyPowerControlPointRequest {
    pub target: i16,
    pub tone_selector: crate::hardware::ToneSelector,
    pub base_attenuation: i16,
    pub initial_serial_error: i16,
    pub reference_codes: [i16; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyPowerControlPointOutcome {
    pub correction: i8,
    pub attenuation: u8,
    pub iterations: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxPowerParameters {
    pub environment: PhyTxCalibrationParameters,
    pub capacitance: [u8; 6],
    pub initial_attenuation: u8,
    /// Existing SAR reference codes. Wi-Fi replaces these during its
    /// reference phase; Bluetooth consumes the values established earlier in
    /// the shared cold-calibration graph.
    pub reference_codes: [i16; 2],
}

/// The TX power's place, twelve bytes: written whole by [`tx_power`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PhyTxPowerOutcome {
    pub reference_codes: [i16; 2],
    pub power_curve: [i8; 3],
    pub point_corrections: [i8; 3],
    pub power_adjustment: i8,
    pub final_attenuation: u8,
}

impl PhyTxPowerOutcome {
    /// The place before its calibration: zero, as the vendor's initial
    /// data, but the attenuation the calibration starts from.
    pub const UNMEASURED: Self = Self {
        reference_codes: [0; 2],
        power_curve: [0; 3],
        point_corrections: [0; 3],
        power_adjustment: 0,
        final_attenuation: crate::tx::calibration::INITIAL_ATTENUATION,
    };

    /// The final attenuation as the TX IQ's initialization reads it: the
    /// byte read signed, which its saturation then holds to 0 to 0x78.
    pub(crate) const fn iq_initial_attenuation(&self) -> i8 {
        self.final_attenuation.cast_signed()
    }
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
/// SOURCE: pinned libphy `phy_init.o`, the initial `.data` of
/// `phy_param[43]` = 0, the same in the 22 vendor calibration blobs of
/// tasks/601, read by `phy_tx_pwctrl_init_cal_new` (+0x24)
/// (oer-notes/research/620-step2-2026-12-07.md, section 1).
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

    const fn base_attenuation(self) -> i16 {
        match self {
            Self::Wifi => 52,
            Self::Bluetooth => 8,
        }
    }

    const fn tone_selector(self) -> crate::hardware::ToneSelector {
        match self {
            Self::Wifi => crate::hardware::ToneSelector::Calibration,
            Self::Bluetooth => crate::hardware::ToneSelector::Bluetooth,
        }
    }

    const fn adjustment_center(self) -> i16 {
        match self {
            Self::Wifi => 12,
            Self::Bluetooth => 10,
        }
    }

    const fn accepted_first_power(self) -> core::ops::RangeInclusive<i16> {
        match self {
            Self::Wifi => 0..=16,
            Self::Bluetooth => 0..=22,
        }
    }
}

/// The SAR's reference control before each reference measurement and
/// after the last.
const REFERENCE_CONTROLS: [u16; 3] = [0, 0x5555, 0xaaaa];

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

/// The attenuation a point asks for: its base and its serial error,
/// within 0 to 100.
const fn requested_attenuation(base_attenuation: i16, serial_error: i16) -> u8 {
    crate::calibration::math::saturate_u8(
        base_attenuation.wrapping_add(serial_error) as i32,
        100,
        0,
    )
}

/// The longest [`power_control_point`] spins: its iterations, each two
/// measurements of two tone conversions.
#[cfg(test)]
pub(crate) const POWER_CONTROL_POINT_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        POWER_CONTROL_MAX_ITERATIONS as u64 * 4 * crate::tx::sar::TONE_CONVERSION_BOUND.as_micros(),
    );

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
    K: oer_portable_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    request: PhyPowerControlPointRequest,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyPowerControlPointOutcome, PhyFault> {
    // SOURCE: `phy_tx_pwctrl_init_cal_new` forces the vendor's
    // `phy_param[0x1aa] = 1` around all three point searches: the point's
    // conversions clear the arm after ready.
    let arm = crate::tx::sar::ToneArm::Cleared;
    let mut serial_error = request.initial_serial_error;
    let mut previous_error = 2_i16;
    let mut iteration = 0_u8;
    loop {
        let requested = requested_attenuation(request.base_attenuation, serial_error);
        crate::hardware::configure_phy_power_control_tone(
            registers,
            request.tone_selector,
            requested,
        );
        let mut powers = [0_i16; 2];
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
            i32::from(average_measured_power(first, second).wrapping_sub(request.target)),
            24,
            -24,
        );
        let converged = (error == 0 && iteration != 0) || (error == -1 && previous_error == 1);
        let hit_limit = (requested == 0 && error < 0) || (requested == 100 && error > 0);
        if converged || hit_limit || iteration.wrapping_add(1) == POWER_CONTROL_MAX_ITERATIONS {
            crate::hardware::stop_phy_power_detector_tone(registers);
            // Complete ROM `phy_rfcal_pwrctrl` saturates only values below
            // -24. Wi-Fi's baseline 52 naturally caps the positive side at
            // 48, while Bluetooth's baseline 8 legitimately reaches 92.
            let raw = i16::from(requested).wrapping_sub(request.base_attenuation);
            return Ok(PhyPowerControlPointOutcome {
                // The ROM's byte store of the correction, -24 at least.
                correction: crate::calibration::math::low_i8(i32::from(raw.max(-24))),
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

/// The longest [`tx_power`]'s calibration spins: the environment's two
/// ends, each channel's table frequency, capacitance write and point, the
/// two reference codes, and the first channel's frequency and capacitance
/// written again after them.
#[cfg(test)]
pub(crate) const TX_POWER_BOUND: oer_portable_time::Duration = {
    let byte_write = crate::analog::i2c::COMMAND_WAITS * crate::wait::poll::OBSERVATION_MICROS;
    oer_portable_time::Duration::from_micros(
        crate::tx::calibration::ENTER_TX_CALIBRATION_BOUND.as_micros()
            + crate::tx::calibration::EXIT_TX_CALIBRATION_BOUND.as_micros()
            + CHANNEL_FREQUENCIES.len() as u64
                * (crate::analog::rfpll::SET_TABLE_FREQUENCY_BOUND.as_micros()
                    + byte_write
                    + POWER_CONTROL_POINT_BOUND.as_micros())
            + crate::analog::rfpll::SET_TABLE_FREQUENCY_BOUND.as_micros()
            + byte_write
            + 2 * 4 * crate::tx::sar::TONE_CONVERSION_BOUND.as_micros(),
    )
};

/// What the points of a calibration found so far.
struct Points {
    reference_codes: [i16; 2],
    power_curve: [i8; 3],
    point_corrections: [i8; 3],
    attenuation: u8,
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
    K: oer_portable_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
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
    let power_curve = points.power_curve.map(|point| point.wrapping_sub(shift));
    // The ROM's byte store of the adjustment.
    let power_adjustment = crate::calibration::math::low_i8(i32::from(
        56_i16
            .wrapping_sub(i16::from(TARGET_ADJUSTMENT))
            .wrapping_add(i16::from(shift)),
    ));
    *place = PhyTxPowerOutcome {
        reference_codes: points.reference_codes,
        power_curve,
        point_corrections: points.point_corrections,
        power_adjustment,
        final_attenuation: points.attenuation,
    };
    Ok(TxPowerWritten { place })
}

/// The shift of every point when the first lies outside the mode's
/// accepted range: its distance from the mode's centre, within ±40.
fn shift_of(mode: PhyTxPowerMode, first: i8) -> i8 {
    let first = i16::from(first);
    if mode.accepted_first_power().contains(&first) {
        0
    } else {
        crate::calibration::math::saturate_i8(
            i32::from(first.wrapping_sub(mode.adjustment_center())),
            40,
            -40,
        )
    }
}

/// `phy_tx_pwctrl_init_cal_new`'s channels, in the environment its mode
/// names.
fn calibrate<K: oer_portable_settle::SettleCounter + crate::wait::WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    parameters: &PhyTxPowerParameters,
    mode: PhyTxPowerMode,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<Points, PhyFault> {
    let mut points = Points {
        reference_codes: parameters.reference_codes,
        power_curve: [0; 3],
        point_corrections: [0; 3],
        attenuation: parameters.initial_attenuation,
    };
    if let PhyTxPowerMode::Bluetooth = mode {
        crate::analog::i2c::write_byte(
            counter,
            registers,
            TX_CAP_BYTE,
            crate::channel::tx_cap_value(CHANNEL_SIX, parameters.capacitance),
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
                crate::channel::tx_cap_value(
                    this.read(&CHANNEL_FREQUENCIES),
                    parameters.capacitance,
                ),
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
                // (`phy_rfcal_pwrctrl`): the channel switched again, its
                // enable pulse (`phy_freq_chan_en_sw`) a strobe of the
                // frequency control, and the capacitance written again
                // (oer-notes/research/671-five-blocks-read-2026-12-13.md,
                // D). Repeated as the vendor's: that the strobe after the
                // reference tone changes nothing is not shown.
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
                    crate::channel::tx_cap_value(
                        this.read(&CHANNEL_FREQUENCIES),
                        parameters.capacitance,
                    ),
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
                target: 56_i16.wrapping_sub(i16::from(TARGET_ADJUSTMENT)),
                tone_selector: mode.tone_selector(),
                base_attenuation,
                initial_serial_error: i16::from(points.attenuation).wrapping_sub(base_attenuation),
                reference_codes: points.reference_codes,
            },
            record,
            site,
        )?;
        *this.slot(&mut points.point_corrections) = outcome.correction;
        let point = if this.get() == 1 {
            outcome.correction.wrapping_add(2)
        } else {
            outcome.correction
        };
        *this.slot(&mut points.power_curve) = point;
        // The ROM's byte stores of the base and of the sum.
        points.attenuation = point
            .wrapping_add(crate::calibration::math::low_i8(i32::from(
                base_attenuation,
            )))
            .cast_unsigned();
        channel = this.next();
    }
    Ok(points)
}

/// The SAR's two reference codes: the reference tone, then for each code
/// its control written and four tone conversions; then the last control.
fn reference_codes<K: oer_portable_settle::SettleCounter + crate::wait::WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<[i16; 2], PhyFault> {
    use oer_chips_esp32s31_hal::radio::phy::power_detector::write_reference;
    let [first, second, last] = REFERENCE_CONTROLS;
    crate::hardware::configure_phy_power_control_tone(
        registers,
        crate::hardware::ToneSelector::Calibration,
        0x50,
    );
    let mut codes = [0_i16; 2];
    for (code, control) in codes.iter_mut().zip([first, second]) {
        write_reference(registers, control);
        *code = crate::tx::sar::tone_sar::<K>(
            counter,
            registers,
            FOUR_SAMPLES,
            crate::tx::sar::ReadyPoll::Tone,
            crate::tx::calibration::TONE_ARM,
            record,
            site,
        )?
        .cast_signed();
    }
    write_reference(registers, last);
    Ok(codes)
}

#[cfg(test)]
mod tests;
