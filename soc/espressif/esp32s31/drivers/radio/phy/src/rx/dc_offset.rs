//! Event-driven RX DC-offset calibration for ESP32-S31 rev0.
//!
//! Primary reference: `esp32s31_rev0_rom.elf::phy_pbus_rx_dco_cal` at
//! `0x2f82_8f44`, size `0x228`. The crystal-duty caller uses the fixed
//! argument tuple `(0x0fa0, configuration, 10, 0, 0)`. This module owns the
//! complete reachable twelve-iteration control loop. Its `phy_dc_iq_est`
//! child is another Rust procedure, so the ROM hardware-ready spin and
//! synchronous delays are absent from the complete reachable graph.

use crate::calibration::estimator::{DcOffset, PhyDcIqEstimateOutcome, WholeDb};
use crate::rx::gain_calibration::Convergence;
use oer_ip_espressif_fe_block::pbus::ForceTest;
use oer_ip_espressif_fe_block::pbus::PbusResult;
use oer_ip_espressif_fe_block::pbus_memory::DcCode;
use oer_ip_espressif_fe_block::{
    pbus::PbusPoint,
    registers::pbus_command::{Path as PbusPath, Selector},
};

pub use crate::calibration::estimator::{PhyDcIqEstimate, PhyDcIqEstimateRequest, Window};

const MAX_ITERATIONS: u8 = 12;
pub(crate) const RX_DC_MINIMUM_MAX_ATTEMPTS: u8 = 8;

/// A code of a receive DC point, nine bits wide: what the gain's calibration finds and the gain
/// memory takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceiveDcCode(oer_portable_values_bounded::bits::U16<9>);

impl ReceiveDcCode {
    const ZERO: Self = Self(oer_portable_values_bounded::bits::U16::constant::<0>());
    const MIDDLE: Self = Self(oer_portable_values_bounded::bits::U16::constant::<0x100>());

    pub const fn get(self) -> u16 {
        self.0.get()
    }

    /// The code `step` lower, held to the field.
    pub(crate) const fn less(self, step: CodeStep) -> Self {
        let code = (self.get() as i32).wrapping_sub(step.0);
        Self(if code < 0 {
            oer_portable_values_bounded::bits::U16::constant::<0>()
        } else if code > 0x1ff {
            oer_portable_values_bounded::bits::U16::constant::<0x1ff>()
        } else {
            oer_portable_values_bounded::bits::U16::field_u32::<0>(code.cast_unsigned())
        })
    }
}

/// The receive DC codes of the two components.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceiveDcPair {
    pub i: ReceiveDcCode,
    pub q: ReceiveDcCode,
}

impl ReceiveDcPair {
    /// Before a calibration: both codes zero, as the vendor's initial data.
    pub const UNMEASURED: Self = Self {
        i: ReceiveDcCode::ZERO,
        q: ReceiveDcCode::ZERO,
    };
    /// Both codes in the middle of their fields, where a search begins.
    pub const MIDDLE: Self = Self {
        i: ReceiveDcCode::MIDDLE,
        q: ReceiveDcCode::MIDDLE,
    };

    /// The pair of `codes`, I's then Q's, which a test writes within the field.
    #[cfg(test)]
    pub(crate) const fn of([i, q]: [u16; 2]) -> Self {
        const fn code(code: u16) -> ReceiveDcCode {
            match oer_portable_values_bounded::bits::U16::new(code) {
                Ok(code) => ReceiveDcCode(code),
                Err(_) => panic!("a test writes nine bits"),
            }
        }
        Self {
            i: code(i),
            q: code(q),
        }
    }

    /// I's code, then Q's.
    pub const fn codes(self) -> [DcCode; 2] {
        [self.i.0, self.q.0]
    }
}

/// How far a search moves a code.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CodeStep(i32);

impl CodeStep {
    pub(crate) const NONE: Self = Self(0);

    pub(crate) const fn new(codes: i32) -> Self {
        Self(codes)
    }

    pub(crate) const fn get(self) -> i32 {
        self.0
    }
}

/// A code of [`rx_dco`]'s search, the vendor's signed halfword, which nothing holds to the field's
/// nine bits.
///
/// The search begins at 0x100, and a round moves a code by the measured offset over 1 to 128. The
/// estimator's accumulator gives offsets of -8 386 to 8 386, so one round may reach -8 130 to
/// 8 642, and twelve any halfword. Over 1, an offset of 22 that no code changes has the code out of
/// the field by the twelfth round. The PBUS's command takes the halfword as it is: its value's nine bits are the
/// code's low nine, and the two above them join the path's. The search forces the first path (1).
/// A code of 0x200 to 0x3ff changes the value alone; one below zero or from 0x400 on, whose bit 10
/// is set, asks for path 3, of which the facts name nothing. So does the vendor's.
///
/// SOURCE(esp32s31): rev0 ROM `phy_pbus_rx_dco_cal` (+0xae..+0xd0 stores and forces the two
/// halfwords, +0x13e..+0x174 moves them) and `phy_pbus_force_test`, which masks the joined command and not the value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SearchedReceiveDc(i16);

impl SearchedReceiveDc {
    /// The code `step` lower, the vendor's halfword.
    const fn less(self, step: CodeStep) -> Self {
        Self(crate::calibration::math::low_i16(
            (self.0 as i32).wrapping_sub(step.0),
        ))
    }

    /// The force test of the code at `selector`'s first path.
    const fn force(self, selector: Selector) -> ForceTest {
        ForceTest::new(
            PbusPoint::new(selector, PbusPath::First),
            self.0.cast_unsigned(),
        )
    }
}

/// The two components' codes of a search.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SearchedReceiveDcPair {
    pub i: SearchedReceiveDc,
    pub q: SearchedReceiveDc,
}

impl SearchedReceiveDcPair {
    /// Where the vendor's two callers begin: both in the middle of the field.
    ///
    /// SOURCE: pinned libphy `phy_xtal_duty_cal` and `phy_rxiq_cal_init`, the word 0x0100_0100
    /// before their calls of ROM `phy_pbus_rx_dco_cal`.
    pub(crate) const UNSET: Self = Self {
        i: SearchedReceiveDc(0x100),
        q: SearchedReceiveDc(0x100),
    };

    /// The pair of two halfwords, I's then Q's.
    #[cfg(test)]
    pub(crate) const fn of([i, q]: [u16; 2]) -> Self {
        Self {
            i: SearchedReceiveDc(i.cast_signed()),
            q: SearchedReceiveDc(q.cast_signed()),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxDcoOutcome {
    pub dc: SearchedReceiveDcPair,
    /// Number of completed IQ measurements, in `1..=12`.
    pub iterations: u8,
    /// `Limited`: ROM's bounded iteration limit was reached. It is still a
    /// normal vendor-compatible outcome, not an implicit retry request.
    pub converged: Convergence,
    pub last_estimate: PhyDcIqEstimate,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxDcMinimumRequest {
    pub window: Window,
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
    pub i: DcOffset,
    pub q: DcOffset,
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

/// How many of the six low bits of the baseband group's second result are set, which the receive
/// path's control has. The searches of the offset grow their steps and what they let be with it.
///
/// SOURCE(esp32s31): rev0 ROM `phy_pbus_rx_dco_cal` and libphy `phy_pbus_rx_dco_cal_1step_new`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct ControlPopulation(u32);

impl ControlPopulation {
    /// Of the result as read.
    pub(crate) const fn of(result: PbusResult) -> Self {
        Self((result.get() & 0x3f).count_ones())
    }

    /// At most six.
    pub(crate) const fn get(self) -> u32 {
        self.0
    }

    /// `population` bits set, for a test.
    #[cfg(test)]
    pub(crate) const fn number(population: u32) -> Self {
        Self(population)
    }
}

/// The three bits above the six of [`ControlPopulation`], of the same result. What they are is not
/// established.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ControlUpper(u8);

impl ControlUpper {
    /// Of the result as read.
    const fn of(result: PbusResult) -> Self {
        Self(oer_portable_values_bounded::bits::U8::<8>::field_u16::<6>(result.get()).get())
    }

    /// The bits `bits`, for a test.
    #[cfg(test)]
    pub(crate) const fn number(bits: u8) -> Self {
        Self(bits)
    }
}

/// Exact fixed-input compensation helper recovered from
/// `phy_get_dco_comp(1, 0, measurement, previous, population, upper)`.
///
/// All arithmetic is explicit and stateless.
pub(crate) fn rx_dco_compensation_step(
    measurement: DcOffset,
    previous: DcOffset,
    population: ControlPopulation,
    upper: ControlUpper,
) -> CodeStep {
    let (measurement, previous) = (measurement.get(), previous.get());
    let upper_group = u32::from(upper.0 >= 4);
    let shift = population.get().wrapping_add(upper_group);
    let mut compensation = measurement >> shift;
    let delta = measurement.wrapping_sub(previous).wrapping_abs();
    // `phy_get_dco_comp`'s halving truncates toward zero, as `/` does; a
    // divisor neither 0 nor -1 makes no dividend overflow.
    let reference = (measurement.wrapping_mul(3) / 2).wrapping_abs();
    if reference < delta {
        compensation >>= 1;
    }
    CodeStep(if compensation == 0 {
        if measurement > 0 { 1 } else { -1 }
    } else {
        compensation
    })
}

/// How much of an offset the search lets be.
const fn threshold(population: ControlPopulation) -> DcOffset {
    let population = population.get();
    DcOffset::new(if population <= 1 {
        2
    } else if population <= 3 {
        4
    } else {
        10
    })
}

/// The DC/IQ estimate's window of every RX DCO calibration.
/// SOURCE: pinned libphy `phy_xtal_duty_cal` and `phy_rx_iq_cal` call
/// `phy_pbus_rx_dco_cal(4000, …, 10, 0, 0)`.
const RX_DCO_WINDOW: Window = Window::constant::<0x0fa0>();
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
pub struct ControlCleared<'a, R: crate::registers::access::SharedPhyAccess> {
    registers: &'a mut R,
}

impl<'a, R: crate::registers::access::SharedPhyAccess> ControlCleared<'a, R> {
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

impl<R: crate::registers::access::SharedPhyAccess> crate::scope::Level for ControlCleared<'_, R> {
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = core::convert::Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        crate::registers::receive_dc_offset(self.registers).clear_control();
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        crate::registers::receive_dc_offset(self.registers).leave_control();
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
    registers: &mut impl crate::registers::access::SharedPhyAccess,
    initial: SearchedReceiveDcPair,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyRxDcoOutcome, crate::fault::PhyFault> {
    crate::scope::within(ControlCleared::new(registers), |level| {
        let found = rx_dco_rounds::<K>(counter, level.registers(), initial, record, site)?;
        crate::measure::searched(found.iterations, found.converged == Convergence::Limited);
        if crate::measure::take(crate::measure::ASK_POINTS) {
            points::<K>(counter, level.registers(), record, site)?;
            // As the search left it.
            for command in [
                found.dc.i.force(Selector::DcoA),
                found.dc.q.force(Selector::DcoB),
            ] {
                crate::analog::pbus::force(counter, level.registers(), command, record, site)?;
            }
        }
        Ok(found)
    })
}

/// Measure branch: the same codes by path 1, by 2 and by both bits, an estimate behind each.
fn points<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl crate::registers::access::SharedPhyAccess,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<(), crate::fault::PhyFault> {
    let middle = 0x100;
    let mut at = crate::measure::POINTS;
    // Each round begins with both paths in the middle.
    for (path, code) in [
        (PbusPath::First, middle),
        (PbusPath::First, 0x0c0),
        (PbusPath::First, 0x140),
        (PbusPath::Second, 0x0c0),
        (PbusPath::Second, 0x140),
        (PbusPath::First, 0x4c0),
        (PbusPath::First, 0x500),
        (PbusPath::First, 0x540),
        (PbusPath::First, 0x2c0),
        (PbusPath::First, middle),
    ] {
        for selector in [Selector::DcoA, Selector::DcoB] {
            for (path, code) in [
                (PbusPath::First, middle),
                (PbusPath::Second, middle),
                (path, code),
            ] {
                let command = ForceTest::new(PbusPoint::new(selector, path), code);
                crate::analog::pbus::force(counter, registers, command, record, site)?;
            }
        }
        crate::wait::short_settle(counter, RX_DCO_SETTLE);
        let estimate = crate::calibration::estimator::dc_iq::<K>(
            counter,
            registers,
            PhyDcIqEstimateRequest {
                window: RX_DCO_WINDOW,
                mode: crate::calibration::estimator::PhyDcIqEstimateMode::Radio,
            },
            record,
            site,
        )?
        .estimate;
        crate::measure::set(
            at,
            u32::from(code) | if path == PbusPath::Second { 1 << 16 } else { 0 },
        );
        crate::measure::set(at + 1, estimate.i.get().cast_unsigned());
        crate::measure::set(at + 2, estimate.q.get().cast_unsigned());
        at += 3;
    }
    Ok(())
}

fn rx_dco_rounds<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl crate::registers::access::SharedPhyAccess,
    initial: SearchedReceiveDcPair,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyRxDcoOutcome, crate::fault::PhyFault> {
    use crate::analog::pbus::force;
    let value = crate::registers::pbus(registers).read_result(crate::analog::pbus::BB_SECOND);
    let population = ControlPopulation::of(value);
    let upper = ControlUpper::of(value);
    let threshold = threshold(population);
    let middle = ReceiveDcCode::MIDDLE.get();
    for command in [
        initial.i.force(Selector::DcoA),
        initial.q.force(Selector::DcoB),
        ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::Second), middle),
        ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::Second), middle),
    ] {
        force(counter, registers, command, record, site)?;
    }
    let mut dc = initial;
    let mut previous = PhyDcIqEstimate {
        i: DcOffset::new(0),
        q: DcOffset::new(0),
        power: WholeDb::new(0),
    };
    let mut iteration = 0_u8;
    loop {
        crate::measure::code(dc.i.0);
        crate::measure::code(dc.q.0);
        for command in [dc.i.force(Selector::DcoA), dc.q.force(Selector::DcoB)] {
            force(counter, registers, command, record, site)?;
        }
        crate::wait::short_settle(counter, RX_DCO_SETTLE);
        let estimate = crate::calibration::estimator::dc_iq::<K>(
            counter,
            registers,
            PhyDcIqEstimateRequest {
                window: RX_DCO_WINDOW,
                mode: crate::calibration::estimator::PhyDcIqEstimateMode::Radio,
            },
            record,
            site,
        )?
        .estimate;
        let completed = iteration.saturating_add(1);
        let i_within = estimate.i.size() <= threshold;
        let q_within = estimate.q.size() <= threshold;
        if i_within && q_within {
            return Ok(PhyRxDcoOutcome {
                dc,
                iterations: completed,
                converged: Convergence::Converged,
                last_estimate: estimate,
            });
        }
        if iteration == 0 {
            previous = estimate;
        }
        if !i_within {
            let step = rx_dco_compensation_step(estimate.i, previous.i, population, upper);
            dc.i = dc.i.less(step);
        }
        if !q_within {
            let step = rx_dco_compensation_step(estimate.q, previous.q, population, upper);
            dc.q = dc.q.less(step);
        }
        previous = estimate;
        if completed >= MAX_ITERATIONS {
            return Ok(PhyRxDcoOutcome {
                dc,
                iterations: completed,
                converged: Convergence::Limited,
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
    registers: &mut impl crate::registers::access::SharedPhyAccess,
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
                window: request.window,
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
