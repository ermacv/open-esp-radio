//! Rust-owned ESP32-S31 TX-DC calibration.
//!
//! The mandatory Wi-Fi root is `libphy.a[phy_tx_cal.o]::phy_txdc_cal_init`,
//! size 272 bytes. Its current `phy_bb_init` call is fixed to
//! `(&phy_param[0xa8], 15, 0, 0)`. The only algorithmic child outside the
//! archive is rev0 ROM `phy_txdc_cal` at `0x2f82_abbe`, size 476 bytes.
//!
//! Rust owns all five four-halfword results. PBus transactions, two
//! microsecond timer edges, comparator reads and restoration are explicit
//! actions. No completion interrupt for the PAC measurement-ready bit is
//! evidenced, so the readiness poll is retained as one owned sample per
//! issued binding under an outer finite async deadline.

use crate::analog::pbus::ForceTest;
use crate::analog::pbus::{PbusPath, PbusPoint, Selector};
use oer_chips_esp32s31_hal::types::PhyClockPair;

pub const PHY_TX_DC_GAIN_COUNT: u8 = 5;
pub const PHY_TX_DC_ITERATION_COUNT: u8 = 12;
const ENTER_PBUS_COUNT: u8 = 11;
const EXIT_PBUS_COUNT: u8 = 7;
const INITIAL_DCO: u16 = 0x100;
const MAX_DCO: u16 = 0x1ff;
const TONE_SELECTOR: u16 = 600;
const TONE_STEP: u8 = 120;
const TX_GAINS: [u16; PHY_TX_DC_GAIN_COUNT as usize] = [0, 128, 256, 32, 160];

type GainPosition = crate::ordinal::Ordinal<{ PHY_TX_DC_GAIN_COUNT as usize }>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxDcParameters {
    pub pbus_rx_path_value: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxDcOutcome {
    pub dco: [[u16; 4]; PHY_TX_DC_GAIN_COUNT as usize],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcFailure {
    PbusTimedOut(ForceTest),
    ReadyDeadlineElapsed { gain_index: u8, iteration: u8 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcDelayPhase {
    ComparatorSettle { gain_index: u8, iteration: u8 },
    ToneStop,
    PbusWorkMode,
    PbusWorkModePulse,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcAction {
    ConfigurePbusDebugMode,
    ReadPbus(crate::analog::pbus::PbusPoint),
    ForcePbus(ForceTest),
    ConfigureTxClock,
    ConfigureTone {
        enabled: bool,
        selector: u16,
        step: u8,
    },
    DelayMicros {
        phase: PhyTxDcDelayPhase,
        micros: u32,
    },
    TriggerMeasurement {
        gain_index: u8,
        iteration: u8,
    },
    PollReady {
        gain_index: u8,
        iteration: u8,
    },
    ReadComparators {
        gain_index: u8,
        iteration: u8,
    },
    ClearMeasurement,
    ConfigurePbusWorkMode,
    ConfigurePbusWorkModePulse,
    ClearPbusWorkModePulse,
    Complete(PhyTxDcOutcome),
    Failed(PhyTxDcFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcCompletion {
    PbusDebugModeConfigured,
    PbusRead {
        point: crate::analog::pbus::PbusPoint,
        value: u16,
    },
    PbusCompleted(ForceTest),
    PbusTimedOut(ForceTest),
    TxClockConfigured,
    ToneConfigured {
        enabled: bool,
        selector: u16,
        step: u8,
    },
    DelayElapsed {
        phase: PhyTxDcDelayPhase,
        micros: u32,
    },
    MeasurementTriggered {
        gain_index: u8,
        iteration: u8,
    },
    /// The comparators became ready after `not_ready_samples` reads that
    /// were not.
    ReadyObserved {
        gain_index: u8,
        iteration: u8,
        not_ready_samples: u16,
    },
    /// The reads within the settle limit were not ready.
    ReadyDeadlineElapsed {
        gain_index: u8,
        iteration: u8,
    },
    ComparatorsRead {
        gain_index: u8,
        iteration: u8,
        comparator_high: [bool; 2],
    },
    MeasurementCleared,
    PbusWorkModeConfigured {
        settle_required: bool,
    },
    PbusWorkModePulseConfigured,
    PbusWorkModePulseCleared,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum Terminal {
    Complete(PhyTxDcOutcome),
    Failed(PhyTxDcFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Search {
    gain_index: GainPosition,
    iteration: u8,
    i: u16,
    q: u16,
    step: u16,
    i_sum: u16,
    q_sum: u16,
}

impl Search {
    const fn new(gain_index: GainPosition) -> Self {
        Self {
            gain_index,
            iteration: 0,
            i: INITIAL_DCO,
            q: INITIAL_DCO,
            step: 124,
            i_sum: 0,
            q_sum: 0,
        }
    }

    fn apply_comparators(&mut self, comparator_high: [bool; 2]) {
        self.i = adjusted_dco(self.i, self.step, comparator_high[0]);
        self.q = adjusted_dco(self.q, self.step, comparator_high[1]);
        self.step = if self.step == 2 {
            1
        } else {
            (self.step >> 1) + 1
        };
        if self.iteration > 7 {
            self.i_sum = self.i_sum.wrapping_add(self.i);
            self.q_sum = self.q_sum.wrapping_add(self.q);
        }
        self.iteration += 1;
    }

    const fn average(self) -> [u16; 2] {
        [
            self.i_sum.wrapping_add(2) >> 2,
            self.q_sum.wrapping_add(2) >> 2,
        ]
    }
}

/// The PBus force selecting the Bluetooth transmit path.
const fn bluetooth_tx_path_transaction(tx_path_value: u8) -> ForceTest {
    ForceTest::new(
        PbusPoint::new(Selector::RftxA, PbusPath::Second),
        (tx_path_value as u16) << 3,
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum Step {
    ConfigurePbusDebugMode,
    EnterPbus { index: u8 },
    ReadBluetoothGainControl { tx_path_value: u8 },
    ForceBluetoothGainControl { value: u16, tx_path_value: u8 },
    ConfigureBluetoothTxPath { tx_path_value: u8 },
    SelectGain { gain_index: GainPosition },
    InitializeDco { gain_index: GainPosition, index: u8 },
    ConfigureTxClock { gain_index: GainPosition },
    ConfigureTone { search: Search, enabled: bool },
    ForceSearchQ(Search),
    ForceSearchI(Search),
    SearchDelay(Search),
    TriggerMeasurement(Search),
    PollReady(Search),
    ReadComparators(Search),
    ForceFinalQ { search: Search, average: [u16; 2] },
    ForceFinalI { search: Search, average: [u16; 2] },
    ClearMeasurement { gain_index: GainPosition },
    DisableTone { gain_index: GainPosition },
    ToneStopDelay { gain_index: GainPosition },
    CleanupTone(Terminal),
    CleanupToneDelay(Terminal),
    ExitPbus { index: u8, terminal: Terminal },
    ConfigurePbusWorkMode(Terminal),
    PbusSettleDelay(Terminal),
    ConfigurePbusWorkModePulse(Terminal),
    PbusPulseDelay(Terminal),
    ClearPbusWorkModePulse(Terminal),
    Complete(PhyTxDcOutcome),
    Failed(PhyTxDcFailure),
}

/// Which graph of `phy_txdc_cal` runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PhyTxDcMode {
    /// `phy_txdc_cal_init`'s: five gains.
    Wifi,
    /// `phy_bt_txdc_cal_new`'s: three gains, after the Bluetooth path's
    /// PBUS preparation.
    Bluetooth { tx_path_value: u8 },
}

impl PhyTxDcMode {
    const fn gain_count(self) -> u8 {
        match self {
            Self::Wifi => PHY_TX_DC_GAIN_COUNT,
            Self::Bluetooth { .. } => 3,
        }
    }

    const fn selected_gain(self, gain_index: u8) -> u16 {
        match self {
            Self::Wifi => tx_bb_gain(gain_index),
            Self::Bluetooth { .. } => {
                crate::calibration::bluetooth::bluetooth_gain_index_to_baseband(gain_index as u32)
                    as u16
            }
        }
    }
}

pub const fn tx_bb_gain(index: u8) -> u16 {
    if index < PHY_TX_DC_GAIN_COUNT {
        TX_GAINS[index as usize]
    } else {
        128
    }
}

pub const fn adjusted_dco(current: u16, step: u16, subtract: bool) -> u16 {
    if subtract {
        current.saturating_sub(step)
    } else {
        let value = current.saturating_add(step);
        if value > MAX_DCO { MAX_DCO } else { value }
    }
}

const fn enter_pbus_transaction(index: u8) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0x080),
        1 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::Second), 0),
        2 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 0),
        3 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x07c),
        4 => ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::First), 0x100),
        5 => ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::First), 0x100),
        6 => ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::Second), 0x100),
        7 => ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::Second), 0x100),
        8 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
        9 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0x00b),
        _ => ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0x1cf),
    }
}

const fn exit_pbus_transaction(index: u8, parameters: PhyTxDcParameters) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0),
        1 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 1),
        2 => ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0),
        3 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0x040),
        4 => ForceTest::new(
            PbusPoint::new(Selector::Rfrx, PbusPath::Second),
            parameters.pbus_rx_path_value as u16,
        ),
        5 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x189),
        _ => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
    }
}

#[cfg(test)]
const fn terminal_step(terminal: Terminal) -> Step {
    match terminal {
        Terminal::Complete(outcome) => Step::Complete(outcome),
        Terminal::Failed(failure) => Step::Failed(failure),
    }
}

#[cfg(test)]
const fn preserve_failure(terminal: Terminal, transaction: ForceTest) -> Terminal {
    match terminal {
        Terminal::Complete(_) => Terminal::Failed(PhyTxDcFailure::PbusTimedOut(transaction)),
        failure @ Terminal::Failed(_) => failure,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxDcTransition {
    parameters: PhyTxDcParameters,
    mode: PhyTxDcMode,
    dco: [[u16; 4]; PHY_TX_DC_GAIN_COUNT as usize],
    step: Step,
}

#[cfg(test)]
impl PhyTxDcTransition {
    #[cfg(test)]
    pub const fn new(parameters: PhyTxDcParameters) -> Self {
        Self {
            parameters,
            mode: PhyTxDcMode::Wifi,
            dco: [[INITIAL_DCO; 4]; PHY_TX_DC_GAIN_COUNT as usize],
            step: Step::ConfigurePbusDebugMode,
        }
    }

    /// Construct the complete archive `phy_bt_txdc_cal_new` graph.
    ///
    /// It reuses the same ROM `phy_txdc_cal` search for the three canonical
    /// Bluetooth baseband gains while retaining the BT-only PBus preparation.
    #[cfg(test)]
    pub const fn new_bluetooth(parameters: PhyTxDcParameters, tx_path_value: u8) -> Self {
        Self {
            parameters,
            mode: PhyTxDcMode::Bluetooth { tx_path_value },
            dco: [[INITIAL_DCO; 4]; PHY_TX_DC_GAIN_COUNT as usize],
            step: Step::ConfigurePbusDebugMode,
        }
    }

    #[cfg(test)]
    const fn gain_count(self) -> u8 {
        self.mode.gain_count()
    }
    #[cfg(test)]
    const fn selected_gain(self, gain_index: u8) -> u16 {
        self.mode.selected_gain(gain_index)
    }
    #[cfg(test)]
    pub const fn action(self) -> PhyTxDcAction {
        match self.step {
            Step::ConfigurePbusDebugMode => PhyTxDcAction::ConfigurePbusDebugMode,
            Step::EnterPbus { index } => PhyTxDcAction::ForcePbus(enter_pbus_transaction(index)),
            Step::ReadBluetoothGainControl { .. } => {
                PhyTxDcAction::ReadPbus(crate::analog::pbus::BB_FIRST)
            }
            Step::ForceBluetoothGainControl { value, .. } => PhyTxDcAction::ForcePbus(
                ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), value | 2),
            ),
            Step::ConfigureBluetoothTxPath { tx_path_value } => {
                PhyTxDcAction::ForcePbus(bluetooth_tx_path_transaction(tx_path_value))
            }
            Step::SelectGain { gain_index } => PhyTxDcAction::ForcePbus(ForceTest::new(
                PbusPoint::new(Selector::Bb, PbusPath::Second),
                self.selected_gain(gain_index.get()),
            )),
            Step::InitializeDco { index, .. } => PhyTxDcAction::ForcePbus(if index == 0 {
                ForceTest::new(
                    PbusPoint::new(Selector::DcoA, PbusPath::Second),
                    INITIAL_DCO,
                )
            } else {
                ForceTest::new(
                    PbusPoint::new(Selector::DcoB, PbusPath::Second),
                    INITIAL_DCO,
                )
            }),
            Step::ConfigureTxClock { .. } => PhyTxDcAction::ConfigureTxClock,
            Step::ConfigureTone { enabled, .. } => PhyTxDcAction::ConfigureTone {
                enabled,
                selector: TONE_SELECTOR,
                step: TONE_STEP,
            },
            Step::ForceSearchQ(search) => PhyTxDcAction::ForcePbus(ForceTest::new(
                PbusPoint::new(Selector::DcoB, PbusPath::First),
                search.q,
            )),
            Step::ForceSearchI(search) => PhyTxDcAction::ForcePbus(ForceTest::new(
                PbusPoint::new(Selector::DcoA, PbusPath::First),
                search.i,
            )),
            Step::SearchDelay(search) => PhyTxDcAction::DelayMicros {
                phase: PhyTxDcDelayPhase::ComparatorSettle {
                    gain_index: search.gain_index.get(),
                    iteration: search.iteration,
                },
                micros: 2,
            },
            Step::TriggerMeasurement(search) => PhyTxDcAction::TriggerMeasurement {
                gain_index: search.gain_index.get(),
                iteration: search.iteration,
            },
            Step::PollReady(search) => PhyTxDcAction::PollReady {
                gain_index: search.gain_index.get(),
                iteration: search.iteration,
            },
            Step::ReadComparators(search) => PhyTxDcAction::ReadComparators {
                gain_index: search.gain_index.get(),
                iteration: search.iteration,
            },
            Step::ForceFinalQ { average, .. } => PhyTxDcAction::ForcePbus(ForceTest::new(
                PbusPoint::new(Selector::DcoB, PbusPath::First),
                average[1],
            )),
            Step::ForceFinalI { average, .. } => PhyTxDcAction::ForcePbus(ForceTest::new(
                PbusPoint::new(Selector::DcoA, PbusPath::First),
                average[0],
            )),
            Step::ClearMeasurement { .. } => PhyTxDcAction::ClearMeasurement,
            Step::DisableTone { .. } | Step::CleanupTone(_) => PhyTxDcAction::ConfigureTone {
                enabled: false,
                selector: TONE_SELECTOR,
                step: TONE_STEP,
            },
            Step::ToneStopDelay { .. } | Step::CleanupToneDelay(_) => PhyTxDcAction::DelayMicros {
                phase: PhyTxDcDelayPhase::ToneStop,
                micros: 5,
            },
            Step::ExitPbus { index, .. } => {
                PhyTxDcAction::ForcePbus(exit_pbus_transaction(index, self.parameters))
            }
            Step::ConfigurePbusWorkMode(_) => PhyTxDcAction::ConfigurePbusWorkMode,
            Step::PbusSettleDelay(_) => PhyTxDcAction::DelayMicros {
                phase: PhyTxDcDelayPhase::PbusWorkMode,
                micros: 1,
            },
            Step::ConfigurePbusWorkModePulse(_) => PhyTxDcAction::ConfigurePbusWorkModePulse,
            Step::PbusPulseDelay(_) => PhyTxDcAction::DelayMicros {
                phase: PhyTxDcDelayPhase::PbusWorkModePulse,
                micros: 2,
            },
            Step::ClearPbusWorkModePulse(_) => PhyTxDcAction::ClearPbusWorkModePulse,
            Step::Complete(outcome) => PhyTxDcAction::Complete(outcome),
            Step::Failed(failure) => PhyTxDcAction::Failed(failure),
        }
    }

    #[cfg(test)]
    pub fn advance(&mut self, completion: PhyTxDcCompletion) -> Result<(), PhyTxDcTransitionError> {
        self.step = match (self.step, completion) {
            (Step::ConfigurePbusDebugMode, PhyTxDcCompletion::PbusDebugModeConfigured) => {
                Step::EnterPbus { index: 0 }
            }
            (Step::EnterPbus { index }, PhyTxDcCompletion::PbusCompleted(transaction))
                if transaction == enter_pbus_transaction(index) =>
            {
                if index + 1 == ENTER_PBUS_COUNT {
                    match self.mode {
                        PhyTxDcMode::Wifi => Step::SelectGain {
                            gain_index: GainPosition::FIRST,
                        },
                        PhyTxDcMode::Bluetooth { tx_path_value } => {
                            Step::ReadBluetoothGainControl { tx_path_value }
                        }
                    }
                } else {
                    Step::EnterPbus { index: index + 1 }
                }
            }
            (Step::EnterPbus { index }, PhyTxDcCompletion::PbusTimedOut(transaction))
                if transaction == enter_pbus_transaction(index) =>
            {
                Step::ConfigurePbusWorkMode(Terminal::Failed(PhyTxDcFailure::PbusTimedOut(
                    transaction,
                )))
            }
            (
                Step::ReadBluetoothGainControl { tx_path_value },
                PhyTxDcCompletion::PbusRead {
                    point: crate::analog::pbus::BB_FIRST,
                    value,
                },
            ) => Step::ForceBluetoothGainControl {
                value,
                tx_path_value,
            },
            (
                Step::ForceBluetoothGainControl {
                    value,
                    tx_path_value,
                },
                PhyTxDcCompletion::PbusCompleted(transaction),
            ) if transaction
                == ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), value | 2) =>
            {
                Step::ConfigureBluetoothTxPath { tx_path_value }
            }
            (
                Step::ForceBluetoothGainControl { value, .. },
                PhyTxDcCompletion::PbusTimedOut(transaction),
            ) if transaction
                == ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), value | 2) =>
            {
                Step::ConfigurePbusWorkMode(Terminal::Failed(PhyTxDcFailure::PbusTimedOut(
                    transaction,
                )))
            }
            (
                Step::ConfigureBluetoothTxPath { tx_path_value },
                PhyTxDcCompletion::PbusCompleted(transaction),
            ) if transaction == bluetooth_tx_path_transaction(tx_path_value) => Step::SelectGain {
                gain_index: GainPosition::FIRST,
            },
            (
                Step::ConfigureBluetoothTxPath { tx_path_value },
                PhyTxDcCompletion::PbusTimedOut(transaction),
            ) if transaction == bluetooth_tx_path_transaction(tx_path_value) => {
                Step::ConfigurePbusWorkMode(Terminal::Failed(PhyTxDcFailure::PbusTimedOut(
                    transaction,
                )))
            }
            (Step::SelectGain { gain_index }, PhyTxDcCompletion::PbusCompleted(transaction))
                if transaction
                    == ForceTest::new(
                        PbusPoint::new(Selector::Bb, PbusPath::Second),
                        self.selected_gain(gain_index.get()),
                    ) =>
            {
                Step::InitializeDco {
                    gain_index,
                    index: 0,
                }
            }
            (Step::SelectGain { gain_index }, PhyTxDcCompletion::PbusTimedOut(transaction))
                if transaction
                    == ForceTest::new(
                        PbusPoint::new(Selector::Bb, PbusPath::Second),
                        self.selected_gain(gain_index.get()),
                    ) =>
            {
                Step::ConfigurePbusWorkMode(Terminal::Failed(PhyTxDcFailure::PbusTimedOut(
                    transaction,
                )))
            }
            (
                Step::InitializeDco { gain_index, index },
                PhyTxDcCompletion::PbusCompleted(transaction),
            ) if transaction
                == if index == 0 {
                    ForceTest::new(
                        PbusPoint::new(Selector::DcoA, PbusPath::Second),
                        INITIAL_DCO,
                    )
                } else {
                    ForceTest::new(
                        PbusPoint::new(Selector::DcoB, PbusPath::Second),
                        INITIAL_DCO,
                    )
                } =>
            {
                if index == 0 {
                    Step::InitializeDco {
                        gain_index,
                        index: 1,
                    }
                } else {
                    Step::ConfigureTxClock { gain_index }
                }
            }
            (Step::InitializeDco { index, .. }, PhyTxDcCompletion::PbusTimedOut(transaction))
                if transaction
                    == if index == 0 {
                        ForceTest::new(
                            PbusPoint::new(Selector::DcoA, PbusPath::Second),
                            INITIAL_DCO,
                        )
                    } else {
                        ForceTest::new(
                            PbusPoint::new(Selector::DcoB, PbusPath::Second),
                            INITIAL_DCO,
                        )
                    } =>
            {
                Step::ConfigurePbusWorkMode(Terminal::Failed(PhyTxDcFailure::PbusTimedOut(
                    transaction,
                )))
            }
            (Step::ConfigureTxClock { gain_index }, PhyTxDcCompletion::TxClockConfigured) => {
                Step::ConfigureTone {
                    search: Search::new(gain_index),
                    enabled: true,
                }
            }
            (
                Step::ConfigureTone {
                    search,
                    enabled: true,
                },
                PhyTxDcCompletion::ToneConfigured {
                    enabled: true,
                    selector: TONE_SELECTOR,
                    step: TONE_STEP,
                },
            ) => Step::ForceSearchQ(search),
            (Step::ForceSearchQ(search), PhyTxDcCompletion::PbusCompleted(transaction))
                if transaction
                    == ForceTest::new(
                        PbusPoint::new(Selector::DcoB, PbusPath::First),
                        search.q,
                    ) =>
            {
                Step::ForceSearchI(search)
            }
            (Step::ForceSearchI(search), PhyTxDcCompletion::PbusCompleted(transaction))
                if transaction
                    == ForceTest::new(
                        PbusPoint::new(Selector::DcoA, PbusPath::First),
                        search.i,
                    ) =>
            {
                Step::SearchDelay(search)
            }
            (
                Step::ForceSearchQ(search) | Step::ForceSearchI(search),
                PhyTxDcCompletion::PbusTimedOut(transaction),
            ) => {
                let expected = match self.step {
                    Step::ForceSearchQ(_) => {
                        ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::First), search.q)
                    }
                    _ => ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::First), search.i),
                };
                if transaction != expected {
                    return Err(PhyTxDcTransitionError::WrongCompletion);
                }
                Step::CleanupTone(Terminal::Failed(PhyTxDcFailure::PbusTimedOut(transaction)))
            }
            (
                Step::SearchDelay(search),
                PhyTxDcCompletion::DelayElapsed {
                    phase:
                        PhyTxDcDelayPhase::ComparatorSettle {
                            gain_index,
                            iteration,
                        },
                    micros: 2,
                },
            ) if gain_index == search.gain_index.get() && iteration == search.iteration => {
                Step::TriggerMeasurement(search)
            }
            (
                Step::TriggerMeasurement(search),
                PhyTxDcCompletion::MeasurementTriggered {
                    gain_index,
                    iteration,
                },
            ) if gain_index == search.gain_index.get() && iteration == search.iteration => {
                Step::PollReady(search)
            }
            (
                Step::PollReady(search),
                PhyTxDcCompletion::ReadyObserved {
                    gain_index,
                    iteration,
                    ..
                },
            ) if gain_index == search.gain_index.get() && iteration == search.iteration => {
                Step::ReadComparators(search)
            }
            (
                Step::PollReady(search),
                PhyTxDcCompletion::ReadyDeadlineElapsed {
                    gain_index,
                    iteration,
                },
            ) if gain_index == search.gain_index.get() && iteration == search.iteration => {
                Step::CleanupTone(Terminal::Failed(PhyTxDcFailure::ReadyDeadlineElapsed {
                    gain_index,
                    iteration,
                }))
            }
            (
                Step::ReadComparators(mut search),
                PhyTxDcCompletion::ComparatorsRead {
                    gain_index,
                    iteration,
                    comparator_high,
                },
            ) if gain_index == search.gain_index.get() && iteration == search.iteration => {
                search.apply_comparators(comparator_high);
                if search.iteration == PHY_TX_DC_ITERATION_COUNT {
                    let average = search.average();
                    Step::ForceFinalQ { search, average }
                } else {
                    Step::ForceSearchQ(search)
                }
            }
            (
                Step::ForceFinalQ { search, average },
                PhyTxDcCompletion::PbusCompleted(transaction),
            ) if transaction
                == ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::First), average[1]) =>
            {
                Step::ForceFinalI { search, average }
            }
            (
                Step::ForceFinalI { search, average },
                PhyTxDcCompletion::PbusCompleted(transaction),
            ) if transaction
                == ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::First), average[0]) =>
            {
                *search.gain_index.slot(&mut self.dco) =
                    [average[0], average[1], INITIAL_DCO, INITIAL_DCO];
                Step::ClearMeasurement {
                    gain_index: search.gain_index,
                }
            }
            (
                Step::ForceFinalQ { average, .. } | Step::ForceFinalI { average, .. },
                PhyTxDcCompletion::PbusTimedOut(transaction),
            ) => {
                let expected = match self.step {
                    Step::ForceFinalQ { .. } => {
                        ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::First), average[1])
                    }
                    _ => {
                        ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::First), average[0])
                    }
                };
                if transaction != expected {
                    return Err(PhyTxDcTransitionError::WrongCompletion);
                }
                Step::CleanupTone(Terminal::Failed(PhyTxDcFailure::PbusTimedOut(transaction)))
            }
            (Step::ClearMeasurement { gain_index }, PhyTxDcCompletion::MeasurementCleared) => {
                Step::DisableTone { gain_index }
            }
            (
                Step::DisableTone { gain_index },
                PhyTxDcCompletion::ToneConfigured {
                    enabled: false,
                    selector: TONE_SELECTOR,
                    step: TONE_STEP,
                },
            ) => Step::ToneStopDelay { gain_index },
            (
                Step::ToneStopDelay { gain_index },
                PhyTxDcCompletion::DelayElapsed {
                    phase: PhyTxDcDelayPhase::ToneStop,
                    micros: 5,
                },
            ) => match gain_index.next() {
                Some(gain_index) if gain_index.get() != self.gain_count() => {
                    Step::SelectGain { gain_index }
                }
                _ => Step::ExitPbus {
                    index: 0,
                    terminal: Terminal::Complete(PhyTxDcOutcome { dco: self.dco }),
                },
            },
            (
                Step::CleanupTone(terminal),
                PhyTxDcCompletion::ToneConfigured {
                    enabled: false,
                    selector: TONE_SELECTOR,
                    step: TONE_STEP,
                },
            ) => Step::CleanupToneDelay(terminal),
            (
                Step::CleanupToneDelay(terminal),
                PhyTxDcCompletion::DelayElapsed {
                    phase: PhyTxDcDelayPhase::ToneStop,
                    micros: 5,
                },
            ) => Step::ExitPbus { index: 0, terminal },
            (Step::ExitPbus { index, terminal }, PhyTxDcCompletion::PbusCompleted(transaction))
                if transaction == exit_pbus_transaction(index, self.parameters) =>
            {
                if index + 1 == EXIT_PBUS_COUNT {
                    Step::ConfigurePbusWorkMode(terminal)
                } else {
                    Step::ExitPbus {
                        index: index + 1,
                        terminal,
                    }
                }
            }
            (Step::ExitPbus { index, terminal }, PhyTxDcCompletion::PbusTimedOut(transaction))
                if transaction == exit_pbus_transaction(index, self.parameters) =>
            {
                Step::ConfigurePbusWorkMode(preserve_failure(terminal, transaction))
            }
            (
                Step::ConfigurePbusWorkMode(terminal),
                PhyTxDcCompletion::PbusWorkModeConfigured {
                    settle_required: false,
                },
            ) => terminal_step(terminal),
            (
                Step::ConfigurePbusWorkMode(terminal),
                PhyTxDcCompletion::PbusWorkModeConfigured {
                    settle_required: true,
                },
            ) => Step::PbusSettleDelay(terminal),
            (
                Step::PbusSettleDelay(terminal),
                PhyTxDcCompletion::DelayElapsed {
                    phase: PhyTxDcDelayPhase::PbusWorkMode,
                    micros: 1,
                },
            ) => Step::ConfigurePbusWorkModePulse(terminal),
            (
                Step::ConfigurePbusWorkModePulse(terminal),
                PhyTxDcCompletion::PbusWorkModePulseConfigured,
            ) => Step::PbusPulseDelay(terminal),
            (
                Step::PbusPulseDelay(terminal),
                PhyTxDcCompletion::DelayElapsed {
                    phase: PhyTxDcDelayPhase::PbusWorkModePulse,
                    micros: 2,
                },
            ) => Step::ClearPbusWorkModePulse(terminal),
            (
                Step::ClearPbusWorkModePulse(terminal),
                PhyTxDcCompletion::PbusWorkModePulseCleared,
            ) => terminal_step(terminal),
            (Step::Complete(_) | Step::Failed(_), _) => {
                return Err(PhyTxDcTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyTxDcTransitionError::WrongCompletion),
        };
        Ok(())
    }
}

/// The 2 µs before each comparator measurement.
const COMPARATOR_SETTLE: oer_portable_settle::SettleLimit =
    crate::executor::wait::SETTLE_TWO_MICROS;
/// The 5 µs after the tone stops.
const TONE_STOP_MICROS: u64 = 5;
const TONE_STOP_SETTLE: oer_portable_settle::SettleLimit =
    match oer_portable_settle::SettleLimit::new(oer_portable_time::Duration::from_micros(
        TONE_STOP_MICROS,
    )) {
        Some(limit) => limit,
        None => panic!("the tone's stop settle lies within the longest a settle may wait"),
    };

/// The longest [`tx_dc`] spins, its Wi-Fi graph the longer: the entry's
/// eleven force tests; each gain's three force tests, its twelve
/// iterations of two force tests, the 2 µs and the ready poll's
/// observation settle, its two final force tests and its tone's 5 µs; the
/// exit's seven force tests and the work mode's two settles.
#[cfg(test)]
pub(crate) const TX_DC_BOUND: oer_portable_time::Duration = {
    let force = crate::analog::pbus::FORCE_TEST_BOUND.as_micros();
    let iteration = 2 * force + 2 + crate::executor::wait::poll::OBSERVATION_MICROS;
    let gain =
        3 * force + PHY_TX_DC_ITERATION_COUNT as u64 * iteration + 2 * force + TONE_STOP_MICROS;
    oer_portable_time::Duration::from_micros(
        ENTER_PBUS_COUNT as u64 * force
            + PHY_TX_DC_GAIN_COUNT as u64 * gain
            + EXIT_PBUS_COUNT as u64 * force
            + 1
            + 2,
    )
};

/// PBUS in its debug mode with the entry's force tests, and in
/// Bluetooth's graph its path's preparation, a level run by
/// [`crate::scope::within`]: the work mode with its pulse its take-down.
struct Entered<'a, D, K: ?Sized, R> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut crate::record::PhyRecord,
    mode: PhyTxDcMode,
    site: crate::record::WaitSite,
    delay: core::marker::PhantomData<D>,
}

impl<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
> crate::scope::Level for Entered<'_, D, K, R>
{
    fn set_up(&mut self) -> Result<(), crate::fault::PhyFault> {
        oer_chips_family_radio_phy::pbus::configure_debug_mode(
            &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(self.registers),
        );
        for index in 0..ENTER_PBUS_COUNT {
            crate::analog::pbus::force(
                self.counter,
                self.registers,
                enter_pbus_transaction(index),
                self.record,
                self.site,
            )?;
        }
        if let PhyTxDcMode::Bluetooth { tx_path_value } = self.mode {
            let value = oer_chips_esp32s31_hal::radio::phy::pbus::read_result(
                self.registers,
                crate::analog::pbus::BB_FIRST,
            );
            for command in [
                ForceTest::new(crate::analog::pbus::BB_FIRST, value | 2),
                bluetooth_tx_path_transaction(tx_path_value),
            ] {
                crate::analog::pbus::force(
                    self.counter,
                    self.registers,
                    command,
                    self.record,
                    self.site,
                )?;
            }
        }
        Ok(())
    }

    fn take_down(&mut self) -> Option<crate::fault::PhyFault> {
        crate::analog::pbus::work_mode::<D, K>(self.counter, self.registers);
        None
    }
}

impl<D, K: ?Sized, R> Entered<'_, D, K, R> {
    fn parts(&mut self) -> (&mut R, &mut crate::record::PhyRecord) {
        (self.registers, self.record)
    }
}

/// The exit's seven force tests, a level run by [`crate::scope::within`]
/// inside [`Entered`], with nothing to set up.
struct Exiting<'a, K: ?Sized, R> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut crate::record::PhyRecord,
    parameters: PhyTxDcParameters,
    site: crate::record::WaitSite,
}

impl<
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
> crate::scope::Level for Exiting<'_, K, R>
{
    fn set_up(&mut self) -> Result<(), crate::fault::PhyFault> {
        Ok(())
    }

    fn take_down(&mut self) -> Option<crate::fault::PhyFault> {
        let mut first = None;
        for index in 0..EXIT_PBUS_COUNT {
            if let Err(fault) = crate::analog::pbus::force(
                self.counter,
                self.registers,
                exit_pbus_transaction(index, self.parameters),
                self.record,
                self.site,
            ) {
                first = first.or(Some(fault));
            }
        }
        first
    }
}

impl<K: ?Sized, R> Exiting<'_, K, R> {
    fn parts(&mut self) -> (&mut R, &mut crate::record::PhyRecord) {
        (self.registers, self.record)
    }
}

/// A gain's tone, a level run by [`crate::scope::within`]: the tone at
/// 600 and 120 its set-up; the tone's stop and its 5 µs its take-down,
/// which cannot fail.
struct Tone<'a, D, K: ?Sized, R> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut crate::record::PhyRecord,
    delay: core::marker::PhantomData<D>,
}

impl<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + ?Sized,
    R: oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
> crate::scope::Level for Tone<'_, D, K, R>
{
    fn set_up(&mut self) -> Result<(), crate::fault::PhyFault> {
        // Rev0 ROM `phy_txdc_cal+0x56` calls the original
        // `phy_start_tx_tone_step`, not the archive `_new` replacement. The
        // original leaf deliberately leaves DAC scale and TX-gain
        // compensation disabled while the comparator search is active.
        crate::hardware::configure_phy_power_control_tone(self.registers, TONE_SELECTOR, TONE_STEP);
        Ok(())
    }

    fn take_down(&mut self) -> Option<crate::fault::PhyFault> {
        // The selector and path write of `phy_start_tx_tone_step(0, ...)`,
        // then the stop controls and the DAC scale restored.
        crate::hardware::configure_phy_calibration_tone_wide(
            self.registers,
            false,
            TONE_SELECTOR,
            TONE_STEP,
        );
        crate::hardware::stop_phy_power_detector_tone(self.registers);
        D::settle(self.counter, TONE_STOP_SETTLE);
        None
    }
}

impl<D, K: ?Sized, R> Tone<'_, D, K, R> {
    fn parts(&mut self) -> (&mut R, &mut crate::record::PhyRecord) {
        (self.registers, self.record)
    }
}

/// The comparators' ready poll: one observation settle of reads, tallied
/// as [`crate::executor::wait::Polled::TxDcReady`].
///
/// # Errors
///
/// [`crate::fault::PhyFault::TxDcReady`]: no read saw ready; the record
/// keeps `site`.
fn await_ready<
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<(), crate::fault::PhyFault> {
    use crate::executor::wait::poll::{poll_ended, poll_started, settled};
    let started = poll_started(counter);
    let mut reads = 0_u32;
    let ready = settled(counter, || {
        reads = reads.saturating_add(1);
        crate::hardware::read_phy_tx_dc_ready_status(registers).then_some(())
    })
    .is_ok();
    poll_ended(
        counter,
        crate::executor::wait::Polled::TxDcReady,
        started,
        reads,
        ready,
    );
    if ready {
        Ok(())
    } else {
        record.exhausted(site, crate::record::Transaction::TxDcReady);
        Err(crate::fault::PhyFault::TxDcReady)
    }
}

/// `phy_txdc_cal`, whole, in `mode`'s graph: PBUS in its debug mode with
/// the entry's force tests ([`Entered`]), the exit's force tests on every
/// way out after it ([`Exiting`]), and for each gain its force tests, the
/// TX clock and its tone ([`Tone`]) around twelve comparator iterations,
/// the found codes forced and the measurement cleared.
///
/// SOURCE: rev0 ROM `phy_txdc_cal` at `0x2f82_abbe`, libphy
/// `phy_txdc_cal_init` and `phy_bt_txdc_cal_new`.
///
/// # Errors
///
/// [`crate::fault::PhyFault::Pbus`]: a force test ran out, the record
/// keeping its command and `site`; [`crate::fault::PhyFault::TxDcReady`]:
/// the comparators never reported ready, the record keeping `site`.
pub(crate) fn tx_dc<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    parameters: PhyTxDcParameters,
    mode: PhyTxDcMode,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyTxDcOutcome, crate::fault::PhyFault> {
    use crate::analog::pbus::force;
    const {
        if (D::MAX_MICROS as u64) < TONE_STOP_MICROS {
            panic!("the backend completes the tone's stop settle");
        }
    }
    crate::scope::within(
        Entered::<D, K, _> {
            counter,
            registers,
            record,
            mode,
            site,
            delay: core::marker::PhantomData,
        },
        |entered| {
            let (registers, record) = entered.parts();
            crate::scope::within(
                Exiting {
                    counter,
                    registers,
                    record,
                    parameters,
                    site,
                },
                |exiting| {
                    let (registers, record) = exiting.parts();
                    let mut dco = [[INITIAL_DCO; 4]; PHY_TX_DC_GAIN_COUNT as usize];
                    let mut gain = Some(GainPosition::FIRST);
                    while let Some(this) = gain.filter(|gain| gain.get() < mode.gain_count()) {
                        for command in [
                            ForceTest::new(
                                PbusPoint::new(Selector::Bb, PbusPath::Second),
                                mode.selected_gain(this.get()),
                            ),
                            ForceTest::new(
                                PbusPoint::new(Selector::DcoA, PbusPath::Second),
                                INITIAL_DCO,
                            ),
                            ForceTest::new(
                                PbusPoint::new(Selector::DcoB, PbusPath::Second),
                                INITIAL_DCO,
                            ),
                        ] {
                            force(counter, registers, command, record, site)?;
                        }
                        oer_chips_esp32s31_hal::radio::phy::pbus::configure_tx_clock(
                            registers,
                            PhyClockPair::Enabled,
                        );
                        *this.slot(&mut dco) = crate::scope::within(
                            Tone::<D, K, _> {
                                counter,
                                registers,
                                record,
                                delay: core::marker::PhantomData,
                            },
                            |tone| {
                                let (registers, record) = tone.parts();
                                let mut search = Search::new(this);
                                while search.iteration < PHY_TX_DC_ITERATION_COUNT {
                                    for command in [
                                        ForceTest::new(
                                            PbusPoint::new(Selector::DcoB, PbusPath::First),
                                            search.q,
                                        ),
                                        ForceTest::new(
                                            PbusPoint::new(Selector::DcoA, PbusPath::First),
                                            search.i,
                                        ),
                                    ] {
                                        force(counter, registers, command, record, site)?;
                                    }
                                    D::settle(counter, COMPARATOR_SETTLE);
                                    crate::hardware::trigger_phy_tx_dc_measurement(registers);
                                    await_ready(counter, registers, record, site)?;
                                    search.apply_comparators(
                                        crate::hardware::read_phy_tx_dc_comparator_status(
                                            registers,
                                        ),
                                    );
                                }
                                let [i, q] = search.average();
                                for command in [
                                    ForceTest::new(
                                        PbusPoint::new(Selector::DcoB, PbusPath::First),
                                        q,
                                    ),
                                    ForceTest::new(
                                        PbusPoint::new(Selector::DcoA, PbusPath::First),
                                        i,
                                    ),
                                ] {
                                    force(counter, registers, command, record, site)?;
                                }
                                crate::hardware::clear_phy_tx_dc_measurement(registers);
                                Ok([i, q, INITIAL_DCO, INITIAL_DCO])
                            },
                        )?;
                        gain = this.next();
                    }
                    Ok(PhyTxDcOutcome { dco })
                },
            )
        },
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcBindingError {
    NotDirectMmio,
    NotReadyPoll,
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxDcReadyBinding {
    gain_index: u8,
    iteration: u8,
}

#[cfg(test)]
impl PhyTxDcReadyBinding {
    #[cfg(test)]
    pub fn new(action: PhyTxDcAction) -> Result<Self, PhyTxDcBindingError> {
        match action {
            PhyTxDcAction::PollReady {
                gain_index,
                iteration,
            } => Ok(Self {
                gain_index,
                iteration,
            }),
            _ => Err(PhyTxDcBindingError::NotReadyPoll),
        }
    }

    #[cfg(test)]
    pub fn execute_target<
        C: oer_portable_clock::Clock + ?Sized + oer_portable_settle::SettleCounter,
    >(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
        clock: &C,
    ) -> PhyTxDcCompletion {
        // The settle limit is this crate's, not a recovered value.
        let mut reads = 0_u16;
        match crate::executor::wait::poll::settled(clock, || {
            reads = reads.saturating_add(1);
            crate::hardware::read_phy_tx_dc_ready_status(registers).then_some(())
        }) {
            Ok(()) => PhyTxDcCompletion::ReadyObserved {
                gain_index: self.gain_index,
                iteration: self.iteration,
                not_ready_samples: reads - 1,
            },
            Err(_) => PhyTxDcCompletion::ReadyDeadlineElapsed {
                gain_index: self.gain_index,
                iteration: self.iteration,
            },
        }
    }
}

/// The actions this binding admits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum PhyTxDcMmioAction {
    ConfigurePbusDebugMode,
    ReadPbus(crate::analog::pbus::PbusPoint),
    ConfigureTxClock,
    ConfigureTone {
        enabled: bool,
        selector: u16,
        step: u8,
    },
    TriggerMeasurement {
        gain_index: u8,
        iteration: u8,
    },
    ReadComparators {
        gain_index: u8,
        iteration: u8,
    },
    ClearMeasurement,
    ConfigurePbusWorkMode,
    ConfigurePbusWorkModePulse,
    ClearPbusWorkModePulse,
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxDcMmioBinding {
    action: PhyTxDcMmioAction,
}

#[cfg(test)]
impl PhyTxDcMmioBinding {
    #[cfg(test)]
    pub fn new(action: PhyTxDcAction) -> Result<Self, PhyTxDcBindingError> {
        let action = match action {
            PhyTxDcAction::ConfigurePbusDebugMode => PhyTxDcMmioAction::ConfigurePbusDebugMode,
            PhyTxDcAction::ReadPbus(point) => PhyTxDcMmioAction::ReadPbus(point),
            PhyTxDcAction::ConfigureTxClock => PhyTxDcMmioAction::ConfigureTxClock,
            PhyTxDcAction::ConfigureTone {
                enabled,
                selector,
                step,
            } => PhyTxDcMmioAction::ConfigureTone {
                enabled,
                selector,
                step,
            },
            PhyTxDcAction::TriggerMeasurement {
                gain_index,
                iteration,
            } => PhyTxDcMmioAction::TriggerMeasurement {
                gain_index,
                iteration,
            },
            PhyTxDcAction::ReadComparators {
                gain_index,
                iteration,
            } => PhyTxDcMmioAction::ReadComparators {
                gain_index,
                iteration,
            },
            PhyTxDcAction::ClearMeasurement => PhyTxDcMmioAction::ClearMeasurement,
            PhyTxDcAction::ConfigurePbusWorkMode => PhyTxDcMmioAction::ConfigurePbusWorkMode,
            PhyTxDcAction::ConfigurePbusWorkModePulse => {
                PhyTxDcMmioAction::ConfigurePbusWorkModePulse
            }
            PhyTxDcAction::ClearPbusWorkModePulse => PhyTxDcMmioAction::ClearPbusWorkModePulse,
            _ => return Err(PhyTxDcBindingError::NotDirectMmio),
        };
        Ok(Self { action })
    }

    #[cfg(test)]
    pub const fn action(&self) -> PhyTxDcAction {
        match self.action {
            PhyTxDcMmioAction::ConfigurePbusDebugMode => PhyTxDcAction::ConfigurePbusDebugMode,
            PhyTxDcMmioAction::ReadPbus(point) => PhyTxDcAction::ReadPbus(point),
            PhyTxDcMmioAction::ConfigureTxClock => PhyTxDcAction::ConfigureTxClock,
            PhyTxDcMmioAction::ConfigureTone {
                enabled,
                selector,
                step,
            } => PhyTxDcAction::ConfigureTone {
                enabled,
                selector,
                step,
            },
            PhyTxDcMmioAction::TriggerMeasurement {
                gain_index,
                iteration,
            } => PhyTxDcAction::TriggerMeasurement {
                gain_index,
                iteration,
            },
            PhyTxDcMmioAction::ReadComparators {
                gain_index,
                iteration,
            } => PhyTxDcAction::ReadComparators {
                gain_index,
                iteration,
            },
            PhyTxDcMmioAction::ClearMeasurement => PhyTxDcAction::ClearMeasurement,
            PhyTxDcMmioAction::ConfigurePbusWorkMode => PhyTxDcAction::ConfigurePbusWorkMode,
            PhyTxDcMmioAction::ConfigurePbusWorkModePulse => {
                PhyTxDcAction::ConfigurePbusWorkModePulse
            }
            PhyTxDcMmioAction::ClearPbusWorkModePulse => PhyTxDcAction::ClearPbusWorkModePulse,
        }
    }

    #[cfg(test)]
    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    ) -> PhyTxDcCompletion {
        match self.action {
            PhyTxDcMmioAction::ConfigurePbusDebugMode => {
                oer_chips_family_radio_phy::pbus::configure_debug_mode(
                    &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(registers),
                );
                PhyTxDcCompletion::PbusDebugModeConfigured
            }
            PhyTxDcMmioAction::ReadPbus(point) => PhyTxDcCompletion::PbusRead {
                point,
                value: oer_chips_esp32s31_hal::radio::phy::pbus::read_result(registers, point),
            },
            PhyTxDcMmioAction::ConfigureTxClock => {
                oer_chips_esp32s31_hal::radio::phy::pbus::configure_tx_clock(
                    registers,
                    PhyClockPair::Enabled,
                );
                PhyTxDcCompletion::TxClockConfigured
            }
            PhyTxDcMmioAction::ConfigureTone {
                enabled,
                selector,
                step,
            } => {
                if enabled {
                    // Rev0 ROM `phy_txdc_cal+0x56` calls the original
                    // `phy_start_tx_tone_step`, not the archive `_new`
                    // replacement. The original leaf deliberately leaves DAC
                    // scale and TX-gain compensation disabled while the
                    // comparator search is active.
                    crate::hardware::configure_phy_power_control_tone(registers, selector, step);
                } else {
                    // Preserve the selector/path write performed by
                    // `phy_start_tx_tone_step(0, ...)`, then restore the stop
                    // controls and DAC scale. The surrounding state machine
                    // has already cleared the comparator measurement.
                    crate::hardware::configure_phy_calibration_tone_wide(
                        registers, false, selector, step,
                    );
                    crate::hardware::stop_phy_power_detector_tone(registers);
                }
                PhyTxDcCompletion::ToneConfigured {
                    enabled,
                    selector,
                    step,
                }
            }
            PhyTxDcMmioAction::TriggerMeasurement {
                gain_index,
                iteration,
            } => {
                crate::hardware::trigger_phy_tx_dc_measurement(registers);
                PhyTxDcCompletion::MeasurementTriggered {
                    gain_index,
                    iteration,
                }
            }
            PhyTxDcMmioAction::ReadComparators {
                gain_index,
                iteration,
            } => PhyTxDcCompletion::ComparatorsRead {
                gain_index,
                iteration,
                comparator_high: crate::hardware::read_phy_tx_dc_comparator_status(registers),
            },
            PhyTxDcMmioAction::ClearMeasurement => {
                crate::hardware::clear_phy_tx_dc_measurement(registers);
                PhyTxDcCompletion::MeasurementCleared
            }
            PhyTxDcMmioAction::ConfigurePbusWorkMode => PhyTxDcCompletion::PbusWorkModeConfigured {
                settle_required: oer_chips_family_radio_phy::pbus::configure_work_mode(
                    &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(registers),
                ),
            },
            PhyTxDcMmioAction::ConfigurePbusWorkModePulse => {
                oer_chips_esp32s31_hal::radio::phy::agc::configure_pbus_work_mode_pulse(registers);
                PhyTxDcCompletion::PbusWorkModePulseConfigured
            }
            PhyTxDcMmioAction::ClearPbusWorkModePulse => {
                oer_chips_esp32s31_hal::radio::phy::agc::clear_pbus_work_mode_pulse(registers);
                PhyTxDcCompletion::PbusWorkModePulseCleared
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcExternalBindingError {
    UnsupportedAction,
}

/// The force test of one action: its command, and the parent's two
/// inputs, done or its wait run out.
#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxDcPbusBinding {
    transaction: ForceTest,
}

#[cfg(test)]
impl PhyTxDcPbusBinding {
    #[cfg(test)]
    pub fn new(action: PhyTxDcAction) -> Result<Self, PhyTxDcExternalBindingError> {
        let PhyTxDcAction::ForcePbus(transaction) = action else {
            return Err(PhyTxDcExternalBindingError::UnsupportedAction);
        };
        Ok(Self { transaction })
    }
}

#[cfg(test)]
impl crate::analog::pbus::ParentForceTest for PhyTxDcPbusBinding {
    type Completion = PhyTxDcCompletion;

    fn command(&self) -> crate::analog::pbus::ForceTest {
        self.transaction
    }

    fn completed(self) -> PhyTxDcCompletion {
        PhyTxDcCompletion::PbusCompleted(self.transaction)
    }

    fn timed_out(self) -> PhyTxDcCompletion {
        PhyTxDcCompletion::PbusTimedOut(self.transaction)
    }
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxDcTimerBinding {
    phase: PhyTxDcDelayPhase,
    micros: u32,
}

#[cfg(test)]
impl PhyTxDcTimerBinding {
    #[cfg(test)]
    pub fn new(action: PhyTxDcAction) -> Result<Self, PhyTxDcExternalBindingError> {
        match action {
            PhyTxDcAction::DelayMicros { phase, micros } => Ok(Self { phase, micros }),
            _ => Err(PhyTxDcExternalBindingError::UnsupportedAction),
        }
    }

    #[cfg(test)]
    pub const fn micros(&self) -> u32 {
        self.micros
    }

    #[cfg(test)]
    pub const fn into_completion(self) -> PhyTxDcCompletion {
        PhyTxDcCompletion::DelayElapsed {
            phase: self.phase,
            micros: self.micros,
        }
    }
}

/// Exhaustive lowering of every non-terminal TX-DC child action.
#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxDcExternalBinding {
    Mmio(PhyTxDcMmioBinding),
    Ready(PhyTxDcReadyBinding),
    Pbus(PhyTxDcPbusBinding),
    Timer(PhyTxDcTimerBinding),
}

#[cfg(test)]
impl PhyTxDcExternalBinding {
    #[cfg(test)]
    pub fn lower(action: PhyTxDcAction) -> Result<Self, PhyTxDcExternalBindingError> {
        if let Ok(binding) = PhyTxDcMmioBinding::new(action) {
            return Ok(Self::Mmio(binding));
        }
        if let Ok(binding) = PhyTxDcReadyBinding::new(action) {
            return Ok(Self::Ready(binding));
        }
        if let Ok(binding) = PhyTxDcPbusBinding::new(action) {
            return Ok(Self::Pbus(binding));
        }
        if let Ok(binding) = PhyTxDcTimerBinding::new(action) {
            return Ok(Self::Timer(binding));
        }
        Err(PhyTxDcExternalBindingError::UnsupportedAction)
    }
}

#[cfg(test)]
mod tests;
