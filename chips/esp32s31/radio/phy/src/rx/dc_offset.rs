//! Event-driven RX DC-offset calibration for ESP32-S31 rev0.
//!
//! Primary reference: `esp32s31_rev0_rom.elf::phy_pbus_rx_dco_cal` at
//! `0x2f82_8f44`, size `0x228`. The crystal-duty caller uses the fixed
//! argument tuple `(0x0fa0, configuration, 10, 0, 0)`. This module owns the
//! complete reachable twelve-iteration control loop. Its `phy_dc_iq_est`
//! child is another Rust-owned transition, so the ROM hardware-ready spin and
//! synchronous delays are absent from the complete reachable graph.

use crate::analog::pbus::{PbusPath, PbusPoint, Selector};
use crate::{analog::pbus::ForceTest, calibration::estimator::PhyDcIqEstimateOutcome};

pub use crate::calibration::estimator::{PhyDcIqEstimate, PhyDcIqEstimateRequest};

const MAX_ITERATIONS: u8 = 12;
pub(crate) const RX_DC_MINIMUM_MAX_ATTEMPTS: u8 = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxDcoRequest {
    /// Measurement control passed as the second argument to
    /// `phy_dc_iq_est(1, control, ...)`.
    pub control: u16,
    /// Two words initialized by the caller. ROM treats the low and high
    /// halfwords of word zero as signed I/Q compensation values. Word one is
    /// retained byte-for-byte even though the reachable ROM body does not
    /// access it.
    pub configuration: [u32; 2],
    /// Timer interval before each IQ measurement.
    pub delay_micros: u32,
}

impl PhyRxDcoRequest {
    pub const XTAL_DUTY: Self = Self {
        control: 0x0fa0,
        configuration: [0x0100_0100; 2],
        delay_micros: 10,
    };
}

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
    /// Parent-owned identity. The ROM function has no corresponding field.
    pub measurement: u8,
    pub control: u16,
    pub mode: u8,
    /// Rust-owned replacement for `phy_param[0x1ae] == 1`.
    pub rx_saturation_detected: bool,
    /// Estimate the caller's output slot holds before the search. ROM
    /// `phy_rxdc_est_min` writes that slot only for an admitted estimate, so a
    /// search that admits none returns these I/Q values with the exhausted
    /// power sentinel.
    pub previous: PhyDcIqEstimate,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxDcMinimumOutcome {
    pub request: PhyRxDcMinimumRequest,
    pub estimate: PhyDcIqEstimate,
    pub attempts: u8,
    /// Rust-owned replacement for the cumulative diagnostic halfword at
    /// `phy_param[0x1ac]`.
    pub readiness_activity_edges: u16,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRxDcMinimumFailure {
    DcIq(crate::calibration::estimator::PhyDcIqFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct PhyRxDcMinimumPolicyState {
    pub(super) attempts: u8,
    pub(super) best: PhyDcIqEstimate,
    pub(super) minimum_power: i32,
    pub(super) readiness_activity_edges: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PhyRxDcMinimumDecision {
    Continue,
    Complete(PhyRxDcMinimumOutcome),
}

impl PhyRxDcMinimumPolicyState {
    pub(super) const fn new(previous: PhyDcIqEstimate) -> Self {
        Self {
            attempts: 0,
            best: previous,
            minimum_power: 100,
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
        if outcome.estimate.power < self.minimum_power
            && (outcome.readiness_activity_edges == 0 || request.rx_saturation_detected)
        {
            self.best = outcome.estimate;
            self.minimum_power = outcome.estimate.power;
        }

        self.attempts += 1;
        let complete = self.minimum_power < 36 || (self.attempts >= 3 && self.minimum_power < 48);
        if !complete && self.attempts < RX_DC_MINIMUM_MAX_ATTEMPTS {
            return PhyRxDcMinimumDecision::Continue;
        }

        let mut estimate = self.best;
        if !complete {
            // ROM overwrites output word two with this terminal sentinel.
            estimate.power = 0x38;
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
    let shift = u32::from(population) + upper_group;
    let mut compensation = measurement >> shift;
    let delta = measurement.wrapping_sub(previous).wrapping_abs();
    let reference = measurement.wrapping_mul(3).wrapping_div(2).wrapping_abs();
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
            initial_i as u16,
        ),
        1 => ForceTest::new(
            PbusPoint::new(Selector::DcoB, PbusPath::First),
            initial_q as u16,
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
    configuration[0] as u16 as i16
}

const fn initial_q(configuration: [u32; 2]) -> i16 {
    (configuration[0] >> 16) as u16 as i16
}

const fn output_configuration(configuration: [u32; 2], i: i16, q: i16) -> [u32; 2] {
    [
        (i as u16 as u32) | ((q as u16 as u32) << 16),
        configuration[1],
    ]
}

/// The DC/IQ estimate's control word of every RX DCO calibration.
/// SOURCE: pinned libphy `phy_xtal_duty_cal` and `phy_rx_iq_cal` call
/// `phy_pbus_rx_dco_cal(4000, …, 10, 0, 0)`.
const RX_DCO_CONTROL: u16 = 0x0fa0;
/// The settle before each estimate, the same calls' third argument.
const RX_DCO_SETTLE_MICROS: u64 = 10;
const RX_DCO_SETTLE: oer_portable_settle::SettleLimit = match oer_portable_settle::SettleLimit::new(
    oer_portable_time::Duration::from_micros(RX_DCO_SETTLE_MICROS),
) {
    Some(limit) => limit,
    None => panic!("the RX DCO's settle lies within the longest a settle may wait"),
};

/// The longest [`rx_dco`] spins: every iteration's two force tests, its
/// settle and a DC/IQ estimate whose poll never sees ready, after the four
/// set-up force tests.
#[cfg(test)]
pub(crate) const RX_DCO_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        (4 + 2 * MAX_ITERATIONS as u64) * crate::analog::pbus::FORCE_TEST_BOUND.as_micros()
            + MAX_ITERATIONS as u64
                * (RX_DCO_SETTLE_MICROS + crate::calibration::estimator::DC_IQ_BOUND.as_micros()),
    );

/// The proof that the HAL's restore slot holds this calibration's capture
/// of the RX DCO's control field: made by the slot's prepare, taken by the
/// level's end or its destructor.
struct Owed(());

/// The RX DCO's control field held cleared, its capture in the HAL's
/// restore slot (pinned libphy `phy_xtal_duty_cal`, rev0 ROM
/// `phy_pbus_rx_dco_cal`): made by the slot's prepare; its end, or else its
/// destructor, restores the field. A refusal its destructor's restore meets
/// goes to the record.
pub(crate) struct ControlCleared<'a, R: oer_chips_esp32s31_hal::system::owner::SharedPhyAccess> {
    registers: &'a mut R,
    record: &'a mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
    /// The restore the level owes. The rule's one exception for an
    /// `Option` (CLAUDE.md "A state is a sum"): an owner the end and the
    /// destructor give away through `&mut self`.
    owed: Option<Owed>,
}

impl<'a, R: oer_chips_esp32s31_hal::system::owner::SharedPhyAccess> ControlCleared<'a, R> {
    /// Capture and clear the field through the restore slot.
    ///
    /// # Errors
    ///
    /// [`crate::fault::PhyFault::RestoreSlot`]: the slot refused the
    /// capture; nothing was written and the record keeps `site`.
    pub(crate) fn open(
        registers: &'a mut R,
        record: &'a mut crate::record::PhyRecord,
        site: crate::record::WaitSite,
    ) -> Result<Self, crate::fault::PhyFault> {
        if oer_chips_esp32s31_hal::radio::phy::rx_dco::prepare_control_restore(registers).is_err() {
            // Debt: a slot that can refuse is a runtime check of our own
            // order, which the nesting's types are to remove.
            record.exhausted(site, crate::record::Transaction::RestoreSlot);
            return Err(crate::fault::PhyFault::RestoreSlot);
        }
        Ok(Self {
            registers,
            record,
            site,
            owed: Some(Owed(())),
        })
    }

    /// The registers and the record, for the level's body.
    pub(crate) fn parts(&mut self) -> (&mut R, &mut crate::record::PhyRecord) {
        (self.registers, self.record)
    }

    /// The restore the level owes, written now; the slot's refusal, none
    /// when it took it, a refusal in the record.
    fn restore(&mut self) -> Option<crate::fault::PhyFault> {
        let Owed(()) = self.owed.take()?;
        if oer_chips_esp32s31_hal::radio::phy::rx_dco::restore_control(self.registers).is_ok() {
            return None;
        }
        // Debt: a slot that can refuse is a runtime check of our own
        // order, which the nesting's types are to remove.
        self.record
            .exhausted(self.site, crate::record::Transaction::RestoreSlot);
        Some(crate::fault::PhyFault::RestoreSlot)
    }

    /// The level's answering end: the field restored.
    ///
    /// # Errors
    ///
    /// [`crate::fault::PhyFault::RestoreSlot`]: the slot refused the
    /// restore; the record keeps `site`.
    pub(crate) fn end(mut self) -> Result<(), crate::fault::PhyFault> {
        self.restore().map_or(Ok(()), Err)
    }
}

impl<R: oer_chips_esp32s31_hal::system::owner::SharedPhyAccess> Drop for ControlCleared<'_, R> {
    fn drop(&mut self) {
        // A refusal is in the record; the way out carries its own fault,
        // and nobody is left to answer.
        self.restore();
    }
}

/// The RX DC offset's calibration, whole: rev0 ROM `phy_pbus_rx_dco_cal`
/// as its two callers run it. The control field held cleared
/// ([`ControlCleared`]); the PBUS result's population and upper byte; four
/// set-up force tests; then up to [`MAX_ITERATIONS`] rounds of the I and Q
/// force tests, the 10 µs settle and a DC/IQ estimate, each round moving
/// what lies outside the threshold. The field is restored on every way
/// out.
///
/// # Errors
///
/// The first fault of a force test ([`crate::fault::PhyFault::Pbus`]), an
/// estimate ([`crate::fault::PhyFault::EstimatorReady`]) or the restore
/// slot ([`crate::fault::PhyFault::RestoreSlot`]); the record keeps
/// `site`.
pub(crate) fn rx_dco<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    configuration: [u32; 2],
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyRxDcoOutcome, crate::fault::PhyFault> {
    const {
        if (D::MAX_MICROS as u64) < RX_DCO_SETTLE_MICROS {
            panic!("the backend completes the RX DCO's settle");
        }
    }
    let mut level = ControlCleared::open(registers, record, site)?;
    let (registers, record) = level.parts();
    let outcome = rx_dco_rounds::<D, K>(counter, registers, configuration, record, site)?;
    level.end()?;
    Ok(outcome)
}

fn rx_dco_rounds<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    configuration: [u32; 2],
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyRxDcoOutcome, crate::fault::PhyFault> {
    use crate::analog::pbus::force;
    let value = oer_chips_esp32s31_hal::radio::phy::pbus::read_result(
        registers,
        crate::analog::pbus::BB_SECOND,
    );
    let population = (value & 0x3f).count_ones() as u8;
    let upper = ((value >> 6) & 0xff) as u8;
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
        power: 0,
    };
    let mut iteration = 0_u8;
    loop {
        force(
            counter,
            registers,
            ForceTest::new(
                PbusPoint::new(Selector::DcoA, PbusPath::First),
                current_i as u16,
            ),
            record,
            site,
        )?;
        force(
            counter,
            registers,
            ForceTest::new(
                PbusPoint::new(Selector::DcoB, PbusPath::First),
                current_q as u16,
            ),
            record,
            site,
        )?;
        D::settle(counter, RX_DCO_SETTLE);
        let estimate = crate::calibration::estimator::dc_iq::<D, K>(
            counter,
            registers,
            PhyDcIqEstimateRequest {
                iteration,
                chain: 1,
                control: RX_DCO_CONTROL,
                mode: 0,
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
            current_i = i32::from(current_i).wrapping_sub(step) as i16;
        }
        if !q_within {
            let step = rx_dco_compensation_step(estimate.q, previous.q, population, upper);
            current_q = i32::from(current_q).wrapping_sub(step) as i16;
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

/// The longest [`rx_dc_minimum`] spins: every attempt a DC/IQ estimate
/// whose poll never sees ready.
#[cfg(test)]
pub(crate) const RX_DC_MINIMUM_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        RX_DC_MINIMUM_MAX_ATTEMPTS as u64 * crate::calibration::estimator::DC_IQ_BOUND.as_micros(),
    );

/// The search for the RX DC estimate of least power, whole:
/// `phy_rxdc_est_min`. Up to eight DC/IQ estimates, each given to
/// `estimated`; an estimate below the power found so far is kept when no
/// activity was seen or saturation was detected; the search ends below 36,
/// or below 48 after three attempts, else after eight with the vendor's
/// sentinel power.
///
/// # Errors
///
/// [`crate::fault::PhyFault::EstimatorReady`]: an estimate's poll never saw
/// ready; the record keeps `site`.
pub(crate) fn rx_dc_minimum<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    request: PhyRxDcMinimumRequest,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
    mut estimated: impl FnMut(&PhyDcIqEstimateOutcome),
) -> Result<PhyRxDcMinimumOutcome, crate::fault::PhyFault> {
    let mut policy = PhyRxDcMinimumPolicyState::new(request.previous);
    loop {
        let outcome = crate::calibration::estimator::dc_iq::<D, K>(
            counter,
            registers,
            PhyDcIqEstimateRequest {
                iteration: policy.attempts,
                chain: 1,
                control: request.control,
                mode: request.mode,
            },
            record,
            site,
        )?;
        estimated(&outcome);
        if let PhyRxDcMinimumDecision::Complete(outcome) = policy.accept(request, outcome) {
            return Ok(outcome);
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) mod today;
