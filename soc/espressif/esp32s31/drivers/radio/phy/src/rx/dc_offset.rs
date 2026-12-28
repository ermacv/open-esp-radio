//! Event-driven RX DC-offset calibration for ESP32-S31 rev0.
//!
//! Primary reference: `esp32s31_rev0_rom.elf::phy_pbus_rx_dco_cal` at
//! `0x2f82_8f44`, size `0x228`. The crystal-duty caller uses the fixed
//! argument tuple `(0x0fa0, configuration, 10, 0, 0)`. This module owns the
//! complete reachable twelve-iteration control loop. Its `phy_dc_iq_est`
//! child is another Rust procedure, so the ROM hardware-ready spin and
//! synchronous delays are absent from the complete reachable graph.

use crate::analog::pbus::{PbusPath, PbusPoint, Selector};
use crate::{
    analog::pbus::ForceTest,
    calibration::estimator::{PhyDcIqEstimateOutcome, WholeDb},
};

pub use crate::calibration::estimator::{PhyDcIqEstimate, PhyDcIqEstimateRequest};

const MAX_ITERATIONS: u8 = 12;
pub(crate) const RX_DC_MINIMUM_MAX_ATTEMPTS: u8 = 8;

/// The two configuration words the crystal-duty pass gives the RX DC
/// offset. ROM treats the low and high halfwords of word zero as signed
/// I/Q compensation values, both unset here; word one is kept byte for
/// byte though the reachable ROM body does not read it.
/// SOURCE: pinned libphy `phy_xtal_duty_cal`, the two words it
/// initializes before its call of ROM `phy_pbus_rx_dco_cal`.
pub(crate) const XTAL_DUTY_CONFIGURATION: [u32; 2] = [0x0100_0100; 2];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxDcoOutcome {
    pub configuration: [u32; 2],
    /// Number of completed IQ measurements, in `1..=12`.
    pub iterations: u8,
    /// False means ROM's bounded iteration limit was reached. It is still a
    /// normal vendor-compatible outcome, not an implicit retry request.
    pub converged: bool,
    pub last_estimate: PhyDcIqEstimate,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxDcMinimumRequest {
    pub control: u16,
    pub mode: crate::calibration::estimator::PhyDcIqEstimateMode,
    /// Rust-owned replacement for `phy_param[0x1ae] == 1`.
    pub rx_saturation: crate::rx::saturation::RxSaturation,
    /// Estimate the caller's output slot holds before the search. ROM
    /// `phy_rxdc_est_min` writes that slot only for an admitted estimate, so a
    /// search that admits none returns these I/Q values with
    /// [`LeastPower::NoneQuiet`].
    pub previous: PhyRxDcLeast,
}

/// The least power that a search kept. The order is its meaning: a search that kept none is louder
/// than any estimate.
///
/// SOURCE(esp32s31): rev0 ROM `phy_rxdc_est_min` holds two numbers for the second: 100 while it has
/// admitted no estimate (+0x1c), and 0x38, which it stores where the search ends without a quiet
/// one (+0x7a). No estimate reaches 100 (87 at the most,
/// [`phy_linear_to_db`](crate::calibration::estimator::phy_linear_to_db)'s greatest answer), and
/// the readers of the second ask whether it is at least 45 and whether it is below 46.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum LeastPower {
    Of(WholeDb),
    NoneQuiet,
}

/// What a search leaves its caller: the offset it kept last, and the least power.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxDcLeast {
    pub i: i32,
    pub q: i32,
    pub power: LeastPower,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxDcMinimumOutcome {
    pub request: PhyRxDcMinimumRequest,
    pub estimate: PhyRxDcLeast,
    pub attempts: u8,
    /// Rust-owned replacement for the cumulative diagnostic halfword at
    /// `phy_param[0x1ac]`.
    pub readiness_activity_edges: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct PhyRxDcMinimumPolicyState {
    pub(super) attempts: u8,
    pub(super) best: PhyRxDcLeast,
    pub(super) readiness_activity_edges: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PhyRxDcMinimumDecision {
    Continue,
    Complete(PhyRxDcMinimumOutcome),
}

impl PhyRxDcMinimumPolicyState {
    pub(super) const fn new(previous: PhyRxDcLeast) -> Self {
        Self {
            attempts: 0,
            best: PhyRxDcLeast {
                power: LeastPower::NoneQuiet,
                ..previous
            },
            readiness_activity_edges: 0,
        }
    }

    pub(super) fn accept(
        &mut self,
        request: PhyRxDcMinimumRequest,
        outcome: PhyDcIqEstimateOutcome,
    ) -> PhyRxDcMinimumDecision {
        self.readiness_activity_edges = self
            .readiness_activity_edges
            .wrapping_add(outcome.readiness_activity_edges);

        // `phy_iq_est_enable` clears `phy_param[0x1ac]` before every child
        // estimate, so admission considers this attempt's activity only.
        let PhyDcIqEstimate { i, q, power } = outcome.estimate;
        let power = LeastPower::Of(power);
        if power < self.best.power
            && (outcome.readiness_activity_edges == 0
                || matches!(
                    request.rx_saturation,
                    crate::rx::saturation::RxSaturation::Detected
                ))
        {
            self.best = PhyRxDcLeast { i, q, power };
        }

        // At most the attempts' limit: no wrap.
        self.attempts = self.attempts.wrapping_add(1);
        let below = |limit| self.best.power < LeastPower::Of(WholeDb::new(limit));
        let complete = below(36) || (self.attempts >= 3 && below(48));
        if !complete && self.attempts < RX_DC_MINIMUM_MAX_ATTEMPTS {
            return PhyRxDcMinimumDecision::Continue;
        }

        let mut estimate = self.best;
        if !complete {
            // ROM overwrites output word two, whatever it kept.
            estimate.power = LeastPower::NoneQuiet;
        }
        PhyRxDcMinimumDecision::Complete(PhyRxDcMinimumOutcome {
            request,
            estimate,
            attempts: self.attempts,
            readiness_activity_edges: self.readiness_activity_edges,
        })
    }
}

/// Exact fixed-input compensation helper recovered from
/// `phy_get_dco_comp(1, 0, measurement, previous, population, upper)`.
///
/// All arithmetic is explicit and stateless. `upper` is the upper byte of
/// the PBus value after shifting it right by six; its physical field name is
/// intentionally not guessed.
pub fn rx_dco_compensation_step(measurement: i32, previous: i32, population: u8, upper: u8) -> i32 {
    let upper_group = u32::from(upper >= 4);
    let shift = u32::from(population).wrapping_add(upper_group);
    let mut compensation = measurement >> shift;
    let delta = measurement.wrapping_sub(previous).wrapping_abs();
    // `phy_get_dco_comp`'s halving truncates toward zero, as `/` does; a
    // divisor neither 0 nor -1 makes no dividend overflow.
    let reference = (measurement.wrapping_mul(3) / 2).wrapping_abs();
    if reference < delta {
        compensation >>= 1;
    }
    if compensation == 0 {
        if measurement > 0 { 1 } else { -1 }
    } else {
        compensation
    }
}

const fn setup_transaction(index: u8, initial_i: i16, initial_q: i16) -> ForceTest {
    match index {
        0 => ForceTest::new(
            PbusPoint::new(Selector::DcoA, PbusPath::First),
            initial_i.cast_unsigned(),
        ),
        1 => ForceTest::new(
            PbusPoint::new(Selector::DcoB, PbusPath::First),
            initial_q.cast_unsigned(),
        ),
        2 => ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::Second), 0x100),
        _ => ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::Second), 0x100),
    }
}

const fn threshold(population: u8) -> i32 {
    if population <= 1 {
        2
    } else if population <= 3 {
        4
    } else {
        10
    }
}

const fn initial_i(configuration: [u32; 2]) -> i16 {
    oer_portable_values_bounded::bits::U16::<16>::field_u32::<0>(configuration[0])
        .get()
        .cast_signed()
}

const fn initial_q(configuration: [u32; 2]) -> i16 {
    oer_portable_values_bounded::bits::U16::<16>::field_u32::<16>(configuration[0])
        .get()
        .cast_signed()
}

const fn output_configuration(configuration: [u32; 2], i: i16, q: i16) -> [u32; 2] {
    [
        (i.cast_unsigned() as u32) | ((q.cast_unsigned() as u32) << 16),
        configuration[1],
    ]
}

/// The DC/IQ estimate's control word of every RX DCO calibration.
/// SOURCE: pinned libphy `phy_xtal_duty_cal` and `phy_rx_iq_cal` call
/// `phy_pbus_rx_dco_cal(4000, …, 10, 0, 0)`.
const RX_DCO_CONTROL: u16 = 0x0fa0;
/// The settle before each estimate, the same calls' third argument.
const RX_DCO_SETTLE: oer_portable_time_contracts_settle::SettleLimit =
    oer_portable_time_contracts_settle::SettleLimit::constant::<10>();

/// The RX DCO's control field held cleared (pinned libphy
/// `phy_xtal_duty_cal`, rev0 ROM `phy_pbus_rx_dco_cal`), a level run by
/// [`crate::scope::within`]: its set-up clears the field, its take-down
/// leaves it at the value every calibration leaves it
/// (`rx_dco::leave_control`, a stand fact). Neither can fail.
///
/// The vendor's three procedures that hold the field so read it first and
/// write the read value back: `phy_xtal_duty_cal`, `phy_set_rx_gain_table`
/// and `phy_pbus_rx_dco_cal_1step_new`.
pub struct ControlCleared<'a, R: oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess> {
    registers: &'a mut R,
}

impl<'a, R: oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess> ControlCleared<'a, R> {
    /// The level over the PHY's `registers`, not yet set up:
    /// [`crate::scope::within`] sets it up and takes it down.
    pub const fn new(registers: &'a mut R) -> Self {
        Self { registers }
    }

    /// The registers, for the level's body.
    pub const fn registers(&mut self) -> &mut R {
        self.registers
    }
}

impl<R: oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess> crate::scope::Level
    for ControlCleared<'_, R>
{
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = core::convert::Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::rx_dco::clear_control(self.registers);
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::rx_dco::leave_control(self.registers);
        Ok(())
    }
}

/// The RX DC offset's calibration, whole: rev0 ROM `phy_pbus_rx_dco_cal`
/// as its two callers run it. The control field held cleared
/// ([`ControlCleared`]); the PBUS result's population and upper byte; four
/// set-up force tests; then up to [`MAX_ITERATIONS`] rounds of the I and Q
/// force tests, the 10 µs settle and a DC/IQ estimate, each round moving
/// what lies outside the threshold. The field is left as every
/// calibration leaves it on every way out.
///
/// # Errors
///
/// The first fault of a force test ([`crate::fault::PhyFault`]) or
/// an estimate ([`crate::fault::PhyFault`]); the record
/// keeps `site`.
pub(crate) fn rx_dco<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess,
    configuration: [u32; 2],
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyRxDcoOutcome, crate::fault::PhyFault> {
    crate::scope::within(ControlCleared::new(registers), |level| {
        rx_dco_rounds::<K>(counter, level.registers(), configuration, record, site)
    })
}

fn rx_dco_rounds<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess,
    configuration: [u32; 2],
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyRxDcoOutcome, crate::fault::PhyFault> {
    use crate::analog::pbus::force;
    let value = oer_soc_espressif_esp32s31_hal::radio::phy::pbus::read_result(
        registers,
        crate::analog::pbus::BB_SECOND,
    );
    let population =
        oer_portable_values_bounded::bits::U8::<8>::field_u32::<0>((value & 0x3f).count_ones())
            .get();
    let upper = oer_portable_values_bounded::bits::U8::<8>::field_u16::<6>(value).get();
    let threshold = threshold(population);
    let (initial_i, initial_q) = (initial_i(configuration), initial_q(configuration));
    for index in 0..4 {
        force(
            counter,
            registers,
            setup_transaction(index, initial_i, initial_q),
            record,
            site,
        )?;
    }
    let (mut current_i, mut current_q) = (initial_i, initial_q);
    let mut previous = PhyDcIqEstimate {
        i: 0,
        q: 0,
        power: WholeDb::new(0),
    };
    let mut iteration = 0_u8;
    loop {
        force(
            counter,
            registers,
            ForceTest::new(
                PbusPoint::new(Selector::DcoA, PbusPath::First),
                current_i.cast_unsigned(),
            ),
            record,
            site,
        )?;
        force(
            counter,
            registers,
            ForceTest::new(
                PbusPoint::new(Selector::DcoB, PbusPath::First),
                current_q.cast_unsigned(),
            ),
            record,
            site,
        )?;
        crate::wait::short_settle(counter, RX_DCO_SETTLE);
        let estimate = crate::calibration::estimator::dc_iq::<K>(
            counter,
            registers,
            PhyDcIqEstimateRequest {
                control: RX_DCO_CONTROL,
                mode: crate::calibration::estimator::PhyDcIqEstimateMode::Radio,
            },
            record,
            site,
        )?
        .estimate;
        let completed = iteration.saturating_add(1);
        let i_within = estimate.i.wrapping_abs() <= threshold;
        let q_within = estimate.q.wrapping_abs() <= threshold;
        if i_within && q_within {
            return Ok(PhyRxDcoOutcome {
                configuration: output_configuration(configuration, current_i, current_q),
                iterations: completed,
                converged: true,
                last_estimate: estimate,
            });
        }
        if iteration == 0 {
            previous = estimate;
        }
        if !i_within {
            let step = rx_dco_compensation_step(estimate.i, previous.i, population, upper);
            current_i = crate::calibration::math::low_i16(i32::from(current_i).wrapping_sub(step));
        }
        if !q_within {
            let step = rx_dco_compensation_step(estimate.q, previous.q, population, upper);
            current_q = crate::calibration::math::low_i16(i32::from(current_q).wrapping_sub(step));
        }
        previous = estimate;
        if completed >= MAX_ITERATIONS {
            return Ok(PhyRxDcoOutcome {
                configuration: output_configuration(configuration, current_i, current_q),
                iterations: completed,
                converged: false,
                last_estimate: estimate,
            });
        }
        iteration = completed;
    }
}

/// The search for the RX DC estimate of least power, whole:
/// `phy_rxdc_est_min`. Up to eight DC/IQ estimates; an estimate below the power found so far is kept when no
/// activity was seen or saturation was detected; the search ends below 36,
/// or below 48 after three attempts, else after eight with the vendor's
/// [`LeastPower::NoneQuiet`].
///
/// # Errors
///
/// [`crate::fault::PhyFault`]: an estimate's poll never saw
/// ready; the record keeps `site`.
pub(crate) fn rx_dc_minimum<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess,
    request: PhyRxDcMinimumRequest,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyRxDcMinimumOutcome, crate::fault::PhyFault> {
    let mut policy = PhyRxDcMinimumPolicyState::new(request.previous);
    loop {
        let outcome = crate::calibration::estimator::dc_iq::<K>(
            counter,
            registers,
            PhyDcIqEstimateRequest {
                control: request.control,
                mode: request.mode,
            },
            record,
            site,
        )?;
        if let PhyRxDcMinimumDecision::Complete(outcome) = policy.accept(request, outcome) {
            return Ok(outcome);
        }
    }
}

#[cfg(test)]
mod tests;
