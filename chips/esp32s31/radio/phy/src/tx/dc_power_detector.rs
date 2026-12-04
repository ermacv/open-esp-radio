//! Rust-owned TX-DC calibration through the power detector.
//!
//! The pinned esp-phy-lib supplies the 562-byte root
//! `phy_txdc_cal_pwdet_init` and its 948-byte search child
//! `phy_txdc_cal_pwdet_new`. Runtime Wi-Fi and BT/154 use the cleanup-enabled
//! form; vendor diagnostic branches are omitted.
//! The semantic model exposes every delay, SAR observation and PBus force as
//! an externally completed action. The production target executes the same
//! finite graph inside an owned PHY transaction. PBus work stays direct;
//! each SAR/PWDET conversion transfers hardware custody to the P2 timer
//! handler and returns before the search advances.

use crate::analog::pbus::ForceTest;
use crate::analog::pbus::{PbusPath, PbusPoint, Selector};
use crate::ordinal::Ordinal;
#[cfg(test)]
use crate::tx::calibration::{
    PhyToneSarAction, PhyToneSarCompletion, PhyToneSarFailure, PhyToneSarRequest,
    PhyToneSarTransition,
};
use oer_chips_esp32s31_hal::types::PhyClockPair;

#[cfg(test)]
const COMPONENT_COUNT: u8 = 2;
#[cfg(test)]
const SCAN_DIRECTION_COUNT: u8 = 2;
const SCAN_POINT_LIMIT: u8 = 50;
const PRECHECK_LIMIT: u8 = 2;
const MEASUREMENT_CAPACITY: usize = 100;
const DEFAULT_DCO: [u16; 4] = [0x100; 4];
const TX_BB_GAIN: [u16; 3] = [0, 0x80, 0x100];

type Row = Ordinal<{ TX_BB_GAIN.len() }>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxDcPwdetSearchRequest {
    pub identity: u8,
    pub initial: [u16; 4],
    pub clear_tone_after_ready: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxDcPwdetSearchOutcome {
    pub identity: u8,
    pub dco: [u16; 4],
    pub measurements: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcPwdetSearchAction {
    ForcePbus(ForceTest),
    DelayMicros {
        identity: u8,
        component: u8,
        measurement: u8,
        micros: u32,
    },
    ToneSar(PhyToneSarAction),
    Complete(PhyTxDcPwdetSearchOutcome),
    Failed(PhyTxDcPwdetSearchFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcPwdetSearchCompletion {
    PbusCompleted(ForceTest),
    PbusTimedOut(ForceTest),
    DelayElapsed {
        identity: u8,
        component: u8,
        measurement: u8,
        micros: u32,
    },
    ToneSar(PhyToneSarCompletion),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcPwdetSearchFailure {
    PbusTimedOut(ForceTest),
    ToneSar(PhyToneSarFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcPwdetSearchTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum MeasurementKind {
    PrecheckPositive,
    PrecheckNegative,
    Scan,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum SearchStep {
    ProgramDco {
        transaction: u8,
        kind: MeasurementKind,
    },
    Delay(MeasurementKind),
    Measure {
        kind: MeasurementKind,
        transition: PhyToneSarTransition,
    },
    CommitDco {
        transaction: u8,
    },
    Complete,
    Failed(PhyTxDcPwdetSearchFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxDcPwdetSearchTransition {
    request: PhyTxDcPwdetSearchRequest,
    step: SearchStep,
    working: [u16; 4],
    component: u8,
    precheck: u8,
    positive_step: u8,
    negative_step: u8,
    direction: u8,
    scan_offset: u8,
    boundary: u8,
    minimum: u16,
    samples: [u16; MEASUREMENT_CAPACITY],
    sample_count: u8,
    total_measurements: u8,
    positive_sample: u16,
}

#[cfg(test)]
impl PhyTxDcPwdetSearchTransition {
    #[cfg(test)]
    pub const fn new(request: PhyTxDcPwdetSearchRequest) -> Self {
        let mut working = request.initial;
        working[2] = working[2].wrapping_add(10);
        Self {
            request,
            step: SearchStep::ProgramDco {
                transaction: 0,
                kind: MeasurementKind::PrecheckPositive,
            },
            working,
            component: 0,
            precheck: 0,
            positive_step: 10,
            negative_step: 10,
            direction: 0,
            scan_offset: 0,
            boundary: 0,
            minimum: u16::MAX,
            samples: [0; MEASUREMENT_CAPACITY],
            sample_count: 0,
            total_measurements: 0,
            positive_sample: 0,
        }
    }

    /// This component's place in a DCO word: its last two entries.
    #[cfg(test)]
    fn component_of(&self, word: [u16; 4]) -> u16 {
        let [_, _, first, second] = word;
        if self.component == 0 { first } else { second }
    }

    #[cfg(test)]
    fn set_component(&mut self, value: u16) {
        let [_, _, first, second] = &mut self.working;
        *(if self.component == 0 { first } else { second }) = value;
    }

    #[cfg(test)]
    const fn dco_transaction(&self, transaction: u8) -> ForceTest {
        match transaction {
            0 => ForceTest::new(
                PbusPoint::new(Selector::DcoA, PbusPath::First),
                self.working[0],
            ),
            1 => ForceTest::new(
                PbusPoint::new(Selector::DcoB, PbusPath::First),
                self.working[1],
            ),
            2 => ForceTest::new(
                PbusPoint::new(Selector::DcoA, PbusPath::Second),
                self.working[2],
            ),
            _ => ForceTest::new(
                PbusPoint::new(Selector::DcoB, PbusPath::Second),
                self.working[3],
            ),
        }
    }

    #[cfg(test)]
    fn tone_sar(&self) -> PhyToneSarTransition {
        PhyToneSarTransition::new(PhyToneSarRequest {
            measurement: self
                .request
                .identity
                .wrapping_mul(64)
                .wrapping_add(self.total_measurements),
            samples: 2,
            clear_tone_after_ready: self.request.clear_tone_after_ready,
        })
        .expect("two samples are nonzero")
    }

    #[cfg(test)]
    fn set_component_delta(&mut self, delta: i16) {
        let value = self.component_of(self.request.initial);
        self.set_component(value.wrapping_add(delta as u16));
    }

    #[cfg(test)]
    fn program(&mut self, kind: MeasurementKind) {
        self.step = SearchStep::ProgramDco {
            transaction: 0,
            kind,
        };
    }

    #[cfg(test)]
    fn begin_scan(&mut self) {
        self.direction = 0;
        self.scan_offset = 0;
        self.boundary = 0;
        self.minimum = u16::MAX;
        self.sample_count = 0;
        self.set_component_delta(i16::from(self.positive_step));
        self.program(MeasurementKind::Scan);
    }

    #[cfg(test)]
    fn after_precheck(&mut self, negative_sample: u16) {
        if negative_sample.wrapping_add(15) < self.positive_sample {
            self.positive_step = self.positive_step.wrapping_sub(5);
        } else if negative_sample > self.positive_sample.wrapping_add(15) {
            self.negative_step = self.negative_step.wrapping_sub(5);
        } else {
            self.begin_scan();
            return;
        }
        self.precheck += 1;
        if self.precheck == PRECHECK_LIMIT {
            self.begin_scan();
        } else {
            self.set_component_delta(i16::from(self.positive_step));
            self.program(MeasurementKind::PrecheckPositive);
        }
    }

    #[cfg(test)]
    fn scan_sample(&mut self, sample: u16) {
        const {
            if 2 * SCAN_POINT_LIMIT as usize > MEASUREMENT_CAPACITY {
                panic!("the samples of both directions fit their array");
            }
        }
        if let Some(place) = self.samples.get_mut(usize::from(self.sample_count)) {
            *place = sample;
        }
        self.sample_count = self.sample_count.saturating_add(1);
        if sample < self.minimum {
            self.minimum = sample;
        }
        let keep_scanning = (self.scan_offset < 6 || sample <= self.minimum.wrapping_add(30))
            && self.scan_offset + 1 != SCAN_POINT_LIMIT;
        if keep_scanning {
            self.scan_offset += 1;
            let delta = if self.direction == 0 {
                i16::from(self.positive_step) + i16::from(self.scan_offset)
            } else {
                -(i16::from(self.negative_step) + i16::from(self.scan_offset))
            };
            self.set_component_delta(delta);
            self.program(MeasurementKind::Scan);
        } else if self.direction + 1 != SCAN_DIRECTION_COUNT {
            self.boundary = self.scan_offset;
            self.direction = 1;
            self.scan_offset = 0;
            self.minimum = u16::MAX;
            self.set_component_delta(-i16::from(self.negative_step));
            self.program(MeasurementKind::Scan);
        } else {
            self.finish_component();
        }
    }

    #[cfg(test)]
    fn finish_component(&mut self) {
        let count = usize::from(self.sample_count).min(MEASUREMENT_CAPACITY);
        let boundary = self.boundary as usize;
        let samples = self.samples.get_mut(..count).unwrap_or_default();
        for index in 0..count {
            let neighbour = if index == 0 || index == boundary + 1 {
                samples.get(index + 1).copied()
            } else {
                index
                    .checked_sub(1)
                    .and_then(|before| samples.get(before).copied())
            };
            let head = index == 0 || index == boundary + 1;
            if let (Some(neighbour), Some(place)) = (neighbour, samples.get_mut(index))
                && (if head {
                    neighbour < *place
                } else {
                    *place < neighbour
                })
            {
                *place = neighbour;
            }
        }

        let first = self.samples[0];
        let first_negative = self
            .samples
            .get(..count)
            .and_then(|samples| samples.get(boundary + 1).or(samples.last()))
            .copied()
            .unwrap_or(first);
        let threshold = first.abs_diff(first_negative).max(20);
        let minimum = first.min(first_negative);
        let base = self.component_of(self.request.initial) as i16;
        let mut upper = base.wrapping_add(i16::from(self.positive_step));
        let low_bound = base.wrapping_sub(i16::from(self.negative_step));
        let mut lower = low_bound;
        for (index, sample) in self.samples.iter().take(count).enumerate() {
            if *sample <= minimum.wrapping_add(threshold) {
                let mut candidate = base
                    .wrapping_add(boundary as i16)
                    .wrapping_add(1)
                    .wrapping_sub(i16::from(self.negative_step))
                    .wrapping_sub(index as i16);
                if index <= boundary {
                    upper = base
                        .wrapping_add(i16::from(self.positive_step))
                        .wrapping_add(index as i16);
                    candidate = low_bound;
                }
                lower = candidate;
            }
        }
        let result = upper.wrapping_add(lower).wrapping_add(1) / 2;
        self.set_component(result as u16);

        self.component += 1;
        if self.component == COMPONENT_COUNT {
            self.step = SearchStep::CommitDco { transaction: 0 };
        } else {
            // Scan state is reset by `begin_scan` before its first use.
            self.precheck = 0;
            self.positive_step = 10;
            self.negative_step = 10;
            self.set_component_delta(10);
            self.program(MeasurementKind::PrecheckPositive);
        }
    }

    #[cfg(test)]
    pub const fn action(&self) -> PhyTxDcPwdetSearchAction {
        match self.step {
            SearchStep::ProgramDco { transaction, .. } => {
                PhyTxDcPwdetSearchAction::ForcePbus(self.dco_transaction(transaction))
            }
            SearchStep::Delay(_) => PhyTxDcPwdetSearchAction::DelayMicros {
                identity: self.request.identity,
                component: self.component,
                measurement: self.total_measurements,
                micros: 10,
            },
            SearchStep::Measure { transition, .. } => {
                PhyTxDcPwdetSearchAction::ToneSar(transition.action())
            }
            SearchStep::CommitDco { transaction } => {
                PhyTxDcPwdetSearchAction::ForcePbus(self.dco_transaction(transaction))
            }
            SearchStep::Complete => PhyTxDcPwdetSearchAction::Complete(PhyTxDcPwdetSearchOutcome {
                identity: self.request.identity,
                dco: self.working,
                measurements: self.total_measurements,
            }),
            SearchStep::Failed(failure) => PhyTxDcPwdetSearchAction::Failed(failure),
        }
    }

    #[cfg(test)]
    pub const fn failure(&self) -> Option<PhyTxDcPwdetSearchFailure> {
        match self.step {
            SearchStep::Failed(failure) => Some(failure),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn advance(
        &mut self,
        completion: PhyTxDcPwdetSearchCompletion,
    ) -> Result<(), PhyTxDcPwdetSearchTransitionError> {
        match (self.step, completion) {
            (
                SearchStep::ProgramDco { transaction, kind },
                PhyTxDcPwdetSearchCompletion::PbusCompleted(completed),
            ) if completed == self.dco_transaction(transaction) => {
                self.step = if transaction == 3 {
                    SearchStep::Delay(kind)
                } else {
                    SearchStep::ProgramDco {
                        transaction: transaction + 1,
                        kind,
                    }
                };
            }
            (
                SearchStep::ProgramDco { transaction, .. },
                PhyTxDcPwdetSearchCompletion::PbusTimedOut(completed),
            ) if completed == self.dco_transaction(transaction) => {
                self.step = SearchStep::Failed(PhyTxDcPwdetSearchFailure::PbusTimedOut(completed));
            }
            (
                SearchStep::CommitDco { transaction },
                PhyTxDcPwdetSearchCompletion::PbusCompleted(completed),
            ) if completed == self.dco_transaction(transaction) => {
                self.step = if transaction == 3 {
                    SearchStep::Complete
                } else {
                    SearchStep::CommitDco {
                        transaction: transaction + 1,
                    }
                };
            }
            (
                SearchStep::CommitDco { transaction },
                PhyTxDcPwdetSearchCompletion::PbusTimedOut(completed),
            ) if completed == self.dco_transaction(transaction) => {
                self.step = SearchStep::Failed(PhyTxDcPwdetSearchFailure::PbusTimedOut(completed));
            }
            (
                SearchStep::Delay(kind),
                PhyTxDcPwdetSearchCompletion::DelayElapsed {
                    identity,
                    component,
                    measurement,
                    micros: 10,
                },
            ) if identity == self.request.identity
                && component == self.component
                && measurement == self.total_measurements =>
            {
                self.step = SearchStep::Measure {
                    kind,
                    transition: self.tone_sar(),
                };
            }
            (
                SearchStep::Measure {
                    kind,
                    mut transition,
                },
                PhyTxDcPwdetSearchCompletion::ToneSar(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxDcPwdetSearchTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyToneSarAction::Complete(outcome) => {
                        self.total_measurements = self.total_measurements.wrapping_add(1);
                        match kind {
                            MeasurementKind::PrecheckPositive => {
                                self.positive_sample = outcome.sample;
                                self.set_component_delta(-i16::from(self.negative_step));
                                self.program(MeasurementKind::PrecheckNegative);
                            }
                            MeasurementKind::PrecheckNegative => {
                                self.after_precheck(outcome.sample);
                            }
                            MeasurementKind::Scan => self.scan_sample(outcome.sample),
                        }
                    }
                    PhyToneSarAction::Failed(failure) => {
                        self.step = SearchStep::Failed(PhyTxDcPwdetSearchFailure::ToneSar(failure));
                    }
                    _ => self.step = SearchStep::Measure { kind, transition },
                }
            }
            (SearchStep::Complete | SearchStep::Failed(_), _) => {
                return Err(PhyTxDcPwdetSearchTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyTxDcPwdetSearchTransitionError::WrongCompletion),
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxDcPwdetParameters {
    pub dco: [[u16; 4]; 3],
    pub clear_tone_after_ready: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxDcPwdetOutcome {
    pub dco: [[u16; 4]; 3],
    pub total_measurements: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcPwdetFailure {
    PbusTimedOut(ForceTest),
    Search(PhyTxDcPwdetSearchFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcPwdetDelayPhase {
    InitialTone,
    WorkMode,
    WorkModePulse,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcPwdetAction {
    PrepareRegisters,
    ConfigureTxClock {
        state: PhyClockPair,
    },
    ConfigurePowerDetector,
    ConfigurePbusDebugMode,
    ReadPbus(crate::analog::pbus::PbusPoint),
    ForcePbus(ForceTest),
    ConfigureTone {
        enabled: bool,
        selector: u16,
        attenuation: u8,
    },
    DelayMicros {
        phase: PhyTxDcPwdetDelayPhase,
        micros: u32,
    },
    ConfigureSarCalibration,
    Search(PhyTxDcPwdetSearchAction),
    ConfigurePbusWorkMode,
    ConfigurePbusWorkModePulse,
    ClearPbusWorkModePulse,
    RestoreRegisters,
    Complete(PhyTxDcPwdetOutcome),
    Failed(PhyTxDcPwdetFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcPwdetCompletion {
    RegistersPrepared,
    TxClockConfigured {
        state: PhyClockPair,
    },
    PowerDetectorConfigured,
    PbusDebugModeConfigured,
    PbusRead {
        point: crate::analog::pbus::PbusPoint,
        value: u16,
    },
    PbusCompleted(ForceTest),
    PbusTimedOut(ForceTest),
    ToneConfigured {
        enabled: bool,
        selector: u16,
        attenuation: u8,
    },
    DelayElapsed {
        phase: PhyTxDcPwdetDelayPhase,
        micros: u32,
    },
    SarCalibrationConfigured,
    Search(PhyTxDcPwdetSearchCompletion),
    PbusWorkModeConfigured {
        settle_required: bool,
    },
    PbusWorkModePulseConfigured,
    PbusWorkModePulseCleared,
    RegistersRestored,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcPwdetTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum RootTerminal {
    Complete,
    Failed(PhyTxDcPwdetFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "the allocation-free calibration root retains one bounded search transition"
)]
#[cfg(test)]
enum RootStep {
    Prepare,
    ClockOn,
    PowerDetector,
    Debug,
    TxOff { index: u8 },
    RxOff { index: u8 },
    ToneOn,
    InitialDelay,
    TxOn { index: u8 },
    BluetoothReadForcedPath { tx_path_value: u8 },
    BluetoothForcePath { value: u16, tx_path_value: u8 },
    BluetoothForceTxPath { tx_path_value: u8 },
    Sar,
    ForceTxPath,
    Gain,
    Search(PhyTxDcPwdetSearchTransition),
    CleanupDco { index: u8, terminal: RootTerminal },
    CleanupTxOff { index: u8, terminal: RootTerminal },
    ToneOff(RootTerminal),
    WorkMode(RootTerminal),
    WorkModeDelay(RootTerminal),
    WorkModePulse(RootTerminal),
    WorkModePulseDelay(RootTerminal),
    WorkModePulseClear(RootTerminal),
    ClockOff(RootTerminal),
    Restore(RootTerminal),
    Complete,
    Failed(PhyTxDcPwdetFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxDcPwdetTransition {
    parameters: PhyTxDcPwdetParameters,
    mode: PhyTxDcPwdetMode,
    step: RootStep,
    dco: [[u16; 4]; TX_BB_GAIN.len()],
    row: Row,
    total_measurements: u16,
}

/// Which use of `phy_txdc_cal_pwdet_init` runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PhyTxDcPwdetMode {
    /// Wi-Fi's.
    Wifi,
    /// Bluetooth's `(1, 0, 1)`: its path's PBUS read and force after the
    /// entry.
    Bluetooth { tx_path_value: u8 },
}

const fn tx_off(index: u8) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0),
        1 => ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0),
        2 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0),
        3 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
        _ => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0),
    }
}

const fn rx_off(index: u8) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0),
        1 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0),
        _ => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
    }
}

const fn tx_on(index: u8) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0x80),
        1 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::Second), 0),
        2 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 0),
        3 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x7c),
        4 => ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::First), 0x100),
        5 => ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::First), 0x100),
        6 => ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::Second), 0x100),
        7 => ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::Second), 0x100),
        8 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
        9 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0x0b),
        // Complete ROM phy_pbus_xpd_tx_on(15, 0) ends with selector 5.
        // This precedes SAR setup and the per-row gain selection.
        _ => ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0x1cf),
    }
}

/// The cleanup's force tests: the four default DCO values, then the five
/// TX-off commands. Each is tried, as the archive's cleanup tries them: one
/// that runs out is written to `record` and the next goes on.
///
/// # Errors
///
/// The first command whose window ran out.
#[cfg(test)]
fn cleanup_force_tests<
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    record: &mut crate::record::PhyRecord,
) -> Result<(), ForceTest> {
    let mut first = Ok(());
    for command in (0..4).map(default_dco).chain((0..5).map(tx_off)) {
        let forced = crate::analog::pbus::force(
            counter,
            registers,
            command,
            record,
            crate::record::WaitSite::TxDcPowerDetector,
        );
        if forced.is_err() && first.is_ok() {
            first = Err(command);
        }
    }
    first
}

const fn default_dco(index: u8) -> ForceTest {
    match index {
        0 => ForceTest::new(
            PbusPoint::new(Selector::DcoA, PbusPath::First),
            DEFAULT_DCO[0],
        ),
        1 => ForceTest::new(
            PbusPoint::new(Selector::DcoB, PbusPath::First),
            DEFAULT_DCO[1],
        ),
        2 => ForceTest::new(
            PbusPoint::new(Selector::DcoA, PbusPath::Second),
            DEFAULT_DCO[2],
        ),
        _ => ForceTest::new(
            PbusPoint::new(Selector::DcoB, PbusPath::Second),
            DEFAULT_DCO[3],
        ),
    }
}

/// The 10 µs before each measurement of the search.
const SEARCH_SETTLE: oer_portable_settle::SettleLimit =
    match oer_portable_settle::SettleLimit::new(oer_portable_time::Duration::from_micros(10)) {
        Some(limit) => limit,
        None => panic!("the search's settle lies within the longest a settle may wait"),
    };

/// The measurements one component can take: two prechecks of two, and
/// both directions of the scan.
#[cfg(test)]
const COMPONENT_MEASUREMENTS: u64 =
    2 * PRECHECK_LIMIT as u64 + SCAN_DIRECTION_COUNT as u64 * SCAN_POINT_LIMIT as u64;

/// The longest one measurement spins: four force tests, 10 µs and two
/// tone conversions.
#[cfg(test)]
const MEASUREMENT_BOUND: u64 = 4 * crate::analog::pbus::FORCE_TEST_BOUND.as_micros()
    + 10
    + 2 * crate::tx::sar::TONE_CONVERSION_BOUND.as_micros();

/// The longest [`tx_dc_pwdet_search`] spins: both components' every
/// measurement and the four force tests of the commit.
#[cfg(test)]
pub(crate) const TX_DC_PWDET_SEARCH_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        COMPONENT_COUNT as u64 * COMPONENT_MEASUREMENTS * MEASUREMENT_BOUND
            + 4 * crate::analog::pbus::FORCE_TEST_BOUND.as_micros(),
    );

/// The longest [`tx_dc_pwdet`] spins, its Bluetooth use the longer: the
/// entry's nineteen force tests, the tone's 1 µs and Bluetooth's two; for
/// each row its two force tests and its search; the cleanup's nine force
/// tests and the work mode's two settles.
#[cfg(test)]
pub(crate) const TX_DC_PWDET_BOUND: oer_portable_time::Duration = {
    let force = crate::analog::pbus::FORCE_TEST_BOUND.as_micros();
    oer_portable_time::Duration::from_micros(
        (5 + 3 + 11 + 2) * force
            + 1
            + TX_BB_GAIN.len() as u64 * (2 * force + TX_DC_PWDET_SEARCH_BOUND.as_micros())
            + (4 + 5) * force
            + 1
            + 2,
    )
};

/// The two places of a DCO word the search moves: its last two entries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Component {
    First,
    Second,
}

impl Component {
    const fn of(self, word: [u16; 4]) -> u16 {
        let [_, _, first, second] = word;
        match self {
            Self::First => first,
            Self::Second => second,
        }
    }

    fn set(self, word: &mut [u16; 4], value: u16) {
        let [_, _, first, second] = word;
        *(match self {
            Self::First => first,
            Self::Second => second,
        }) = value;
    }
}

/// A direction of the scan.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Direction {
    Up,
    Down,
}

/// The four DCO force tests of `word`, in the archive's order.
fn force_dco<K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    word: [u16; 4],
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<(), crate::fault::PhyFault> {
    let [a_first, b_first, a_second, b_second] = word;
    for command in [
        ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::First), a_first),
        ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::First), b_first),
        ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::Second), a_second),
        ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::Second), b_second),
    ] {
        crate::analog::pbus::force(counter, registers, command, record, site)?;
    }
    Ok(())
}

/// A component's result from its scan's `count` samples, the first
/// `boundary + 1` of them upward: each sample smoothed toward its
/// neighbour, then the middle of the codes whose samples lie within the
/// threshold of the minimum.
fn component_result(
    samples: &mut [u16; MEASUREMENT_CAPACITY],
    count: u8,
    boundary: u8,
    base: u16,
    positive_step: u8,
    negative_step: u8,
) -> u16 {
    let count = usize::from(count).min(MEASUREMENT_CAPACITY);
    let boundary = usize::from(boundary);
    let scanned = samples.get_mut(..count).unwrap_or_default();
    for index in 0..count {
        let head = index == 0 || index == boundary + 1;
        let neighbour = if head {
            scanned.get(index + 1).copied()
        } else {
            index
                .checked_sub(1)
                .and_then(|before| scanned.get(before).copied())
        };
        if let (Some(neighbour), Some(place)) = (neighbour, scanned.get_mut(index))
            && (if head {
                neighbour < *place
            } else {
                *place < neighbour
            })
        {
            *place = neighbour;
        }
    }
    let [first, ..] = *samples;
    let first_negative = samples
        .get(..count)
        .and_then(|scanned| scanned.get(boundary + 1).or(scanned.last()))
        .copied()
        .unwrap_or(first);
    let threshold = first.abs_diff(first_negative).max(20);
    let minimum = first.min(first_negative);
    let base = base as i16;
    let mut upper = base.wrapping_add(i16::from(positive_step));
    let low_bound = base.wrapping_sub(i16::from(negative_step));
    let mut lower = low_bound;
    for (index, sample) in samples.iter().take(count).enumerate() {
        if *sample <= minimum.wrapping_add(threshold) {
            let mut candidate = base
                .wrapping_add(boundary as i16)
                .wrapping_add(1)
                .wrapping_sub(i16::from(negative_step))
                .wrapping_sub(index as i16);
            if index <= boundary {
                upper = base
                    .wrapping_add(i16::from(positive_step))
                    .wrapping_add(index as i16);
                candidate = low_bound;
            }
            lower = candidate;
        }
    }
    (upper.wrapping_add(lower).wrapping_add(1) / 2) as u16
}

/// `phy_txdc_cal_pwdet_new`, whole: for each of the two components its
/// prechecks, which narrow the steps up and down, its scan up then down
/// until the samples leave the minimum's band, and its result; then the
/// four DCO force tests of the found word. A measurement forces the
/// working word, waits 10 µs and averages two tone conversions
/// ([`crate::tx::sar::convert`] by [`crate::tx::sar::ReadyPoll::Tone`]),
/// each told to `watch`.
///
/// SOURCE: pinned esp-phy-lib `phy_txdc_cal_pwdet_new`, size 948.
///
/// # Errors
///
/// [`crate::fault::PhyFault::Pbus`]: a force test ran out, the record
/// keeping its command and `site`; [`crate::fault::PhyFault::SarReady`]: a
/// conversion's poll never saw ready, the record keeping `site`.
pub(crate) fn tx_dc_pwdet_search<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    W: crate::tx::sar::Watch,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    request: PhyTxDcPwdetSearchRequest,
    watch: &mut W,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyTxDcPwdetSearchOutcome, crate::fault::PhyFault> {
    let arm = crate::tx::calibration::tone_arm(request.clear_tone_after_ready);
    let mut measurements = 0_u8;
    let mut measure = |registers: &mut _, record: &mut _, word| {
        force_dco(counter, registers, word, record, site)?;
        D::settle(counter, SEARCH_SETTLE);
        let mut sum = 0_u32;
        for _ in 0..2 {
            let value = crate::tx::sar::convert::<D, K, W>(
                counter,
                registers,
                crate::tx::sar::ReadyPoll::Tone,
                arm,
                watch,
                record,
                site,
            )?;
            sum = sum.wrapping_add(u32::from(value));
        }
        measurements = measurements.wrapping_add(1);
        Ok::<u16, crate::fault::PhyFault>((sum / 2) as u16)
    };
    let mut working = request.initial;
    for component in [Component::First, Component::Second] {
        let base = component.of(request.initial);
        let mut positive_step = 10_u8;
        let mut negative_step = 10_u8;
        for _ in 0..PRECHECK_LIMIT {
            component.set(&mut working, base.wrapping_add(u16::from(positive_step)));
            let positive = measure(registers, record, working)?;
            component.set(&mut working, base.wrapping_sub(u16::from(negative_step)));
            let negative = measure(registers, record, working)?;
            if negative.wrapping_add(15) < positive {
                positive_step = positive_step.wrapping_sub(5);
            } else if negative > positive.wrapping_add(15) {
                negative_step = negative_step.wrapping_sub(5);
            } else {
                break;
            }
        }
        let mut samples = [0_u16; MEASUREMENT_CAPACITY];
        let mut count = 0_u8;
        let mut boundary = 0_u8;
        for direction in [Direction::Up, Direction::Down] {
            let mut minimum = u16::MAX;
            let mut offset = 0_u8;
            loop {
                let delta = match direction {
                    Direction::Up => i16::from(positive_step) + i16::from(offset),
                    Direction::Down => -(i16::from(negative_step) + i16::from(offset)),
                };
                component.set(&mut working, base.wrapping_add(delta as u16));
                let sample = measure(registers, record, working)?;
                if let Some(place) = samples.get_mut(usize::from(count)) {
                    *place = sample;
                }
                count = count.saturating_add(1);
                minimum = minimum.min(sample);
                if (offset >= 6 && sample > minimum.wrapping_add(30))
                    || offset + 1 == SCAN_POINT_LIMIT
                {
                    break;
                }
                offset += 1;
            }
            if direction == Direction::Up {
                boundary = offset;
            }
        }
        component.set(
            &mut working,
            component_result(
                &mut samples,
                count,
                boundary,
                base,
                positive_step,
                negative_step,
            ),
        );
    }
    force_dco(counter, registers, working, record, site)?;
    Ok(PhyTxDcPwdetSearchOutcome {
        identity: request.identity,
        dco: working,
        measurements,
    })
}

/// The calibration's path for `phy_txdc_cal_pwdet_init`, a level run by
/// [`crate::scope::within`]: the TX clock, the power detector and PBUS's
/// debug mode its set-up, which cannot fail; the cleanup's nine force
/// tests, the tone's stop, the work mode with its pulse and the TX clock
/// off its take-down, every write of it run.
struct PwdetPath<'a, D, K: ?Sized, R> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
    delay: core::marker::PhantomData<D>,
}

impl<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
> crate::scope::Level for PwdetPath<'_, D, K, R>
{
    fn set_up(&mut self) -> Result<(), crate::fault::PhyFault> {
        use oer_chips_esp32s31_hal::radio::phy::{pbus, power_detector};
        pbus::configure_tx_clock(self.registers, PhyClockPair::Enabled);
        power_detector::configure_enabled(self.registers);
        oer_chips_family_radio_phy::pbus::configure_debug_mode(&mut pbus::port(self.registers));
        Ok(())
    }

    fn take_down(&mut self) -> Option<crate::fault::PhyFault> {
        let mut first = None;
        for command in (0..4).map(default_dco).chain((0..5).map(tx_off)) {
            if let Err(fault) = crate::analog::pbus::force(
                self.counter,
                self.registers,
                command,
                self.record,
                self.site,
            ) {
                first = first.or(Some(fault));
            }
        }
        crate::hardware::configure_phy_calibration_tone_wide(self.registers, false, 0x80, 0x78);
        crate::analog::pbus::work_mode::<D, K>(self.counter, self.registers);
        oer_chips_esp32s31_hal::radio::phy::pbus::configure_tx_clock(
            self.registers,
            PhyClockPair::Disabled,
        );
        first
    }
}

impl<D, K: ?Sized, R> PwdetPath<'_, D, K, R> {
    fn parts(&mut self) -> (&mut R, &mut crate::record::PhyRecord) {
        (self.registers, self.record)
    }
}

/// `phy_txdc_cal_pwdet_init`, whole but the restore slot's two fields,
/// which its caller prepares before and restores after: inside its path
/// ([`PwdetPath`]) the TX and RX off and on force tests around the wide
/// tone, in `mode`'s Bluetooth use its path, the SAR's mode, and for each
/// of the three rows its two force tests and its search
/// ([`tx_dc_pwdet_search`] at [`crate::record::WaitSite::TxDcPowerDetectorSearch`]).
///
/// SOURCE: pinned esp-phy-lib `phy_txdc_cal_pwdet_init`, size 562, in
/// its cleanup-enabled form.
///
/// # Errors
///
/// [`crate::fault::PhyFault::Pbus`]: a force test ran out;
/// [`crate::fault::PhyFault::SarReady`]: a search's conversion never saw
/// ready. The body's fault is the answer over the cleanup's.
pub(crate) fn tx_dc_pwdet<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    W: crate::tx::sar::Watch,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    parameters: PhyTxDcPwdetParameters,
    mode: PhyTxDcPwdetMode,
    watch: &mut W,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyTxDcPwdetOutcome, crate::fault::PhyFault> {
    use crate::analog::pbus::force;
    crate::scope::within(
        PwdetPath::<D, K, _> {
            counter,
            registers,
            record,
            site,
            delay: core::marker::PhantomData,
        },
        |path| {
            let (registers, record) = path.parts();
            for command in (0..5).map(tx_off).chain((0..3).map(rx_off)) {
                force(counter, registers, command, record, site)?;
            }
            crate::hardware::configure_phy_calibration_tone_wide(registers, true, 0x200, 0x78);
            D::settle(counter, crate::executor::wait::SETTLE_ONE_MICRO);
            for command in (0..11).map(tx_on) {
                force(counter, registers, command, record, site)?;
            }
            if let PhyTxDcPwdetMode::Bluetooth { tx_path_value } = mode {
                let value = oer_chips_esp32s31_hal::radio::phy::pbus::read_result(
                    registers,
                    crate::analog::pbus::BB_FIRST,
                );
                for command in [
                    ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), value | 2),
                    ForceTest::new(
                        PbusPoint::new(Selector::RftxA, PbusPath::Second),
                        u16::from(tx_path_value) << 3,
                    ),
                ] {
                    force(counter, registers, command, record, site)?;
                }
            }
            oer_chips_esp32s31_hal::radio::phy::power_detector::configure_txdc_sar(registers);
            let mut dco = parameters.dco;
            let mut total_measurements = 0_u16;
            let mut next = Some(Row::FIRST);
            while let Some(row) = next {
                next = row.next();
                for command in [
                    ForceTest::new(
                        PbusPoint::new(Selector::RftxB, PbusPath::First),
                        if next.is_none() { 0x1e7 } else { 0x1ef },
                    ),
                    ForceTest::new(
                        PbusPoint::new(Selector::Bb, PbusPath::Second),
                        row.at(&TX_BB_GAIN),
                    ),
                ] {
                    force(counter, registers, command, record, site)?;
                }
                let outcome = tx_dc_pwdet_search::<D, K, W>(
                    counter,
                    registers,
                    PhyTxDcPwdetSearchRequest {
                        identity: row.get(),
                        initial: row.at(&dco),
                        clear_tone_after_ready: parameters.clear_tone_after_ready,
                    },
                    watch,
                    record,
                    crate::record::WaitSite::TxDcPowerDetectorSearch,
                )?;
                *row.slot(&mut dco) = outcome.dco;
                total_measurements =
                    total_measurements.wrapping_add(u16::from(outcome.measurements));
            }
            Ok(PhyTxDcPwdetOutcome {
                dco,
                total_measurements,
            })
        },
    )
}

#[cfg(test)]
impl PhyTxDcPwdetTransition {
    #[cfg(test)]
    pub const fn new(parameters: PhyTxDcPwdetParameters) -> Self {
        Self::new_with_mode(parameters, PhyTxDcPwdetMode::Wifi)
    }

    /// Build the Bluetooth use of archive `phy_txdc_cal_pwdet_init(1, 0, 1)`.
    ///
    /// The common search remains shared, while the Bluetooth-only PBus read
    /// and TX-path force stay explicit in the action graph.
    #[cfg(test)]
    pub const fn new_bluetooth(parameters: PhyTxDcPwdetParameters, tx_path_value: u8) -> Self {
        Self::new_with_mode(parameters, PhyTxDcPwdetMode::Bluetooth { tx_path_value })
    }

    #[cfg(test)]
    const fn new_with_mode(parameters: PhyTxDcPwdetParameters, mode: PhyTxDcPwdetMode) -> Self {
        Self {
            parameters,
            mode,
            step: RootStep::Prepare,
            dco: parameters.dco,
            row: Ordinal::FIRST,
            total_measurements: 0,
        }
    }

    #[cfg(test)]
    fn cleanup(&mut self, terminal: RootTerminal) {
        self.step = RootStep::CleanupDco { index: 0, terminal };
    }

    #[cfg(test)]
    fn fail(&mut self, failure: PhyTxDcPwdetFailure) {
        self.cleanup(RootTerminal::Failed(failure));
    }

    #[cfg(test)]
    const fn outcome(&self) -> PhyTxDcPwdetOutcome {
        PhyTxDcPwdetOutcome {
            dco: self.dco,
            total_measurements: self.total_measurements,
        }
    }

    #[cfg(test)]
    pub const fn action(&self) -> PhyTxDcPwdetAction {
        match self.step {
            RootStep::Prepare => PhyTxDcPwdetAction::PrepareRegisters,
            RootStep::ClockOn => PhyTxDcPwdetAction::ConfigureTxClock {
                state: PhyClockPair::Enabled,
            },
            RootStep::PowerDetector => PhyTxDcPwdetAction::ConfigurePowerDetector,
            RootStep::Debug => PhyTxDcPwdetAction::ConfigurePbusDebugMode,
            RootStep::BluetoothReadForcedPath { .. } => {
                PhyTxDcPwdetAction::ReadPbus(crate::analog::pbus::BB_FIRST)
            }
            RootStep::BluetoothForcePath { value, .. } => PhyTxDcPwdetAction::ForcePbus(
                ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), value | 2),
            ),
            RootStep::BluetoothForceTxPath { tx_path_value } => {
                PhyTxDcPwdetAction::ForcePbus(ForceTest::new(
                    PbusPoint::new(Selector::RftxA, PbusPath::Second),
                    (tx_path_value as u16) << 3,
                ))
            }
            RootStep::TxOff { index } | RootStep::CleanupTxOff { index, .. } => {
                PhyTxDcPwdetAction::ForcePbus(tx_off(index))
            }
            RootStep::RxOff { index } => PhyTxDcPwdetAction::ForcePbus(rx_off(index)),
            RootStep::ToneOn => PhyTxDcPwdetAction::ConfigureTone {
                enabled: true,
                selector: 0x200,
                attenuation: 0x78,
            },
            RootStep::InitialDelay => PhyTxDcPwdetAction::DelayMicros {
                phase: PhyTxDcPwdetDelayPhase::InitialTone,
                micros: 1,
            },
            RootStep::TxOn { index } => PhyTxDcPwdetAction::ForcePbus(tx_on(index)),
            RootStep::Sar => PhyTxDcPwdetAction::ConfigureSarCalibration,
            RootStep::ForceTxPath => PhyTxDcPwdetAction::ForcePbus(ForceTest::new(
                PbusPoint::new(Selector::RftxB, PbusPath::First),
                if self.row.next().is_none() {
                    0x1e7
                } else {
                    0x1ef
                },
            )),
            RootStep::Gain => PhyTxDcPwdetAction::ForcePbus(ForceTest::new(
                PbusPoint::new(Selector::Bb, PbusPath::Second),
                self.row.at(&TX_BB_GAIN),
            )),
            RootStep::Search(ref transition) => PhyTxDcPwdetAction::Search(transition.action()),
            RootStep::CleanupDco { index, .. } => PhyTxDcPwdetAction::ForcePbus(default_dco(index)),
            RootStep::ToneOff(_) => PhyTxDcPwdetAction::ConfigureTone {
                enabled: false,
                selector: 0x80,
                attenuation: 0x78,
            },
            RootStep::WorkMode(_) => PhyTxDcPwdetAction::ConfigurePbusWorkMode,
            RootStep::WorkModeDelay(_) => PhyTxDcPwdetAction::DelayMicros {
                phase: PhyTxDcPwdetDelayPhase::WorkMode,
                micros: 1,
            },
            RootStep::WorkModePulse(_) => PhyTxDcPwdetAction::ConfigurePbusWorkModePulse,
            RootStep::WorkModePulseDelay(_) => {
                // SOURCE: complete rev0 ROM
                // `esp32s31_rev0_rom.elf::phy_pbus_force_mode(0)`
                // holds the second work-mode pulse for two microseconds. This
                // cleanup is reached by archive `phy_txdc_cal_pwdet_init`.
                PhyTxDcPwdetAction::DelayMicros {
                    phase: PhyTxDcPwdetDelayPhase::WorkModePulse,
                    micros: 2,
                }
            }
            RootStep::WorkModePulseClear(_) => PhyTxDcPwdetAction::ClearPbusWorkModePulse,
            RootStep::ClockOff(_) => PhyTxDcPwdetAction::ConfigureTxClock {
                state: PhyClockPair::Disabled,
            },
            RootStep::Restore(_) => PhyTxDcPwdetAction::RestoreRegisters,
            RootStep::Complete => PhyTxDcPwdetAction::Complete(self.outcome()),
            RootStep::Failed(failure) => PhyTxDcPwdetAction::Failed(failure),
        }
    }

    #[cfg(test)]
    fn pbus_completion(
        &mut self,
        completed: ForceTest,
        timed_out: bool,
    ) -> Result<(), PhyTxDcPwdetTransitionError> {
        let (expected, next) = match self.step {
            RootStep::TxOff { index } => (
                tx_off(index),
                if index == 4 {
                    RootStep::RxOff { index: 0 }
                } else {
                    RootStep::TxOff { index: index + 1 }
                },
            ),
            RootStep::RxOff { index } => (
                rx_off(index),
                if index == 2 {
                    RootStep::ToneOn
                } else {
                    RootStep::RxOff { index: index + 1 }
                },
            ),
            RootStep::TxOn { index } => (
                tx_on(index),
                if index == 10 {
                    match self.mode {
                        PhyTxDcPwdetMode::Wifi => RootStep::Sar,
                        PhyTxDcPwdetMode::Bluetooth { tx_path_value } => {
                            RootStep::BluetoothReadForcedPath { tx_path_value }
                        }
                    }
                } else {
                    RootStep::TxOn { index: index + 1 }
                },
            ),
            RootStep::BluetoothForcePath {
                value,
                tx_path_value,
            } => (
                ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), value | 2),
                RootStep::BluetoothForceTxPath { tx_path_value },
            ),
            RootStep::BluetoothForceTxPath { tx_path_value } => (
                ForceTest::new(
                    PbusPoint::new(Selector::RftxA, PbusPath::Second),
                    u16::from(tx_path_value) << 3,
                ),
                RootStep::Sar,
            ),
            RootStep::ForceTxPath => (
                ForceTest::new(
                    PbusPoint::new(Selector::RftxB, PbusPath::First),
                    if self.row.next().is_none() {
                        0x1e7
                    } else {
                        0x1ef
                    },
                ),
                RootStep::Gain,
            ),
            RootStep::Gain => (
                ForceTest::new(
                    PbusPoint::new(Selector::Bb, PbusPath::Second),
                    self.row.at(&TX_BB_GAIN),
                ),
                RootStep::Search(PhyTxDcPwdetSearchTransition::new(
                    PhyTxDcPwdetSearchRequest {
                        identity: self.row.get(),
                        initial: self.row.at(&self.dco),
                        clear_tone_after_ready: self.parameters.clear_tone_after_ready,
                    },
                )),
            ),
            RootStep::CleanupDco { index, terminal } => (
                default_dco(index),
                if index == 3 {
                    RootStep::CleanupTxOff { index: 0, terminal }
                } else {
                    RootStep::CleanupDco {
                        index: index + 1,
                        terminal,
                    }
                },
            ),
            RootStep::CleanupTxOff { index, terminal } => (
                tx_off(index),
                if index == 4 {
                    RootStep::ToneOff(terminal)
                } else {
                    RootStep::CleanupTxOff {
                        index: index + 1,
                        terminal,
                    }
                },
            ),
            _ => return Err(PhyTxDcPwdetTransitionError::WrongCompletion),
        };
        if completed != expected {
            return Err(PhyTxDcPwdetTransitionError::WrongCompletion);
        }
        if timed_out {
            match self.step {
                RootStep::CleanupDco { .. } | RootStep::CleanupTxOff { .. } => {
                    // Cleanup is best effort, but retains a previously
                    // selected terminal outcome.
                    self.step = next;
                }
                _ => self.fail(PhyTxDcPwdetFailure::PbusTimedOut(completed)),
            }
        } else {
            self.step = next;
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn advance(
        &mut self,
        completion: PhyTxDcPwdetCompletion,
    ) -> Result<(), PhyTxDcPwdetTransitionError> {
        match (&mut self.step, completion) {
            (RootStep::Prepare, PhyTxDcPwdetCompletion::RegistersPrepared) => {
                self.step = RootStep::ClockOn;
            }
            (
                RootStep::ClockOn,
                PhyTxDcPwdetCompletion::TxClockConfigured {
                    state: PhyClockPair::Enabled,
                },
            ) => self.step = RootStep::PowerDetector,
            (RootStep::PowerDetector, PhyTxDcPwdetCompletion::PowerDetectorConfigured) => {
                self.step = RootStep::Debug;
            }
            (RootStep::Debug, PhyTxDcPwdetCompletion::PbusDebugModeConfigured) => {
                self.step = RootStep::TxOff { index: 0 };
            }
            (
                RootStep::ToneOn,
                PhyTxDcPwdetCompletion::ToneConfigured {
                    enabled: true,
                    selector: 0x200,
                    attenuation: 0x78,
                },
            ) => self.step = RootStep::InitialDelay,
            (
                RootStep::InitialDelay,
                PhyTxDcPwdetCompletion::DelayElapsed {
                    phase: PhyTxDcPwdetDelayPhase::InitialTone,
                    micros: 1,
                },
            ) => self.step = RootStep::TxOn { index: 0 },
            (RootStep::Sar, PhyTxDcPwdetCompletion::SarCalibrationConfigured) => {
                self.step = RootStep::ForceTxPath;
            }
            (
                RootStep::BluetoothReadForcedPath { tx_path_value },
                PhyTxDcPwdetCompletion::PbusRead {
                    point: crate::analog::pbus::BB_FIRST,
                    value,
                },
            ) => {
                self.step = RootStep::BluetoothForcePath {
                    value,
                    tx_path_value: *tx_path_value,
                }
            }
            (RootStep::Search(transition), PhyTxDcPwdetCompletion::Search(completion)) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxDcPwdetTransitionError::WrongCompletion)?;
                if let Some(failure) = transition.failure() {
                    self.fail(PhyTxDcPwdetFailure::Search(failure));
                } else if let PhyTxDcPwdetSearchAction::Complete(outcome) = transition.action() {
                    *self.row.slot(&mut self.dco) = outcome.dco;
                    self.total_measurements = self
                        .total_measurements
                        .wrapping_add(u16::from(outcome.measurements));
                    match self.row.next() {
                        None => self.cleanup(RootTerminal::Complete),
                        Some(row) => {
                            self.row = row;
                            self.step = RootStep::ForceTxPath;
                        }
                    }
                } else {
                    // Neither failed nor complete: the row stays where it is.
                }
            }
            (
                RootStep::ToneOff(terminal),
                PhyTxDcPwdetCompletion::ToneConfigured {
                    enabled: false,
                    selector: 0x80,
                    attenuation: 0x78,
                },
            ) => self.step = RootStep::WorkMode(*terminal),
            (
                RootStep::WorkMode(terminal),
                PhyTxDcPwdetCompletion::PbusWorkModeConfigured {
                    settle_required: false,
                },
            ) => self.step = RootStep::ClockOff(*terminal),
            (
                RootStep::WorkMode(terminal),
                PhyTxDcPwdetCompletion::PbusWorkModeConfigured {
                    settle_required: true,
                },
            ) => self.step = RootStep::WorkModeDelay(*terminal),
            (
                RootStep::WorkModeDelay(terminal),
                PhyTxDcPwdetCompletion::DelayElapsed {
                    phase: PhyTxDcPwdetDelayPhase::WorkMode,
                    micros: 1,
                },
            ) => self.step = RootStep::WorkModePulse(*terminal),
            (
                RootStep::WorkModePulse(terminal),
                PhyTxDcPwdetCompletion::PbusWorkModePulseConfigured,
            ) => self.step = RootStep::WorkModePulseDelay(*terminal),
            (
                RootStep::WorkModePulseDelay(terminal),
                PhyTxDcPwdetCompletion::DelayElapsed {
                    phase: PhyTxDcPwdetDelayPhase::WorkModePulse,
                    micros: 2,
                },
            ) => self.step = RootStep::WorkModePulseClear(*terminal),
            (
                RootStep::WorkModePulseClear(terminal),
                PhyTxDcPwdetCompletion::PbusWorkModePulseCleared,
            ) => self.step = RootStep::ClockOff(*terminal),
            (
                RootStep::ClockOff(terminal),
                PhyTxDcPwdetCompletion::TxClockConfigured {
                    state: PhyClockPair::Disabled,
                },
            ) => self.step = RootStep::Restore(*terminal),
            (RootStep::Restore(terminal), PhyTxDcPwdetCompletion::RegistersRestored) => {
                self.step = match *terminal {
                    RootTerminal::Complete => RootStep::Complete,
                    RootTerminal::Failed(failure) => RootStep::Failed(failure),
                };
            }
            (
                RootStep::TxOff { .. }
                | RootStep::RxOff { .. }
                | RootStep::TxOn { .. }
                | RootStep::BluetoothForcePath { .. }
                | RootStep::BluetoothForceTxPath { .. }
                | RootStep::ForceTxPath
                | RootStep::Gain
                | RootStep::CleanupDco { .. }
                | RootStep::CleanupTxOff { .. },
                PhyTxDcPwdetCompletion::PbusCompleted(transaction),
            ) => return self.pbus_completion(transaction, false),
            (
                RootStep::TxOff { .. }
                | RootStep::RxOff { .. }
                | RootStep::TxOn { .. }
                | RootStep::BluetoothForcePath { .. }
                | RootStep::BluetoothForceTxPath { .. }
                | RootStep::ForceTxPath
                | RootStep::Gain
                | RootStep::CleanupDco { .. }
                | RootStep::CleanupTxOff { .. },
                PhyTxDcPwdetCompletion::PbusTimedOut(transaction),
            ) => return self.pbus_completion(transaction, true),
            (RootStep::Complete | RootStep::Failed(_), _) => {
                return Err(PhyTxDcPwdetTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyTxDcPwdetTransitionError::WrongCompletion),
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcPwdetBindingError {
    NotDirectMmio,
}

/// A TX-DC hardware binding invariant was violated by target execution.
///
/// This is not a model completion: the calibration ends with this error
/// instead of advancing or attempting ordinary cleanup, and the take-down
/// writes back what the restore slot owed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcPwdetHardwareInvariant {
    /// A second calibration reached prepare before the first restored state.
    RestoreAlreadyPending,
    /// Cleanup reached restore without a successful prepare operation.
    RestoreNotPending,
}

/// The actions this binding admits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum PhyTxDcPwdetMmioAction {
    PrepareRegisters,
    ConfigureTxClock {
        state: PhyClockPair,
    },
    ConfigurePowerDetector,
    ConfigurePbusDebugMode,
    ReadPbus(crate::analog::pbus::PbusPoint),
    ConfigureTone {
        enabled: bool,
        selector: u16,
        attenuation: u8,
    },
    ConfigureSarCalibration,
    ConfigurePbusWorkMode,
    ConfigurePbusWorkModePulse,
    ClearPbusWorkModePulse,
    RestoreRegisters,
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxDcPwdetMmioBinding {
    action: PhyTxDcPwdetMmioAction,
}

#[cfg(test)]
impl PhyTxDcPwdetMmioBinding {
    #[cfg(test)]
    pub fn new(action: PhyTxDcPwdetAction) -> Result<Self, PhyTxDcPwdetBindingError> {
        let action = match action {
            PhyTxDcPwdetAction::PrepareRegisters => PhyTxDcPwdetMmioAction::PrepareRegisters,
            PhyTxDcPwdetAction::ConfigureTxClock { state } => {
                PhyTxDcPwdetMmioAction::ConfigureTxClock { state }
            }
            PhyTxDcPwdetAction::ConfigurePowerDetector => {
                PhyTxDcPwdetMmioAction::ConfigurePowerDetector
            }
            PhyTxDcPwdetAction::ConfigurePbusDebugMode => {
                PhyTxDcPwdetMmioAction::ConfigurePbusDebugMode
            }
            PhyTxDcPwdetAction::ReadPbus(point) => PhyTxDcPwdetMmioAction::ReadPbus(point),
            PhyTxDcPwdetAction::ConfigureTone {
                enabled,
                selector,
                attenuation,
            } => PhyTxDcPwdetMmioAction::ConfigureTone {
                enabled,
                selector,
                attenuation,
            },
            PhyTxDcPwdetAction::ConfigureSarCalibration => {
                PhyTxDcPwdetMmioAction::ConfigureSarCalibration
            }
            PhyTxDcPwdetAction::ConfigurePbusWorkMode => {
                PhyTxDcPwdetMmioAction::ConfigurePbusWorkMode
            }
            PhyTxDcPwdetAction::ConfigurePbusWorkModePulse => {
                PhyTxDcPwdetMmioAction::ConfigurePbusWorkModePulse
            }
            PhyTxDcPwdetAction::ClearPbusWorkModePulse => {
                PhyTxDcPwdetMmioAction::ClearPbusWorkModePulse
            }
            PhyTxDcPwdetAction::RestoreRegisters => PhyTxDcPwdetMmioAction::RestoreRegisters,
            _ => return Err(PhyTxDcPwdetBindingError::NotDirectMmio),
        };
        Ok(Self { action })
    }

    #[cfg(test)]
    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    ) -> Result<PhyTxDcPwdetCompletion, PhyTxDcPwdetHardwareInvariant> {
        match self.action {
            PhyTxDcPwdetMmioAction::PrepareRegisters => {
                oer_chips_esp32s31_hal::radio::phy::power_detector::prepare_txdc_calibration(
                    registers,
                )
                .map_err(|_| PhyTxDcPwdetHardwareInvariant::RestoreAlreadyPending)?;
                Ok(PhyTxDcPwdetCompletion::RegistersPrepared)
            }
            PhyTxDcPwdetMmioAction::ConfigureTxClock { state } => {
                oer_chips_esp32s31_hal::radio::phy::pbus::configure_tx_clock(registers, state);
                Ok(PhyTxDcPwdetCompletion::TxClockConfigured { state })
            }
            PhyTxDcPwdetMmioAction::ConfigurePowerDetector => {
                oer_chips_esp32s31_hal::radio::phy::power_detector::configure_enabled(registers);
                Ok(PhyTxDcPwdetCompletion::PowerDetectorConfigured)
            }
            PhyTxDcPwdetMmioAction::ConfigurePbusDebugMode => {
                oer_chips_family_radio_phy::pbus::configure_debug_mode(
                    &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(registers),
                );
                Ok(PhyTxDcPwdetCompletion::PbusDebugModeConfigured)
            }
            PhyTxDcPwdetMmioAction::ReadPbus(point) => {
                let value = oer_chips_esp32s31_hal::radio::phy::pbus::read_result(registers, point);
                Ok(PhyTxDcPwdetCompletion::PbusRead { point, value })
            }
            PhyTxDcPwdetMmioAction::ConfigureTone {
                enabled,
                selector,
                attenuation,
            } => {
                crate::hardware::configure_phy_calibration_tone_wide(
                    registers,
                    enabled,
                    selector,
                    attenuation,
                );
                Ok(PhyTxDcPwdetCompletion::ToneConfigured {
                    enabled,
                    selector,
                    attenuation,
                })
            }
            PhyTxDcPwdetMmioAction::ConfigureSarCalibration => {
                oer_chips_esp32s31_hal::radio::phy::power_detector::configure_txdc_sar(registers);
                Ok(PhyTxDcPwdetCompletion::SarCalibrationConfigured)
            }
            PhyTxDcPwdetMmioAction::ConfigurePbusWorkMode => {
                Ok(PhyTxDcPwdetCompletion::PbusWorkModeConfigured {
                    settle_required: oer_chips_family_radio_phy::pbus::configure_work_mode(
                        &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(registers),
                    ),
                })
            }
            PhyTxDcPwdetMmioAction::ConfigurePbusWorkModePulse => {
                oer_chips_esp32s31_hal::radio::phy::agc::configure_pbus_work_mode_pulse(registers);
                Ok(PhyTxDcPwdetCompletion::PbusWorkModePulseConfigured)
            }
            PhyTxDcPwdetMmioAction::ClearPbusWorkModePulse => {
                oer_chips_esp32s31_hal::radio::phy::agc::clear_pbus_work_mode_pulse(registers);
                Ok(PhyTxDcPwdetCompletion::PbusWorkModePulseCleared)
            }
            PhyTxDcPwdetMmioAction::RestoreRegisters => {
                oer_chips_esp32s31_hal::radio::phy::power_detector::restore_txdc_calibration(
                    registers,
                )
                .map_err(|_| PhyTxDcPwdetHardwareInvariant::RestoreNotPending)?;
                Ok(PhyTxDcPwdetCompletion::RegistersRestored)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcPwdetExternalBindingError {
    UnsupportedAction,
}

/// The force test of one action: its command, and the parent's two
/// inputs, done or its wait run out.
#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxDcPwdetSearchPbusBinding {
    transaction: ForceTest,
}

#[cfg(test)]
impl PhyTxDcPwdetSearchPbusBinding {
    #[cfg(test)]
    pub fn new(action: PhyTxDcPwdetSearchAction) -> Result<Self, PhyTxDcPwdetExternalBindingError> {
        let PhyTxDcPwdetSearchAction::ForcePbus(transaction) = action else {
            return Err(PhyTxDcPwdetExternalBindingError::UnsupportedAction);
        };
        Ok(Self { transaction })
    }
}

#[cfg(test)]
impl crate::analog::pbus::ParentForceTest for PhyTxDcPwdetSearchPbusBinding {
    type Completion = PhyTxDcPwdetSearchCompletion;

    fn command(&self) -> crate::analog::pbus::ForceTest {
        self.transaction
    }

    fn completed(self) -> PhyTxDcPwdetSearchCompletion {
        PhyTxDcPwdetSearchCompletion::PbusCompleted(self.transaction)
    }

    fn timed_out(self) -> PhyTxDcPwdetSearchCompletion {
        PhyTxDcPwdetSearchCompletion::PbusTimedOut(self.transaction)
    }
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxDcPwdetSearchTimerBinding {
    identity: u8,
    component: u8,
    measurement: u8,
    micros: u32,
}

#[cfg(test)]
impl PhyTxDcPwdetSearchTimerBinding {
    #[cfg(test)]
    pub fn new(action: PhyTxDcPwdetSearchAction) -> Result<Self, PhyTxDcPwdetExternalBindingError> {
        match action {
            PhyTxDcPwdetSearchAction::DelayMicros {
                identity,
                component,
                measurement,
                micros,
            } => Ok(Self {
                identity,
                component,
                measurement,
                micros,
            }),
            _ => Err(PhyTxDcPwdetExternalBindingError::UnsupportedAction),
        }
    }

    #[cfg(test)]
    pub const fn micros(&self) -> u32 {
        self.micros
    }

    #[cfg(test)]
    pub const fn into_completion(self) -> PhyTxDcPwdetSearchCompletion {
        PhyTxDcPwdetSearchCompletion::DelayElapsed {
            identity: self.identity,
            component: self.component,
            measurement: self.measurement,
            micros: self.micros,
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcPwdetSearchExternalBinding {
    Pbus(PhyTxDcPwdetSearchPbusBinding),
    Timer(PhyTxDcPwdetSearchTimerBinding),
    ToneSar(crate::tx::calibration::PhyToneSarExternalBinding),
}

#[cfg(test)]
impl PhyTxDcPwdetSearchExternalBinding {
    #[cfg(test)]
    pub fn lower(
        action: PhyTxDcPwdetSearchAction,
    ) -> Result<Self, PhyTxDcPwdetExternalBindingError> {
        match action {
            PhyTxDcPwdetSearchAction::ForcePbus(_) => {
                PhyTxDcPwdetSearchPbusBinding::new(action).map(Self::Pbus)
            }
            PhyTxDcPwdetSearchAction::DelayMicros { .. } => {
                PhyTxDcPwdetSearchTimerBinding::new(action).map(Self::Timer)
            }
            PhyTxDcPwdetSearchAction::ToneSar(action) => {
                crate::tx::calibration::PhyToneSarExternalBinding::lower(action)
                    .map(Self::ToneSar)
                    .map_err(|_| PhyTxDcPwdetExternalBindingError::UnsupportedAction)
            }
            PhyTxDcPwdetSearchAction::Complete(_) | PhyTxDcPwdetSearchAction::Failed(_) => {
                Err(PhyTxDcPwdetExternalBindingError::UnsupportedAction)
            }
        }
    }
}

/// The force test of one action: its command, and the parent's two
/// inputs, done or its wait run out.
#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxDcPwdetPbusBinding {
    transaction: ForceTest,
}

#[cfg(test)]
impl PhyTxDcPwdetPbusBinding {
    #[cfg(test)]
    pub fn new(action: PhyTxDcPwdetAction) -> Result<Self, PhyTxDcPwdetExternalBindingError> {
        let PhyTxDcPwdetAction::ForcePbus(transaction) = action else {
            return Err(PhyTxDcPwdetExternalBindingError::UnsupportedAction);
        };
        Ok(Self { transaction })
    }
}

#[cfg(test)]
impl crate::analog::pbus::ParentForceTest for PhyTxDcPwdetPbusBinding {
    type Completion = PhyTxDcPwdetCompletion;

    fn command(&self) -> crate::analog::pbus::ForceTest {
        self.transaction
    }

    fn completed(self) -> PhyTxDcPwdetCompletion {
        PhyTxDcPwdetCompletion::PbusCompleted(self.transaction)
    }

    fn timed_out(self) -> PhyTxDcPwdetCompletion {
        PhyTxDcPwdetCompletion::PbusTimedOut(self.transaction)
    }
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxDcPwdetTimerBinding {
    phase: PhyTxDcPwdetDelayPhase,
    micros: u32,
}

#[cfg(test)]
impl PhyTxDcPwdetTimerBinding {
    #[cfg(test)]
    pub fn new(action: PhyTxDcPwdetAction) -> Result<Self, PhyTxDcPwdetExternalBindingError> {
        match action {
            PhyTxDcPwdetAction::DelayMicros { phase, micros } => Ok(Self { phase, micros }),
            _ => Err(PhyTxDcPwdetExternalBindingError::UnsupportedAction),
        }
    }

    #[cfg(test)]
    pub const fn micros(&self) -> u32 {
        self.micros
    }

    #[cfg(test)]
    pub const fn into_completion(self) -> PhyTxDcPwdetCompletion {
        PhyTxDcPwdetCompletion::DelayElapsed {
            phase: self.phase,
            micros: self.micros,
        }
    }
}

/// Exhaustive lowering of every non-terminal `phy_txdc_cal_pwdet_init` action.
#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcPwdetExternalBinding {
    Mmio(PhyTxDcPwdetMmioBinding),
    Pbus(PhyTxDcPwdetPbusBinding),
    Timer(PhyTxDcPwdetTimerBinding),
    Search(PhyTxDcPwdetSearchExternalBinding),
}

#[cfg(test)]
impl PhyTxDcPwdetExternalBinding {
    #[cfg(test)]
    pub fn lower(action: PhyTxDcPwdetAction) -> Result<Self, PhyTxDcPwdetExternalBindingError> {
        if let Ok(binding) = PhyTxDcPwdetMmioBinding::new(action) {
            return Ok(Self::Mmio(binding));
        }
        if let Ok(binding) = PhyTxDcPwdetPbusBinding::new(action) {
            return Ok(Self::Pbus(binding));
        }
        if let Ok(binding) = PhyTxDcPwdetTimerBinding::new(action) {
            return Ok(Self::Timer(binding));
        }
        if let PhyTxDcPwdetAction::Search(action) = action {
            return PhyTxDcPwdetSearchExternalBinding::lower(action).map(Self::Search);
        }
        Err(PhyTxDcPwdetExternalBindingError::UnsupportedAction)
    }
}

#[cfg(test)]
mod tests;
