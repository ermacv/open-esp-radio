//! Event-driven ESP32-S31 DC/IQ estimator.
//!
//! Primary references in `esp32s31_rev0_rom.elf`:
//!
//! - `phy_iq_est_enable` at `0x2f82_89d4`, size `0xb4`;
//! - `phy_iq_est_disable` at `0x2f82_8a88`, size `0x2c`;
//! - `phy_dc_iq_est` at `0x2f82_8ab4`, size `0x84`;
//! - `phy_linear_to_db` at `0x2f82_6542`, size `0x7c`.
//!
//! ROM spins on a hardware-ready bit and implements both one-microsecond
//! intervals with synchronous `ets_delay_us`. This module retains the exact
//! register ordering and arithmetic as caller-driven actions. It can advance
//! only from externally delivered readiness/timer completions.

use oer_chips_esp32s31_hal::{
    system::owner::SharedPhyAccess,
    types::{PhyEstimatorMeasurement, PhyEstimatorStart},
};
use oer_portable_settle::{SettleCounter, SettleLimit};
use oer_portable_time::Duration;

use crate::{
    executor::wait::{
        PhyShortDelay, Polled, WaitTally,
        poll::{poll_ended, poll_started},
    },
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
};

const LINEAR_TO_DB_FRACTION: [u8; 16] =
    [0, 4, 8, 12, 16, 19, 22, 25, 28, 31, 34, 36, 39, 41, 44, 46];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyDcIqEstimateRequest {
    /// Parent-owned identity. ROM does not receive this field.
    pub iteration: u8,
    pub chain: u8,
    pub control: u16,
    pub mode: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyDcIqAccumulatorSnapshot {
    pub i: i32,
    pub q: i32,
    pub power: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyDcIqReadinessSnapshot {
    /// PAC `ESTIMATOR_READY_STATUS.READY`.
    pub ready: bool,
    /// Whether PAC `WORD_08D0_OPAQUE.BITS_20_21_OPAQUE` is nonzero.
    pub activity: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyDcIqEstimate {
    pub i: i32,
    pub q: i32,
    pub power: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyDcIqEstimateOutcome {
    pub request: PhyDcIqEstimateRequest,
    pub estimate: PhyDcIqEstimate,
    /// Rust-owned replacement for the diagnostic halfword that ROM mutates
    /// through `phy_param_rom + 0x1ac`.
    pub readiness_activity_edges: u16,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyDcIqFailure {
    ReadinessTimedOut {
        request: PhyDcIqEstimateRequest,
        readiness_activity_edges: u16,
    },
}

/// One of the estimator's two enable writes, with the HAL's name of what it
/// writes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyDcIqEnable {
    Start(PhyEstimatorStart),
    Measurement(PhyEstimatorMeasurement),
}

pub(crate) fn configure_target(
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    control: u16,
) {
    oer_chips_esp32s31_hal::radio::phy::iq_estimator::configure(registers, control);
}

pub(crate) fn set_enable_target(
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    enable: PhyDcIqEnable,
) {
    match enable {
        PhyDcIqEnable::Start(start) => {
            oer_chips_esp32s31_hal::radio::phy::iq_estimator::set_start_enabled(registers, start);
        }
        PhyDcIqEnable::Measurement(measurement) => {
            oer_chips_esp32s31_hal::radio::phy::iq_estimator::set_measurement_enabled(
                registers,
                measurement,
            );
        }
    }
}

pub(crate) fn sample_readiness_target(
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
) -> PhyDcIqReadinessSnapshot {
    use oer_chips_esp32s31_hal::radio::phy::iq_estimator::EstimatorReadiness;
    match oer_chips_esp32s31_hal::radio::phy::iq_estimator::sample_readiness(registers) {
        EstimatorReadiness::Ready => PhyDcIqReadinessSnapshot {
            ready: true,
            activity: false,
        },
        EstimatorReadiness::Quiet => PhyDcIqReadinessSnapshot {
            ready: false,
            activity: false,
        },
        EstimatorReadiness::Active => PhyDcIqReadinessSnapshot {
            ready: false,
            activity: true,
        },
    }
}

pub(crate) fn read_accumulators_target(
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
) -> PhyDcIqAccumulatorSnapshot {
    let snapshot =
        oer_chips_esp32s31_hal::radio::phy::iq_estimator::read_dc_iq_accumulators(registers);
    PhyDcIqAccumulatorSnapshot {
        i: snapshot.i,
        q: snapshot.q,
        power: snapshot.power,
    }
}

/// The readiness poll's samples, each a read of the ready status: the
/// first at once after the measurement's enable, each later one after
/// [`READINESS_HOLD_MICROS`]. A poll that never sees ready spins
/// `READINESS_SAMPLES` × (the hold and a read), about 10 ms: the longest
/// stretch of every procedure over the estimator.
///
/// The count is ours. SOURCE: rev0 ROM `phy_iq_est_enable` (0x2f82_89d4)
/// spins on the ready bit with no bound and no delay between its reads.
pub(crate) const READINESS_SAMPLES: u32 = 10_000;
/// The hold after a sample that is not ready.
pub(crate) const READINESS_HOLD_MICROS: u64 = 1;
const READINESS_HOLD: SettleLimit = settle_of(READINESS_HOLD_MICROS);
/// The vendor's delay after the start's enable and after the
/// measurement's disable. SOURCE: rev0 ROM `phy_iq_est_enable` and
/// `phy_iq_est_disable`, `ets_delay_us(1)` each.
pub(crate) const ENABLE_SETTLE_MICROS: u64 = 1;
const ENABLE_SETTLE: SettleLimit = settle_of(ENABLE_SETTLE_MICROS);

/// The longest [`dc_iq`] spins: its two enable settles and a poll that
/// never sees ready, every sample with its hold.
#[cfg(test)]
pub(crate) const DC_IQ_BOUND: Duration = Duration::from_micros(
    2 * ENABLE_SETTLE_MICROS + READINESS_SAMPLES as u64 * READINESS_HOLD_MICROS,
);

const fn settle_of(micros: u64) -> SettleLimit {
    match SettleLimit::new(Duration::from_micros(micros)) {
        Some(limit) => limit,
        None => panic!("the hold lies within the longest a settle may wait"),
    }
}

/// What the readiness poll saw: ready or not, and how many samples that
/// were not ready showed the activity indication, counted with the
/// vendor's wrap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Readiness {
    pub(crate) ready: bool,
    pub(crate) activity_edges: u16,
}

/// The estimator's readiness poll, the one every procedure over the
/// estimator takes: [`READINESS_SAMPLES`] reads at most, a hold of
/// [`READINESS_HOLD_MICROS`] after each that is not ready, tallied as one
/// poll of [`Polled::DcIqReadiness`].
pub(crate) fn await_ready<D: PhyShortDelay, K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
) -> Readiness {
    const {
        if (D::MAX_MICROS as u64) < READINESS_HOLD_MICROS {
            panic!("the backend completes the estimator poll's hold");
        }
    }
    let started = poll_started(counter);
    let mut reads = 0_u32;
    let mut readiness = Readiness {
        ready: false,
        activity_edges: 0,
    };
    for _ in 0..READINESS_SAMPLES {
        reads = reads.saturating_add(1);
        let sample = sample_readiness_target(registers);
        if sample.ready {
            readiness.ready = true;
            break;
        }
        if sample.activity {
            // SOURCE: rev0 ROM `phy_iq_est_enable` counts the indication
            // in a halfword that wraps.
            readiness.activity_edges = readiness.activity_edges.wrapping_add(1);
        }
        D::settle(counter, READINESS_HOLD);
    }
    poll_ended(
        counter,
        Polled::DcIqReadiness,
        started,
        reads,
        readiness.ready,
    );
    readiness
}

/// The estimator's start, as the vendor's `phy_iq_est_enable` begins it:
/// the control word, the start's enable, its 1 µs, the measurement's
/// enable. The readiness poll ([`await_ready`]) follows.
pub(crate) fn enable<D: PhyShortDelay, K: SettleCounter + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    control: u16,
) {
    const {
        if (D::MAX_MICROS as u64) < ENABLE_SETTLE_MICROS {
            panic!("the backend completes the estimator's enable settle");
        }
    }
    configure_target(registers, control);
    set_enable_target(registers, PhyDcIqEnable::Start(PhyEstimatorStart::Enabled));
    D::settle(counter, ENABLE_SETTLE);
    set_enable_target(
        registers,
        PhyDcIqEnable::Measurement(PhyEstimatorMeasurement::Enabled),
    );
}

/// The vendor's `phy_iq_est_disable`, whole: the measurement's disable,
/// its 1 µs, the start's disable.
pub(crate) fn disable<D: PhyShortDelay, K: SettleCounter + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
) {
    const {
        if (D::MAX_MICROS as u64) < ENABLE_SETTLE_MICROS {
            panic!("the backend completes the estimator's disable settle");
        }
    }
    set_enable_target(
        registers,
        PhyDcIqEnable::Measurement(PhyEstimatorMeasurement::Disabled),
    );
    D::settle(counter, ENABLE_SETTLE);
    set_enable_target(registers, PhyDcIqEnable::Start(PhyEstimatorStart::Disabled));
}

/// One DC/IQ estimate, whole: rev0 ROM `phy_dc_iq_est`. The estimator's
/// start ([`enable`]), the readiness poll ([`await_ready`]), the three
/// accumulators when it is ready, then the disable ([`disable`]), which
/// runs after a poll that ran out too.
///
/// # Errors
///
/// [`PhyFault::EstimatorReady`]: the poll never saw ready; the estimator
/// is disabled and the record keeps `site`.
pub(crate) fn dc_iq<D: PhyShortDelay, K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    request: PhyDcIqEstimateRequest,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<PhyDcIqEstimateOutcome, PhyFault> {
    enable::<D, K>(counter, registers, request.control);
    let readiness = await_ready::<D, K>(counter, registers);
    let accumulators = readiness.ready.then(|| read_accumulators_target(registers));
    disable::<D, K>(counter, registers);
    match accumulators {
        Some(accumulators) => Ok(PhyDcIqEstimateOutcome {
            request,
            estimate: calculate_dc_iq_estimate(request, accumulators),
            readiness_activity_edges: readiness.activity_edges,
        }),
        None => {
            record.exhausted(site, Transaction::EstimatorReady);
            Err(PhyFault::EstimatorReady)
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyDcIqDelayPhase {
    Start,
    Stop,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyDcIqAction {
    Configure(PhyDcIqEstimateRequest),
    SetEnable {
        request: PhyDcIqEstimateRequest,
        enable: PhyDcIqEnable,
    },
    DelayMicros {
        request: PhyDcIqEstimateRequest,
        phase: PhyDcIqDelayPhase,
        micros: u32,
    },
    AwaitReadinessEdge {
        request: PhyDcIqEstimateRequest,
        readiness_activity_edges: u16,
        readiness_samples: u16,
    },
    ReadAccumulators(PhyDcIqEstimateRequest),
    Complete(PhyDcIqEstimateOutcome),
    Failed(PhyDcIqFailure),
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyDcIqCompletion {
    /// Setup and the first false-ready observation, with measurement still on.
    CapturePending {
        request: PhyDcIqEstimateRequest,
        snapshot: PhyDcIqReadinessSnapshot,
    },
    /// The ready/accumulator/disable atom has completed under the same owner.
    /// No accumulators means the observation limit was reached before a read.
    CaptureFinished {
        request: PhyDcIqEstimateRequest,
        accumulators: Option<PhyDcIqAccumulatorSnapshot>,
    },
    Configured(PhyDcIqEstimateRequest),
    EnableSet {
        request: PhyDcIqEstimateRequest,
        enable: PhyDcIqEnable,
    },
    DelayElapsed {
        request: PhyDcIqEstimateRequest,
        phase: PhyDcIqDelayPhase,
        micros: u32,
    },
    ReadinessObserved {
        request: PhyDcIqEstimateRequest,
        snapshot: PhyDcIqReadinessSnapshot,
    },
    /// Only today's comparisons on the journal still drive a readiness
    /// poll through this machine.
    #[cfg(test)]
    ReadinessTimedOut(PhyDcIqEstimateRequest),
    AccumulatorsRead {
        request: PhyDcIqEstimateRequest,
        snapshot: PhyDcIqAccumulatorSnapshot,
    },
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyDcIqTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyDcIqTerminal {
    Complete(PhyDcIqEstimateOutcome),
    #[cfg(test)]
    Failed(PhyDcIqFailure),
}

/// One complete ROM-shaped estimator transaction lowered only from its
/// initial state. The target executor keeps the register sequence, both
/// one-microsecond settles and the readiness loop inside this narrow value;
/// the state transition is committed once after hardware cleanup.
#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub(crate) struct PhyDcIqTargetTransaction {
    request: PhyDcIqEstimateRequest,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub(crate) struct PhyDcIqTargetCompletion {
    request: PhyDcIqEstimateRequest,
    terminal: PhyDcIqTerminal,
    operations: u16,
}

#[cfg(test)]
impl PhyDcIqTargetCompletion {
    pub(crate) const fn operations(&self) -> u16 {
        self.operations
    }

    #[cfg(test)]
    pub(crate) const fn into_terminal(self) -> Result<PhyDcIqEstimateOutcome, PhyDcIqFailure> {
        match self.terminal {
            PhyDcIqTerminal::Complete(outcome) => Ok(outcome),
            PhyDcIqTerminal::Failed(failure) => Err(failure),
        }
    }
}

#[cfg(test)]
impl PhyDcIqTargetTransaction {
    pub(crate) const fn new(request: PhyDcIqEstimateRequest) -> Self {
        Self { request }
    }

    /// Execute the exact complete `phy_dc_iq_est` hardware envelope.
    ///
    /// The ready register and three accumulators remain adjacent, as in ROM.
    /// A finite readiness bound is the sole intentional safety extension. A
    /// timeout still executes measurement-disable, settle and start-disable
    /// before returning its typed failure completion.
    #[cfg(test)]
    #[allow(
        clippy::too_many_arguments,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )]
    #[inline(always)]
    pub(crate) fn execute_with<C, E>(
        self,
        maximum_samples: u16,
        context: &mut C,
        mut configure: impl FnMut(&mut C, u16),
        mut set_enable: impl FnMut(&mut C, PhyDcIqEnable),
        mut settle: impl FnMut(&mut C, u32) -> Result<(), E>,
        mut read: impl FnMut(&mut C) -> PhyDcIqReadinessSnapshot,
        mut read_accumulators: impl FnMut(&mut C) -> PhyDcIqAccumulatorSnapshot,
    ) -> Result<PhyDcIqTargetCompletion, E> {
        configure(context, self.request.control);
        set_enable(context, PhyDcIqEnable::Start(PhyEstimatorStart::Enabled));
        settle(context, 1)?;
        set_enable(
            context,
            PhyDcIqEnable::Measurement(PhyEstimatorMeasurement::Enabled),
        );

        let mut observations = 0_u16;
        let mut activity_edges = 0_u16;
        let terminal = loop {
            if observations == maximum_samples {
                break PhyDcIqTerminal::Failed(PhyDcIqFailure::ReadinessTimedOut {
                    request: self.request,
                    readiness_activity_edges: activity_edges,
                });
            }
            let snapshot = read(context);
            observations += 1;
            if snapshot.ready {
                let accumulators = read_accumulators(context);
                break PhyDcIqTerminal::Complete(PhyDcIqEstimateOutcome {
                    request: self.request,
                    estimate: calculate_dc_iq_estimate(self.request, accumulators),
                    readiness_activity_edges: activity_edges,
                });
            }
            if snapshot.activity {
                activity_edges = activity_edges.wrapping_add(1);
            }
        };

        set_enable(
            context,
            PhyDcIqEnable::Measurement(PhyEstimatorMeasurement::Disabled),
        );
        settle(context, 1)?;
        set_enable(context, PhyDcIqEnable::Start(PhyEstimatorStart::Disabled));
        let accumulator_read = u16::from(matches!(terminal, PhyDcIqTerminal::Complete(_)));
        Ok(PhyDcIqTargetCompletion {
            request: self.request,
            terminal,
            // Configure, start-enable, first settle, measurement-enable,
            // readiness reads, optional accumulator read, measurement-disable,
            // second settle and start-disable.
            operations: observations
                .saturating_add(accumulator_read)
                .saturating_add(7),
        })
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyDcIqStep {
    Configure,
    EnableStart,
    StartDelay,
    EnableMeasurement,
    AwaitReadiness,
    ReadAccumulators,
    DisableMeasurement(PhyDcIqTerminal),
    StopDelay(PhyDcIqTerminal),
    DisableStart(PhyDcIqTerminal),
    Complete(PhyDcIqEstimateOutcome),
    Failed(PhyDcIqFailure),
}

/// Exact stateless translation of rev0 ROM `phy_linear_to_db`.
///
/// The lookup table is the sixteen-byte image at ROM address `0x2f84_832c`.
/// Shift counts retain RISC-V's low-five-bit behavior.
pub fn phy_linear_to_db(value: i32, scale: u8) -> i32 {
    let scaled = if scale <= 2 {
        value.wrapping_shl(u32::from(3 - scale))
    } else {
        value >> (u32::from(scale - 3) & 0x1f)
    };
    let exponent = i32::from((28_i32.wrapping_sub((scaled as u32).leading_zeros() as i32)) as i8);
    let (exponent, fraction) = if exponent > 0 {
        (
            exponent,
            ((scaled >> ((exponent - 1) as u32)) & 0x0f) as usize,
        )
    } else {
        (0, (scaled & 0x0f) as usize)
    };
    let result = (exponent as u16)
        .wrapping_mul(48)
        .wrapping_add(u16::from(LINEAR_TO_DB_FRACTION[fraction]));
    i32::from(result as i16)
}

/// Convert the three exact accumulator words read after the ready edge.
pub fn calculate_dc_iq_estimate(
    request: PhyDcIqEstimateRequest,
    snapshot: PhyDcIqAccumulatorSnapshot,
) -> PhyDcIqEstimate {
    let shift = if request.mode == 0 { 6 } else { 4 };
    let divisor = i32::from(request.control) + 1;
    let i = (snapshot.i >> shift) / divisor;
    let q = (snapshot.q >> shift) / divisor;
    let squares = i.wrapping_mul(i).wrapping_add(q.wrapping_mul(q));
    let squares = if request.mode == 0 {
        squares
    } else {
        squares >> 4
    };
    let linear = (snapshot.power / divisor)
        .wrapping_shl(3)
        .wrapping_sub(squares);
    let linear = if linear < 0 { 0 } else { linear };
    let power = phy_linear_to_db(linear, 0).wrapping_add(8) >> 4;
    PhyDcIqEstimate { i, q, power }
}

#[cfg(test)]
/// Heap-free, externally driven replacement for the complete DC/IQ estimator.
///
/// A false readiness observation represents an independently delivered
/// hardware edge; it never schedules or performs another observation. The
/// owner can instead deliver `ReadinessTimedOut`, after which the transition
/// executes the same disable/one-microsecond/disable tail before returning a
/// typed failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyDcIqEstimateTransition {
    request: PhyDcIqEstimateRequest,
    readiness_activity_edges: u16,
    readiness_samples: u16,
    step: PhyDcIqStep,
}

#[cfg(test)]
impl PhyDcIqEstimateTransition {
    pub const fn new(request: PhyDcIqEstimateRequest) -> Self {
        Self {
            request,
            readiness_activity_edges: 0,
            readiness_samples: 0,
            step: PhyDcIqStep::Configure,
        }
    }

    #[cfg(test)]
    pub(crate) fn lower_target_transaction(
        &self,
    ) -> Result<PhyDcIqTargetTransaction, PhyDcIqBindingError> {
        if !matches!(self.step, PhyDcIqStep::Configure) {
            return Err(PhyDcIqBindingError::UnsupportedAction);
        }
        Ok(PhyDcIqTargetTransaction::new(self.request))
    }

    #[cfg(test)]
    pub(crate) fn advance_target_transaction(
        &mut self,
        completion: PhyDcIqTargetCompletion,
    ) -> Result<(), PhyDcIqTransitionError> {
        if !matches!(self.step, PhyDcIqStep::Configure) {
            return Err(PhyDcIqTransitionError::WrongCompletion);
        }
        if completion.request != self.request {
            return Err(PhyDcIqTransitionError::WrongCompletion);
        }
        self.step = match completion.terminal {
            PhyDcIqTerminal::Complete(outcome) => PhyDcIqStep::Complete(outcome),
            #[cfg(test)]
            PhyDcIqTerminal::Failed(failure) => PhyDcIqStep::Failed(failure),
        };
        Ok(())
    }

    pub const fn action(&self) -> PhyDcIqAction {
        match self.step {
            PhyDcIqStep::Configure => PhyDcIqAction::Configure(self.request),
            PhyDcIqStep::EnableStart => PhyDcIqAction::SetEnable {
                request: self.request,
                enable: PhyDcIqEnable::Start(PhyEstimatorStart::Enabled),
            },
            PhyDcIqStep::StartDelay => PhyDcIqAction::DelayMicros {
                request: self.request,
                phase: PhyDcIqDelayPhase::Start,
                micros: 1,
            },
            PhyDcIqStep::EnableMeasurement => PhyDcIqAction::SetEnable {
                request: self.request,
                enable: PhyDcIqEnable::Measurement(PhyEstimatorMeasurement::Enabled),
            },
            PhyDcIqStep::AwaitReadiness => PhyDcIqAction::AwaitReadinessEdge {
                request: self.request,
                readiness_activity_edges: self.readiness_activity_edges,
                readiness_samples: self.readiness_samples,
            },
            PhyDcIqStep::ReadAccumulators => PhyDcIqAction::ReadAccumulators(self.request),
            PhyDcIqStep::DisableMeasurement(_) => PhyDcIqAction::SetEnable {
                request: self.request,
                enable: PhyDcIqEnable::Measurement(PhyEstimatorMeasurement::Disabled),
            },
            PhyDcIqStep::StopDelay(_) => PhyDcIqAction::DelayMicros {
                request: self.request,
                phase: PhyDcIqDelayPhase::Stop,
                micros: 1,
            },
            PhyDcIqStep::DisableStart(_) => PhyDcIqAction::SetEnable {
                request: self.request,
                enable: PhyDcIqEnable::Start(PhyEstimatorStart::Disabled),
            },
            PhyDcIqStep::Complete(outcome) => PhyDcIqAction::Complete(outcome),
            PhyDcIqStep::Failed(failure) => PhyDcIqAction::Failed(failure),
        }
    }

    pub fn advance(&mut self, completion: PhyDcIqCompletion) -> Result<(), PhyDcIqTransitionError> {
        self.step = match (self.step, completion) {
            (
                PhyDcIqStep::Configure | PhyDcIqStep::AwaitReadiness,
                PhyDcIqCompletion::CaptureFinished {
                    request,
                    accumulators,
                },
            ) if request == self.request => match accumulators {
                Some(snapshot) => {
                    self.readiness_samples = self.readiness_samples.saturating_add(1);
                    PhyDcIqStep::Complete(PhyDcIqEstimateOutcome {
                        request,
                        estimate: calculate_dc_iq_estimate(request, snapshot),
                        readiness_activity_edges: self.readiness_activity_edges,
                    })
                }
                None => PhyDcIqStep::Failed(PhyDcIqFailure::ReadinessTimedOut {
                    request,
                    readiness_activity_edges: self.readiness_activity_edges,
                }),
            },
            (PhyDcIqStep::Configure, PhyDcIqCompletion::CapturePending { request, snapshot })
                if request == self.request && !snapshot.ready =>
            {
                self.readiness_samples = 1;
                self.readiness_activity_edges = u16::from(snapshot.activity);
                PhyDcIqStep::AwaitReadiness
            }
            (PhyDcIqStep::Configure, PhyDcIqCompletion::Configured(request))
                if request == self.request =>
            {
                PhyDcIqStep::EnableStart
            }
            (
                PhyDcIqStep::EnableStart,
                PhyDcIqCompletion::EnableSet {
                    request,
                    enable: PhyDcIqEnable::Start(PhyEstimatorStart::Enabled),
                },
            ) if request == self.request => PhyDcIqStep::StartDelay,
            (
                PhyDcIqStep::StartDelay,
                PhyDcIqCompletion::DelayElapsed {
                    request,
                    phase: PhyDcIqDelayPhase::Start,
                    micros: 1,
                },
            ) if request == self.request => PhyDcIqStep::EnableMeasurement,
            (
                PhyDcIqStep::EnableMeasurement,
                PhyDcIqCompletion::EnableSet {
                    request,
                    enable: PhyDcIqEnable::Measurement(PhyEstimatorMeasurement::Enabled),
                },
            ) if request == self.request => PhyDcIqStep::AwaitReadiness,
            (
                PhyDcIqStep::AwaitReadiness,
                PhyDcIqCompletion::ReadinessObserved {
                    request,
                    snapshot: PhyDcIqReadinessSnapshot { ready: true, .. },
                },
            ) if request == self.request => {
                self.readiness_samples = self.readiness_samples.saturating_add(1);
                PhyDcIqStep::ReadAccumulators
            }
            (
                PhyDcIqStep::AwaitReadiness,
                PhyDcIqCompletion::ReadinessObserved {
                    request,
                    snapshot:
                        PhyDcIqReadinessSnapshot {
                            ready: false,
                            activity,
                        },
                },
            ) if request == self.request => {
                self.readiness_samples = self.readiness_samples.saturating_add(1);
                if activity {
                    self.readiness_activity_edges = self.readiness_activity_edges.wrapping_add(1);
                }
                PhyDcIqStep::AwaitReadiness
            }
            #[cfg(test)]
            (PhyDcIqStep::AwaitReadiness, PhyDcIqCompletion::ReadinessTimedOut(request))
                if request == self.request =>
            {
                PhyDcIqStep::DisableMeasurement(PhyDcIqTerminal::Failed(
                    PhyDcIqFailure::ReadinessTimedOut {
                        request,
                        readiness_activity_edges: self.readiness_activity_edges,
                    },
                ))
            }
            (
                PhyDcIqStep::ReadAccumulators,
                PhyDcIqCompletion::AccumulatorsRead { request, snapshot },
            ) if request == self.request => {
                PhyDcIqStep::DisableMeasurement(PhyDcIqTerminal::Complete(PhyDcIqEstimateOutcome {
                    request,
                    estimate: calculate_dc_iq_estimate(request, snapshot),
                    readiness_activity_edges: self.readiness_activity_edges,
                }))
            }
            (
                PhyDcIqStep::DisableMeasurement(terminal),
                PhyDcIqCompletion::EnableSet {
                    request,
                    enable: PhyDcIqEnable::Measurement(PhyEstimatorMeasurement::Disabled),
                },
            ) if request == self.request => PhyDcIqStep::StopDelay(terminal),
            (
                PhyDcIqStep::StopDelay(terminal),
                PhyDcIqCompletion::DelayElapsed {
                    request,
                    phase: PhyDcIqDelayPhase::Stop,
                    micros: 1,
                },
            ) if request == self.request => PhyDcIqStep::DisableStart(terminal),
            (
                PhyDcIqStep::DisableStart(terminal),
                PhyDcIqCompletion::EnableSet {
                    request,
                    enable: PhyDcIqEnable::Start(PhyEstimatorStart::Disabled),
                },
            ) if request == self.request => match terminal {
                PhyDcIqTerminal::Complete(outcome) => PhyDcIqStep::Complete(outcome),
                #[cfg(test)]
                PhyDcIqTerminal::Failed(failure) => PhyDcIqStep::Failed(failure),
            },
            (PhyDcIqStep::Complete(_), _) | (PhyDcIqStep::Failed(_), _) => {
                return Err(PhyDcIqTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyDcIqTransitionError::WrongCompletion),
        };
        Ok(())
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyDcIqBindingError {
    UnsupportedAction,
}

#[cfg(test)]
/// The actions this binding admits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyDcIqMmioAction {
    Configure(PhyDcIqEstimateRequest),
    SetEnable {
        request: PhyDcIqEstimateRequest,
        enable: PhyDcIqEnable,
    },
    ReadAccumulators(PhyDcIqEstimateRequest),
}

#[cfg(test)]
#[derive(Debug, Eq, PartialEq)]
pub struct PhyDcIqMmioBinding {
    action: PhyDcIqMmioAction,
}

#[cfg(test)]
impl PhyDcIqMmioBinding {
    pub fn new(action: PhyDcIqAction) -> Result<Self, PhyDcIqBindingError> {
        let action = match action {
            PhyDcIqAction::Configure(v0) => PhyDcIqMmioAction::Configure(v0),
            PhyDcIqAction::SetEnable { request, enable } => {
                PhyDcIqMmioAction::SetEnable { request, enable }
            }
            PhyDcIqAction::ReadAccumulators(v0) => PhyDcIqMmioAction::ReadAccumulators(v0),
            _ => return Err(PhyDcIqBindingError::UnsupportedAction),
        };
        Ok(Self { action })
    }

    /// Start and observe the first edge without yielding inside the enable sequence.
    #[cfg(test)]
    #[allow(
        clippy::too_many_arguments,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )]
    pub(crate) fn capture_with<C, E>(
        self,
        context: &mut C,
        configure: impl FnOnce(&mut C, u16),
        enable: impl FnMut(&mut C, PhyDcIqEnable),
        settle: impl FnMut(&mut C, u32) -> Result<(), E>,
        read: impl FnOnce(&mut C) -> PhyDcIqReadinessSnapshot,
        accumulators: impl FnOnce(&mut C) -> PhyDcIqAccumulatorSnapshot,
    ) -> Result<PhyDcIqCompletion, E> {
        let PhyDcIqMmioAction::Configure(request) = self.action else {
            panic!("capture starts only from estimator configuration");
        };
        Self::capture_request(
            request,
            context,
            configure,
            enable,
            settle,
            read,
            accumulators,
        )
    }

    fn capture_request<C, E>(
        request: PhyDcIqEstimateRequest,
        context: &mut C,
        configure: impl FnOnce(&mut C, u16),
        mut enable: impl FnMut(&mut C, PhyDcIqEnable),
        mut settle: impl FnMut(&mut C, u32) -> Result<(), E>,
        read: impl FnOnce(&mut C) -> PhyDcIqReadinessSnapshot,
        accumulators: impl FnOnce(&mut C) -> PhyDcIqAccumulatorSnapshot,
    ) -> Result<PhyDcIqCompletion, E> {
        configure(context, request.control);
        enable(context, PhyDcIqEnable::Start(PhyEstimatorStart::Enabled));
        settle(context, 1)?;
        enable(
            context,
            PhyDcIqEnable::Measurement(PhyEstimatorMeasurement::Enabled),
        );
        let binding = PhyDcIqReadinessBinding {
            action: PhyDcIqReadinessAction::AwaitReadinessEdge {
                request,
                readiness_activity_edges: 0,
                readiness_samples: 0,
            },
        };
        let completion = binding.capture_with(
            crate::HARDWARE_EDGE_LIMIT,
            context,
            read,
            accumulators,
            enable,
            settle,
        )?;
        Ok(match completion {
            PhyDcIqCompletion::ReadinessObserved { request, snapshot } => {
                PhyDcIqCompletion::CapturePending { request, snapshot }
            }
            completion => completion,
        })
    }

    pub(crate) fn capture_target<
        D: crate::executor::wait::PhyShortDelay,
        K: oer_portable_settle::SettleCounter + ?Sized,
    >(
        self,
        counter: &K,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    ) -> Result<PhyDcIqCompletion, crate::target_executor::PhyTargetPortError> {
        let PhyDcIqMmioAction::Configure(request) = self.action else {
            return Ok(self.execute_target(registers));
        };
        Self::capture_request(
            request,
            registers,
            configure_target,
            set_enable_target,
            |_, micros| {
                let limit = crate::executor::wait::short_limit::<D>(u64::from(micros)).ok_or(
                    crate::target_executor::PhyTargetPortError::HardwareCapabilityUnavailable,
                )?;
                D::settle(counter, limit);
                Ok(())
            },
            sample_readiness_target,
            read_accumulators_target,
        )
    }

    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    ) -> PhyDcIqCompletion {
        match self.action {
            PhyDcIqMmioAction::Configure(request) => {
                configure_target(registers, request.control);
                PhyDcIqCompletion::Configured(request)
            }
            PhyDcIqMmioAction::SetEnable { request, enable } => {
                set_enable_target(registers, enable);
                PhyDcIqCompletion::EnableSet { request, enable }
            }
            PhyDcIqMmioAction::ReadAccumulators(request) => PhyDcIqCompletion::AccumulatorsRead {
                request,
                snapshot: read_accumulators_target(registers),
            },
        }
    }
}

#[cfg(test)]
/// The actions this binding admits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyDcIqReadinessAction {
    AwaitReadinessEdge {
        request: PhyDcIqEstimateRequest,
        readiness_activity_edges: u16,
        readiness_samples: u16,
    },
}

#[cfg(test)]
/// Non-cloneable async boundary for one scheduled readiness observation.
#[derive(Debug, Eq, PartialEq)]
pub struct PhyDcIqReadinessBinding {
    action: PhyDcIqReadinessAction,
}

#[cfg(test)]
impl PhyDcIqReadinessBinding {
    pub(crate) fn capture_target<
        D: crate::executor::wait::PhyShortDelay,
        K: oer_portable_settle::SettleCounter + ?Sized,
    >(
        self,
        counter: &K,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    ) -> Result<PhyDcIqCompletion, crate::target_executor::PhyTargetPortError> {
        self.capture_with(
            crate::HARDWARE_EDGE_LIMIT,
            registers,
            sample_readiness_target,
            read_accumulators_target,
            set_enable_target,
            |_, micros| {
                let limit = crate::executor::wait::short_limit::<D>(u64::from(micros)).ok_or(
                    crate::target_executor::PhyTargetPortError::HardwareCapabilityUnavailable,
                )?;
                D::settle(counter, limit);
                Ok(())
            },
        )
    }
    /// Keep ready, all three reads and the disable tail in one hardware atom.
    /// A false-ready result leaves the measurement enabled for a timer retry.
    pub(crate) fn capture_with<C, E>(
        self,
        maximum_samples: u16,
        context: &mut C,
        read: impl FnOnce(&mut C) -> PhyDcIqReadinessSnapshot,
        accumulators: impl FnOnce(&mut C) -> PhyDcIqAccumulatorSnapshot,
        mut enable: impl FnMut(&mut C, PhyDcIqEnable),
        settle: impl FnOnce(&mut C, u32) -> Result<(), E>,
    ) -> Result<PhyDcIqCompletion, E> {
        let PhyDcIqReadinessAction::AwaitReadinessEdge { request, .. } = self.action;
        let accumulators = if self.samples() >= maximum_samples {
            None
        } else {
            let snapshot = read(context);
            if !snapshot.ready {
                return Ok(PhyDcIqCompletion::ReadinessObserved { request, snapshot });
            }
            Some(accumulators(context))
        };
        enable(
            context,
            PhyDcIqEnable::Measurement(PhyEstimatorMeasurement::Disabled),
        );
        settle(context, 1)?;
        enable(context, PhyDcIqEnable::Start(PhyEstimatorStart::Disabled));
        Ok(PhyDcIqCompletion::CaptureFinished {
            request,
            accumulators,
        })
    }
    pub fn new(action: PhyDcIqAction) -> Result<Self, PhyDcIqBindingError> {
        let action = match action {
            PhyDcIqAction::AwaitReadinessEdge {
                request,
                readiness_activity_edges,
                readiness_samples,
            } => PhyDcIqReadinessAction::AwaitReadinessEdge {
                request,
                readiness_activity_edges,
                readiness_samples,
            },
            _ => return Err(PhyDcIqBindingError::UnsupportedAction),
        };
        Ok(Self { action })
    }

    pub const fn samples(&self) -> u16 {
        match self.action {
            PhyDcIqReadinessAction::AwaitReadinessEdge {
                readiness_samples, ..
            } => readiness_samples,
        }
    }

    /// Rev0 ROM phy_iq_est_enable reads ready immediately after enabling the
    /// measurement (0x2f828a54 -> 0x2f828a5c). Its 1-us start settle precedes
    /// that enable. The retry loop also samples directly, without a delay.
    /// The finite sample bound is retained; it is not an elapsed-time budget.
    #[cfg(test)]
    pub(crate) fn observe_with(
        self,
        maximum_samples: u16,
        read: impl FnOnce() -> PhyDcIqReadinessSnapshot,
    ) -> PhyDcIqCompletion {
        if self.samples() >= maximum_samples {
            return self.into_timeout_completion();
        }
        let PhyDcIqReadinessAction::AwaitReadinessEdge { request, .. } = self.action;
        PhyDcIqCompletion::ReadinessObserved {
            request,
            snapshot: read(),
        }
    }

    #[cfg(test)]
    pub fn into_timeout_completion(self) -> PhyDcIqCompletion {
        let PhyDcIqReadinessAction::AwaitReadinessEdge { request, .. } = self.action;
        PhyDcIqCompletion::ReadinessTimedOut(request)
    }
}

#[cfg(test)]
#[derive(Debug, Eq, PartialEq)]
pub struct PhyDcIqTimerBinding {
    request: PhyDcIqEstimateRequest,
    phase: PhyDcIqDelayPhase,
    micros: u32,
}

#[cfg(test)]
impl PhyDcIqTimerBinding {
    pub fn new(action: PhyDcIqAction) -> Result<Self, PhyDcIqBindingError> {
        match action {
            PhyDcIqAction::DelayMicros {
                request,
                phase,
                micros,
            } => Ok(Self {
                request,
                phase,
                micros,
            }),
            _ => Err(PhyDcIqBindingError::UnsupportedAction),
        }
    }

    pub const fn micros(&self) -> u32 {
        self.micros
    }

    pub const fn into_completion(self) -> PhyDcIqCompletion {
        PhyDcIqCompletion::DelayElapsed {
            request: self.request,
            phase: self.phase,
            micros: self.micros,
        }
    }
}

#[cfg(test)]
#[derive(Debug, Eq, PartialEq)]
pub enum PhyDcIqExternalBinding {
    Mmio(PhyDcIqMmioBinding),
    Timer(PhyDcIqTimerBinding),
    Readiness(PhyDcIqReadinessBinding),
}

#[cfg(test)]
impl PhyDcIqExternalBinding {
    pub fn lower(action: PhyDcIqAction) -> Result<Self, PhyDcIqBindingError> {
        if let Ok(binding) = PhyDcIqReadinessBinding::new(action) {
            return Ok(Self::Readiness(binding));
        }
        if let Ok(binding) = PhyDcIqMmioBinding::new(action) {
            return Ok(Self::Mmio(binding));
        }
        if let Ok(binding) = PhyDcIqTimerBinding::new(action) {
            return Ok(Self::Timer(binding));
        }
        Err(PhyDcIqBindingError::UnsupportedAction)
    }
}

#[cfg(test)]
mod tests;
