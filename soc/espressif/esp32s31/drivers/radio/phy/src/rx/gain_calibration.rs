//! Rust-owned ESP32-S31 RX gain DC-calibration primitives.
//!
//! The one-step control flow is recovered from archive
//! `phy_pbus_rx_dco_cal_1step_new`; its measurement children are rev0 ROM
//! `phy_rxdc_est_min` and `phy_dc_iq_est`.
//! Pure search arithmetic and result vocabulary. The RX gain's procedure
//! (`super::gain`) owns hardware command ordering, settles, readiness and
//! coefficient handoff.

mod quality;
use oer_ip_espressif_fe_block::pbus_memory::{EncodedReceiveGain, MixerDigitalGain};
pub use quality::PhyRxGainDcQuality;

use crate::{
    calibration::estimator::{DcOffset, WholeDb},
    rx::dc_offset::{CodeStep, LeastPower, ReceiveDcPair},
};
use oer_ip_espressif_fe_block::pbus::ForceTest;
use oer_ip_espressif_fe_block::{
    pbus::PbusPoint,
    registers::pbus_command::{Path as PbusPath, Selector},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRxDcCalibrationStage {
    Radio,
    Baseband,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxDcCalibrationRequest {
    /// The calibration bank the search fills.
    pub bank: PhyRxGainDcBank,
    pub stage: PhyRxDcCalibrationStage,
    pub window: crate::calibration::estimator::Window,
    pub initial: ReceiveDcPair,
    pub correction: Correction,
    pub rx_saturation: crate::rx::saturation::RxSaturation,
}

/// How far a baseband round may move each code: the whole correction, or
/// at most five codes (the Wi-Fi bank above its second gain, as
/// `phy_pbus_rx_dco_cal_1step_new` limits it).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Correction {
    Whole,
    Saturated,
}

/// Which of a baseband round's two measurements: the low level's, kept
/// as the reference, or the high level's, against which it is weighed.
/// A radio round measures once, at the low level.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DcLevel {
    Low,
    High,
}

/// How a search ended: converged, or at its iteration limit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Convergence {
    Converged,
    Limited,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxDcCalibrationOutcome {
    pub request: PhyRxDcCalibrationRequest,
    pub dc: ReceiveDcPair,
    pub iterations: u8,
    pub converged: Convergence,
    pub readiness_activity_edges: u16,
}

const fn saturate_signed_5(step: CodeStep) -> CodeStep {
    CodeStep::new(crate::calibration::math::saturate_signed(step.get(), 5, -5))
}

/// By how many halvings of an observed offset the code is corrected.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Slope(u32);

impl Slope {
    /// The radio stage's: `population` less two, and none below that.
    const fn of(population: crate::rx::dc_offset::ControlPopulation) -> Self {
        Self(population.get().saturating_sub(2))
    }

    /// So many halvings, for a test.
    #[cfg(test)]
    pub(crate) const fn halvings(halvings: u32) -> Self {
        Self(halvings)
    }
}

/// Exact non-I/O correction arithmetic from `phy_pbus_rx_dco_cal_1step_new`:
/// an observation below the threshold contributes no correction.
pub(crate) const fn rx_dc_calibration_correction(
    delta: DcOffset,
    threshold: DcOffset,
    slope: Slope,
) -> CodeStep {
    if delta.size().get() >= threshold.get() {
        CodeStep::new(delta.get() >> slope.0)
    } else {
        CodeStep::NONE
    }
}

/// ROM `phy_pbus_rx_dco_cal_1step_new` keeps one output slot for the
/// baseband low search and one for the radio or baseband high search. Both
/// start cleared and keep the last search's estimate across iterations,
/// because `phy_rxdc_est_min` writes a slot only for an admitted estimate.
/// The ROM never initializes the radio slot, so it reads stack contents
/// before the first admitted radio estimate; Rust starts it cleared.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct PhyRxDcCalibrationPolicyState {
    pub(super) current: ReceiveDcPair,
    pub(super) iteration: u8,
    pub(super) low: crate::rx::dc_offset::PhyRxDcLeast,
    pub(super) measurement: crate::rx::dc_offset::PhyRxDcLeast,
    pub(super) readiness_activity_edges: u16,
}

/// What one measurement of a search's round leads to: a baseband round's
/// low level kept as its reference, another round, or the search's end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Round {
    LowKept,
    Again,
    Complete(PhyRxDcCalibrationOutcome),
}

impl PhyRxDcCalibrationPolicyState {
    pub(super) const fn new(initial: ReceiveDcPair) -> Self {
        Self {
            current: initial,
            iteration: 0,
            low: crate::rx::dc_offset::PhyRxDcLeast {
                i: DcOffset::new(0),
                q: DcOffset::new(0),
                power: LeastPower::Of(WholeDb::new(0)),
            },
            measurement: crate::rx::dc_offset::PhyRxDcLeast {
                i: DcOffset::new(0),
                q: DcOffset::new(0),
                power: LeastPower::Of(WholeDb::new(0)),
            },
            readiness_activity_edges: 0,
        }
    }

    pub(super) fn accept(
        &mut self,
        request: PhyRxDcCalibrationRequest,
        population: crate::rx::dc_offset::ControlPopulation,
        threshold: DcOffset,
        level: DcLevel,
        estimate: crate::rx::dc_offset::PhyRxDcLeast,
        readiness_activity_edges: u16,
    ) -> Round {
        self.readiness_activity_edges = self
            .readiness_activity_edges
            .wrapping_add(readiness_activity_edges);
        if request.stage == PhyRxDcCalibrationStage::Baseband && level == DcLevel::Low {
            self.low = estimate;
            return Round::LowKept;
        }
        self.measurement = estimate;

        let (delta_i, delta_q, power, slope) = match request.stage {
            PhyRxDcCalibrationStage::Radio => (
                estimate.i,
                estimate.q,
                estimate.power,
                Slope::of(population),
            ),
            PhyRxDcCalibrationStage::Baseband => (
                estimate.i.from(self.low.i),
                estimate.q.from(self.low.q),
                estimate.power.max(self.low.power),
                if request.bank == PhyRxGainDcBank::Shared {
                    SHARED_BASEBAND_SLOPE
                } else {
                    WIFI_BASEBAND_SLOPE
                },
            ),
        };

        let mut correction_i = rx_dc_calibration_correction(delta_i, threshold, slope);
        let mut correction_q = rx_dc_calibration_correction(delta_q, threshold, slope);
        if request.stage == PhyRxDcCalibrationStage::Baseband {
            if power >= LeastPower::Of(WholeDb::new(45)) {
                correction_i = CodeStep::NONE;
                correction_q = CodeStep::NONE;
            }
            if request.correction == Correction::Saturated {
                correction_i = saturate_signed_5(correction_i);
                correction_q = saturate_signed_5(correction_q);
            }
        }

        let converged = delta_i.size() <= threshold
            && delta_q.size() <= threshold
            && power < LeastPower::Of(WholeDb::new(46));
        // ROM `phy_pbus_rx_dco_cal_1step_new` stores the codes it forces at
        // the start of each iteration into its caller's output and returns
        // that output, so the correction of the final unconverged iteration
        // is computed but never published.
        // An iteration count stays below its limit: no wrap.
        let last = self.iteration.wrapping_add(1) >= maximum_iterations(request.stage);
        if !converged && !last {
            if delta_i.size() > threshold {
                self.current.i = self.current.i.less(correction_i);
            }
            if delta_q.size() > threshold {
                self.current.q = self.current.q.less(correction_q);
            }
        }

        self.iteration = self.iteration.wrapping_add(1);
        if !converged && self.iteration < maximum_iterations(request.stage) {
            return Round::Again;
        }
        let dc = if !converged && request.stage == PhyRxDcCalibrationStage::Baseband {
            request.initial
        } else {
            self.current
        };
        Round::Complete(PhyRxDcCalibrationOutcome {
            request,
            dc,
            iterations: self.iteration,
            converged: if converged {
                Convergence::Converged
            } else {
                Convergence::Limited
            },
            readiness_activity_edges: self.readiness_activity_edges,
        })
    }
}

/// The slope of the baseband stage, of each bank.
const SHARED_BASEBAND_SLOPE: Slope = Slope(5);
const WIFI_BASEBAND_SLOPE: Slope = Slope(2);
/// Baseband observation thresholds of each bank.
const SHARED_BASEBAND_THRESHOLD: DcOffset = DcOffset::new(25);
const WIFI_BASEBAND_THRESHOLD: DcOffset = DcOffset::new(3);

/// A radio-stage threshold grows with the population of the six low control
/// bits read before the search: `2 * population + 1`.
pub(super) const fn calibration_threshold(
    request: PhyRxDcCalibrationRequest,
    population: crate::rx::dc_offset::ControlPopulation,
) -> DcOffset {
    match request.stage {
        PhyRxDcCalibrationStage::Radio => DcOffset::new(
            population
                .get()
                .cast_signed()
                .wrapping_mul(2)
                .wrapping_add(1),
        ),
        PhyRxDcCalibrationStage::Baseband if matches!(request.bank, PhyRxGainDcBank::Shared) => {
            SHARED_BASEBAND_THRESHOLD
        }
        PhyRxDcCalibrationStage::Baseband => WIFI_BASEBAND_THRESHOLD,
    }
}

pub(super) const fn calibration_path(stage: PhyRxDcCalibrationStage) -> PbusPath {
    match stage {
        PhyRxDcCalibrationStage::Radio => PbusPath::Second,
        PhyRxDcCalibrationStage::Baseband => PbusPath::First,
    }
}

const fn maximum_iterations(stage: PhyRxDcCalibrationStage) -> u8 {
    match stage {
        PhyRxDcCalibrationStage::Radio => 8,
        PhyRxDcCalibrationStage::Baseband => 12,
    }
}

/// The fine part of a receive gain, six bits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FineCode(u16);

impl FineCode {
    pub(crate) const NONE: Self = Self(0);

    pub(crate) const fn new(code: u16) -> Self {
        Self(code)
    }
}

/// The generator's step under a fine code.
pub(crate) type FineStep = oer_portable_values_bounded::Index<6>;

/// A receive gain of the vendor's tables: the radio's and the baseband's settings in one word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ReceiveGainWord(u16);

impl ReceiveGainWord {
    /// A table of the vendor's halfwords, as his object holds them.
    pub(crate) const fn table<const N: usize>(words: [u16; N]) -> [Self; N] {
        let mut gains = [Self(0); N];
        let mut places: &mut [Self] = &mut gains;
        let mut rest: &[u16] = &words;
        while let ([place, more @ ..], [word, later @ ..]) = (places, rest) {
            *place = Self(*word);
            places = more;
            rest = later;
        }
        gains
    }

    /// The gain with the generator's fine code and step behind it, as ROM `phy_gen_rx_gain_table`
    /// joins them; a calibration's has neither.
    pub(crate) const fn encoded(self, fine: FineCode, step: FineStep) -> EncodedReceiveGain {
        EncodedReceiveGain::new(
            ((self.0 as u32) << 12)
                .wrapping_add((fine.0 as u32) << 4)
                .wrapping_add(step.to_u8() as u32),
        )
    }
}

// Exact halfword tables at `.LANCHOR0 + 0x08` and `.LANCHOR0 + 0x18`
// in vendor `phy_rx_cal.o`.  The final shared entries select the extended
// 0x027f and 0x017f gain encodings; truncating them to 0x007f skips four
// calibration points later consumed by the RX gain-memory setup.
pub(crate) const WIFI_CALIBRATION_GAIN: [ReceiveGainWord; 8] =
    ReceiveGainWord::table([0x40, 0x41, 0x43, 0x6e, 0x78, 0x79, 0x7b, 0x7f]);
pub(crate) const SHARED_CALIBRATION_GAIN: [ReceiveGainWord; 11] = ReceiveGainWord::table([
    0x40, 0x41, 0x42, 0x43, 0x6e, 0x78, 0x79, 0x7b, 0x027f, 0x017f, 0x007f,
]);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRxGainDcBank {
    Wifi,
    Shared,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxGainDcParameters {
    pub rx_saturation: crate::rx::saturation::RxSaturation,
}

/// The RX gain calibration's three DC tables, 96 bytes: what the
/// calibration measures and the gain memory's publication reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxGainTables {
    pub wifi_index_dc: [ReceiveDcPair; 8],
    /// Five `phy_rxdc_fine_cal` radio DC pairs beginning at
    /// `phy_param[0x16e]`, one per [`fine_code`]. The first is the radio DC
    /// base of every later Wi-Fi gain; RX gain memory selects one per entry.
    pub wifi_fine_dc: [ReceiveDcPair; FINE_CODES],
    /// Eleven calibrated entries beginning at `phy_param[0x1b4]`.
    pub shared_index_dc: [ReceiveDcPair; 11],
}

impl PhyRxGainTables {
    /// Every pair zero: a calibration's start, and the state's before one.
    pub const CLEARED: Self = Self {
        wifi_index_dc: [ReceiveDcPair::UNMEASURED; 8],
        wifi_fine_dc: [ReceiveDcPair::UNMEASURED; FINE_CODES],
        shared_index_dc: [ReceiveDcPair::UNMEASURED; 11],
    };
}

/// Radio control codes `phy_rxdc_fine_cal` forces before each of its searches.
const FINE_CODE_TABLE: [FineCode; FINE_CODES] = [
    FineCode::new(0x00),
    FineCode::new(0x20),
    FineCode::new(0x30),
    FineCode::new(0x38),
    FineCode::new(0x3c),
];
/// Searches of `phy_rxdc_fine_cal`.
pub const FINE_CODES: usize = 5;
/// A search of `phy_rxdc_fine_cal`.
pub(crate) type FinePosition = oer_portable_values_bounded::Index<FINE_CODES>;

pub(crate) fn fine_force(index: FinePosition) -> ForceTest {
    ForceTest::new(
        crate::analog::pbus::BB_SECOND,
        index.read(&FINE_CODE_TABLE).0,
    )
}

/// Expand complete ROM `phy_pbus_set_rxgain`, size 92, into its three
/// independently completed PBus commands, in order. The final command's
/// vendor `phy_param[0x002]` dependency is an explicit Rust-owned input.
pub(crate) const fn set_rx_gain(gain: EncodedReceiveGain) -> [ForceTest; 3] {
    let encoded_gain = gain.get();
    [
        ForceTest::new(
            PbusPoint::new(Selector::Bb, PbusPath::Second),
            oer_portable_values_bounded::bits::U16::<9>::field_u32::<0>(
                ((encoded_gain << 6) & 0x1c0) | ((encoded_gain >> 4) & 0x3f),
            )
            .get(),
        ),
        ForceTest::new(
            PbusPoint::new(Selector::Rfrx, PbusPath::First),
            oer_portable_values_bounded::bits::U16::<7>::field_u32::<0>(
                ((encoded_gain >> 12) & 0x38) | ((encoded_gain >> 12) & 7) | 0x40,
            )
            .get(),
        ),
        ForceTest::new(
            PbusPoint::new(Selector::Rfrx, PbusPath::Second),
            crate::analog::pbus::RX_PATH.forced(),
        ),
    ]
}

/// The mixer's digital gain of each of the shared bank's eleven gains, the
/// stack-local table vendor `phy_bt_rx_mx_dgain` builds.
pub(crate) const SHARED_MIXER_DGAIN: [MixerDigitalGain; 11] = {
    const NONE: MixerDigitalGain = MixerDigitalGain::constant::<0>();
    [
        NONE,
        NONE,
        NONE,
        NONE,
        NONE,
        NONE,
        NONE,
        NONE,
        NONE,
        MixerDigitalGain::constant::<4>(),
        MixerDigitalGain::constant::<7>(),
    ]
};

pub(crate) fn shared_mixer_dgain_transaction(
    gain: oer_portable_values_bounded::Index<11>,
) -> ForceTest {
    ForceTest::new(
        PbusPoint::new(Selector::Rfrx, PbusPath::Second),
        u16::from(
            (crate::analog::pbus::RX_PATH.get() & 0xf8) | gain.read(&SHARED_MIXER_DGAIN).get(),
        ),
    )
}

#[cfg(test)]
mod tests;
