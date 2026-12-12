//! Shared PHY operations used by the ESP32-S31 Bluetooth calibration graph.
//!
//! Bluetooth-specific state and table publication remain explicitly named;
//! they are not folded into the Wi-Fi channel layer. The first recovered
//! leaves are the complete rev0 ROM conversions used by
//! `phy_bt_tx_gain_init`.

use crate::analog::pbus::{ForceTest, PbusPath, PbusPoint, Selector};
/// Convert the three Bluetooth gain indices to their baseband encodings.
///
/// Basis: complete rev0 ROM `phy_bt_index_to_bb` at `0x2f82_6b1a`, size
/// `0x1c`. All values outside the two nonzero indices map to zero.
#[inline]
pub const fn bluetooth_gain_index_to_baseband(index: u32) -> u32 {
    match index {
        1 => 0x80,
        2 => 0x100,
        _ => 0,
    }
}

/// Convert a Bluetooth baseband gain encoding back to its table index.
///
/// Basis: complete rev0 ROM `phy_bt_bb_to_index` at `0x2f82_6b36`, size
/// `0x1c`. Noncanonical encodings map to index zero exactly as in ROM.
#[inline]
#[cfg(test)]
pub const fn bluetooth_baseband_to_gain_index(baseband: u32) -> u32 {
    match baseband {
        0x80 => 1,
        0x100 => 2,
        _ => 0,
    }
}

// ESP32-S31 BT/154 gain profile from `phy_bt_get_tx_tab_new` in esp-phy-lib
// 20f1db053a0e6cb9f1c09d255c43bf42483041d0, libphy.a SHA-256
// 116c7c3a55e2ddfd7937edad2667b5d64717f1967519a0201ca6354246f0b1a2.
// phy_tx_gain.o .rodata offsets 0/0x24/0x48: 18 little-endian halfwords each.
// LOW/MID encode RF/baseband settings; HIGH contains signed gain references.
// Physical gain units are not established. This profile retains subtractive
// attenuation and is independent of the current Wi-Fi profile and adjustment.
const BLUETOOTH_TX_GAIN_TABLE_LOW: [u16; 18] = [
    0x003f, 0x002f, 0x001f, 0x0016, 0x000f, 0x000e, 0x000d, 0x000d, 0x000c, 0x000b, 0x0005, 0x0004,
    0x0003, 0x0002, 0x0001, 0x0001, 0x0000, 0x0000,
];
/// A Bluetooth baseband gain: each has a row of the image's seed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyBluetoothBasebandGain {
    Zero,
    Half,
    Full,
}

impl PhyBluetoothBasebandGain {
    /// The gain's hardware encoding.
    pub const fn word(self) -> u16 {
        match self {
            Self::Zero => 0,
            Self::Half => 0x0080,
            Self::Full => 0x0100,
        }
    }
}

const BLUETOOTH_TX_GAIN_TABLE_MID: [PhyBluetoothBasebandGain; 18] = {
    use PhyBluetoothBasebandGain::{Full, Half, Zero};
    [
        Full, Full, Full, Full, Full, Full, Full, Half, Half, Half, Half, Half, Half, Half, Half,
        Zero, Half, Zero,
    ]
};
const BLUETOOTH_TX_GAIN_TABLE_HIGH: [u16; 18] = [
    0x002f, 0x0027, 0x001a, 0x000c, 0x0005, 0x0000, 0xfffb, 0xfff3, 0xffed, 0xffe5, 0xffda, 0xffd4,
    0xffcc, 0xffc2, 0xffb3, 0xffab, 0xff9b, 0xff93,
];

/// The attenuation the Bluetooth gain table subtracts from its base.
///
/// The value this PHY has always given; tasks/620 step 2 traced no
/// `phy_param` cell for it (oer-notes/research/620-step2-2026-12-07.md,
/// section 1, "not traced"), so its vendor source is open.
const TX_GAIN_ATTENUATION: u8 = 0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyBluetoothTxGainParameters {
    pub seed: [u32; 6],
    pub config: u16,
    pub calibration_curve: [u8; 3],
    pub correction: i8,
    pub base: u8,
}

/// Canonical 16-entry Bluetooth gain table before its PAC-backed publication.
///
/// The three arrays correspond to semantic gain components, not to a C stack
/// layout. Keeping them separate lets the Rust implementation reuse the
/// shared hardware encoder without exposing the vendor's temporary buffers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyBluetoothTxGainImage {
    pub seed: [u32; 6],
    pub output_32: [u8; 16],
    pub output_64: [PhyBluetoothBasebandGain; 16],
    pub output_72: [u16; 16],
    pub config: u16,
}

/// The forced value of the Bluetooth power path's transmit point: the path
/// above 0x1c0.
const BLUETOOTH_POWER_PATH_FORCE: u16 = crate::analog::pbus::BLUETOOTH_POWER_PATH as u16 + 0x1c0;

/// Pure Rust translation of archive `phy_bt_get_tx_tab_new` and complete ROM
/// children `phy_bt_get_tx_gain`, `phy_get_data_sat` and
/// `phy_get_tx_gain_value`.
///
/// The debug-print argument used by the vendor caller is zero and is omitted.
/// Arithmetic retains the vendor's signed 8/16-bit domains explicitly.
pub fn calculate_bluetooth_tx_gain(
    parameters: PhyBluetoothTxGainParameters,
) -> PhyBluetoothTxGainImage {
    let mut image = PhyBluetoothTxGainImage {
        seed: parameters.seed,
        output_32: [0; 16],
        output_64: [PhyBluetoothBasebandGain::Zero; 16],
        output_72: [0; 16],
        config: parameters.config,
    };
    let mut generator = begin_bluetooth_tx_gain(parameters);
    // The sixteen entries in order, each written into its three images.
    for (entry, ((word_72, word_64), word_32)) in (0_u8..).zip(
        image
            .output_72
            .iter_mut()
            .zip(image.output_64.iter_mut())
            .zip(image.output_32.iter_mut()),
    ) {
        let (value, gain) = next_bluetooth_tx_gain(&mut generator, entry);
        *word_72 = value.gain_72;
        *word_64 = gain;
        *word_32 = value.gain_32;
    }
    image
}

pub(crate) const fn begin_bluetooth_tx_gain(
    parameters: PhyBluetoothTxGainParameters,
) -> crate::tx::gain::Generator {
    crate::tx::gain::Generator {
        target: (parameters.base.wrapping_sub(TX_GAIN_ATTENUATION) as i8 as i16)
            .wrapping_sub(parameters.correction as i16),
        interpolation: parameters.calibration_curve[1] as i8,
        table_index: crate::tx::gain::GainPosition::FIRST,
    }
}

#[inline(always)]
pub(crate) fn next_bluetooth_tx_gain(
    generator: &mut crate::tx::gain::Generator,
    entry: u8,
) -> (crate::tx::gain::Value, PhyBluetoothBasebandGain) {
    // The ROM's 16-bit arithmetic: an entry below sixteen, no wrap.
    let driver = i16::from(entry).wrapping_mul(12).wrapping_sub(96);
    let target = generator
        .target
        .wrapping_add(crate::calibration::math::saturate_signed(i32::from(driver), 80, -72) as i16);
    let index = crate::tx::gain::select_gain_position(
        &BLUETOOTH_TX_GAIN_TABLE_HIGH,
        generator.table_index,
        target,
    );
    generator.table_index = index;
    let residual = target
        .wrapping_sub(index.read(&BLUETOOTH_TX_GAIN_TABLE_HIGH) as i16)
        .wrapping_sub(i16::from(generator.interpolation));
    let gain = index.read(&BLUETOOTH_TX_GAIN_TABLE_MID);
    (
        crate::tx::gain::Value {
            gain_72: index.read(&BLUETOOTH_TX_GAIN_TABLE_LOW),
            gain_64: gain.word(),
            gain_32: crate::calibration::math::saturate_signed(i32::from(residual), 24, -60) as u8,
        },
        gain,
    )
}

/// Direct PAC-backed publication edge for one canonical Bluetooth gain image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyBluetoothTxGainPublication {
    image: PhyBluetoothTxGainImage,
}

impl PhyBluetoothTxGainPublication {
    pub const fn new(image: PhyBluetoothTxGainImage) -> Self {
        Self { image }
    }

    pub const fn image(self) -> PhyBluetoothTxGainImage {
        self.image
    }

    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    ) {
        crate::hardware::publish_bluetooth_tx_gain_memory(registers, &self.image);
    }
}

/// One edge of the Bluetooth gain child.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyBluetoothTxGainChildAction {
    /// The force or the release of the child's pair, whole.
    ForceTxRx(crate::analog::pbus::ForceTxRx),
    Publish(PhyBluetoothTxGainPublication),
    Complete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyBluetoothTxGainChildCompletion {
    TxRxForced(crate::analog::pbus::ForceTxRx),
    Published(PhyBluetoothTxGainPublication),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyBluetoothTxGainChildStep {
    Enter(crate::analog::pbus::ForceTxRx),
    Publish,
    Leave(crate::analog::pbus::ForceTxRx),
    Complete,
}

/// Archive `phy_bt_set_tx_gain_new` after its gain calculation: gain-memory
/// publication bracketed by a `phy_force_txrx_off_new` pair entered at
/// `depth`. The grant callbacks around the pair are empty on this target.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyBluetoothTxGainChild {
    publication: PhyBluetoothTxGainPublication,
    depth: crate::analog::pbus::PhyForceTxRxDepth,
    step: PhyBluetoothTxGainChildStep,
}

impl PhyBluetoothTxGainChild {
    pub const fn new(
        publication: PhyBluetoothTxGainPublication,
        depth: crate::analog::pbus::PhyForceTxRxDepth,
    ) -> Self {
        Self {
            publication,
            depth,
            step: match depth.enter() {
                Some(force) => PhyBluetoothTxGainChildStep::Enter(force),
                None => PhyBluetoothTxGainChildStep::Publish,
            },
        }
    }

    pub const fn publication(&self) -> PhyBluetoothTxGainPublication {
        self.publication
    }

    pub const fn action(&self) -> PhyBluetoothTxGainChildAction {
        match self.step {
            PhyBluetoothTxGainChildStep::Enter(force)
            | PhyBluetoothTxGainChildStep::Leave(force) => {
                PhyBluetoothTxGainChildAction::ForceTxRx(force)
            }
            PhyBluetoothTxGainChildStep::Publish => {
                PhyBluetoothTxGainChildAction::Publish(self.publication)
            }
            PhyBluetoothTxGainChildStep::Complete => PhyBluetoothTxGainChildAction::Complete,
        }
    }

    pub fn advance(
        &mut self,
        completion: PhyBluetoothTxGainChildCompletion,
    ) -> Result<(), PhyBluetoothTxGainInitTransitionError> {
        use PhyBluetoothTxGainChildStep as Step;
        self.step = match (self.step, completion) {
            (Step::Enter(force), PhyBluetoothTxGainChildCompletion::TxRxForced(forced))
                if force == forced =>
            {
                Step::Publish
            }
            (Step::Publish, PhyBluetoothTxGainChildCompletion::Published(published))
                if published == self.publication =>
            {
                match self.depth.leave() {
                    Some(force) => Step::Leave(force),
                    None => Step::Complete,
                }
            }
            (Step::Leave(force), PhyBluetoothTxGainChildCompletion::TxRxForced(forced))
                if force == forced =>
            {
                Step::Complete
            }
            (Step::Complete, _) => {
                return Err(PhyBluetoothTxGainInitTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyBluetoothTxGainInitTransitionError::WrongCompletion),
        };
        Ok(())
    }
}

/// Owned inputs of archive `phy_bt_tx_pwctrl_init`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyBluetoothTxPowerParameters {
    pub calibration: crate::tx::power::PhyTxPowerParameters,
    pub dco: [u16; 4],
}

/// What the Bluetooth step reads of its TX power: the curve and the
/// adjustment, four bytes, read from the procedure's place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyBluetoothTxPowerOutcome {
    pub power_curve: [i8; 3],
    pub power_adjustment: i8,
}

impl PhyBluetoothTxPowerOutcome {
    /// The step's part of the TX power's `place`.
    pub const fn of(place: &crate::tx::power::PhyTxPowerOutcome) -> Self {
        Self {
            power_curve: place.power_curve,
            power_adjustment: place.power_adjustment,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyBluetoothTxPowerFailure {
    PbusTimedOut(crate::analog::pbus::ForceTest),
    /// The TX calibration's environment or the TX power; the record keeps
    /// the site.
    Calibration(crate::fault::PhyFault),
}

/// The forced path the TX power calibration reads and restores.
const FORCED_PATH: crate::analog::pbus::PbusPoint = crate::analog::pbus::PbusPoint::new(
    crate::analog::pbus::Selector::Bb,
    crate::analog::pbus::PbusPath::First,
);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyBluetoothTxPowerAction {
    I2cControl(oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlOperation),
    /// The TX calibration's environment entered, whole: its driver runs
    /// [`crate::tx::calibration::enter_tx_calibration`].
    Prepare(crate::tx::calibration::PhyTxCalibrationParameters),
    ForcePbus(crate::analog::pbus::ForceTest),
    ReadPbus(crate::analog::pbus::PbusPoint),
    /// The TX power in its Bluetooth mode, whole: its driver runs
    /// [`crate::tx::power::tx_power`].
    Calibration {
        parameters: crate::tx::power::PhyTxPowerParameters,
    },
    /// The TX calibration's environment left, whole: its driver runs
    /// [`crate::tx::calibration::exit_tx_calibration`].
    Cleanup,
    Complete(PhyBluetoothTxPowerOutcome),
    Failed(PhyBluetoothTxPowerFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyBluetoothTxPowerCompletion {
    I2cControl(oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlCompletion),
    Prepare(Result<(), crate::fault::PhyFault>),
    PbusCompleted(crate::analog::pbus::ForceTest),
    PbusTimedOut(crate::analog::pbus::ForceTest),
    PbusRead {
        point: crate::analog::pbus::PbusPoint,
        value: u16,
    },
    Calibration(Result<PhyBluetoothTxPowerOutcome, crate::fault::PhyFault>),
    /// The environment's take-down, with the first of its faults.
    Cleanup(Option<crate::fault::PhyFault>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyBluetoothTxPowerTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyBluetoothTxPowerTerminal {
    Complete(PhyBluetoothTxPowerOutcome),
    Failed(PhyBluetoothTxPowerFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyBluetoothTxPowerStep {
    PrepareI2cControlRestore,
    ConfigureI2cControl,
    Prepare,
    ForcePowerPath,
    ForceRxPath,
    ReadForcedPath,
    RestoreForcedPath { value: u16 },
    ForceTxPath,
    ProgramDco(u8),
    Calibration,
    RestoreI2cControl(PhyBluetoothTxPowerTerminal),
    Cleanup(PhyBluetoothTxPowerTerminal),
    Complete(PhyBluetoothTxPowerOutcome),
    Failed(PhyBluetoothTxPowerFailure),
}

const fn bluetooth_dco_transaction(dco: [u16; 4], index: u8) -> crate::analog::pbus::ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::First), dco[0]),
        1 => ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::First), dco[1]),
        2 => ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::Second), dco[2]),
        _ => ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::Second), dco[3]),
    }
}

/// Complete Rust-owned state machine for archive `phy_bt_tx_pwctrl_init`.
///
/// The vendor's blocking PHY-I2C and PBus calls are represented as externally
/// completed actions. Temporary analog configuration is restored on both the
/// success path and every finite Rust failure path.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyBluetoothTxPowerTransition {
    parameters: PhyBluetoothTxPowerParameters,
    step: PhyBluetoothTxPowerStep,
}

impl PhyBluetoothTxPowerTransition {
    pub const fn new(parameters: PhyBluetoothTxPowerParameters) -> Self {
        Self {
            parameters,
            step: PhyBluetoothTxPowerStep::PrepareI2cControlRestore,
        }
    }

    fn cleanup(&mut self, terminal: PhyBluetoothTxPowerTerminal) {
        self.step = PhyBluetoothTxPowerStep::RestoreI2cControl(terminal);
    }

    pub const fn action(self) -> PhyBluetoothTxPowerAction {
        match self.step {
            PhyBluetoothTxPowerStep::PrepareI2cControlRestore => {
                PhyBluetoothTxPowerAction::I2cControl(
                    oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlOperation::PrepareRestore,
                )
            }
            PhyBluetoothTxPowerStep::ConfigureI2cControl => PhyBluetoothTxPowerAction::I2cControl(
                oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlOperation::ConfigureCalibration,
            ),
            PhyBluetoothTxPowerStep::Prepare => {
                PhyBluetoothTxPowerAction::Prepare(self.parameters.calibration.environment)
            }
            PhyBluetoothTxPowerStep::ForcePowerPath => {
                PhyBluetoothTxPowerAction::ForcePbus(ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First),
                    BLUETOOTH_POWER_PATH_FORCE,
                ))
            }
            PhyBluetoothTxPowerStep::ForceRxPath => PhyBluetoothTxPowerAction::ForcePbus(
                ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
            ),
            PhyBluetoothTxPowerStep::ReadForcedPath => {
                PhyBluetoothTxPowerAction::ReadPbus(FORCED_PATH)
            }
            PhyBluetoothTxPowerStep::RestoreForcedPath { value } => {
                PhyBluetoothTxPowerAction::ForcePbus(ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First),
                    value | 2,
                ))
            }
            PhyBluetoothTxPowerStep::ForceTxPath => {
                PhyBluetoothTxPowerAction::ForcePbus(ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second),
                    (crate::analog::pbus::BLUETOOTH_TX_PATH as u16) << 3,
                ))
            }
            PhyBluetoothTxPowerStep::ProgramDco(index) => PhyBluetoothTxPowerAction::ForcePbus(
                bluetooth_dco_transaction(self.parameters.dco, index),
            ),
            PhyBluetoothTxPowerStep::Calibration => PhyBluetoothTxPowerAction::Calibration {
                parameters: self.parameters.calibration,
            },
            PhyBluetoothTxPowerStep::RestoreI2cControl(_) => PhyBluetoothTxPowerAction::I2cControl(
                oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlOperation::Restore,
            ),
            PhyBluetoothTxPowerStep::Cleanup(_) => {
                PhyBluetoothTxPowerAction::Cleanup
            }
            PhyBluetoothTxPowerStep::Complete(outcome) => {
                PhyBluetoothTxPowerAction::Complete(outcome)
            }
            PhyBluetoothTxPowerStep::Failed(failure) => PhyBluetoothTxPowerAction::Failed(failure),
        }
    }

    pub fn advance(
        &mut self,
        completion: PhyBluetoothTxPowerCompletion,
    ) -> Result<(), PhyBluetoothTxPowerTransitionError> {
        self.step = match (self.step, completion) {
            (
                PhyBluetoothTxPowerStep::PrepareI2cControlRestore,
                PhyBluetoothTxPowerCompletion::I2cControl(
                    oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlCompletion::RestorePrepared,
                ),
            ) => PhyBluetoothTxPowerStep::ConfigureI2cControl,
            (
                PhyBluetoothTxPowerStep::ConfigureI2cControl,
                PhyBluetoothTxPowerCompletion::I2cControl(
                    oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlCompletion::CalibrationConfigured,
                ),
            ) => PhyBluetoothTxPowerStep::Prepare,
            (PhyBluetoothTxPowerStep::Prepare, PhyBluetoothTxPowerCompletion::Prepare(result)) => {
                match result {
                    Ok(()) => PhyBluetoothTxPowerStep::ForcePowerPath,
                    Err(fault) => {
                        self.cleanup(PhyBluetoothTxPowerTerminal::Failed(
                            PhyBluetoothTxPowerFailure::Calibration(fault),
                        ));
                        return Ok(());
                    }
                }
            }
            (PhyBluetoothTxPowerStep::ForcePowerPath, completion) => self.force_next(
                completion,
                ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First),
                    u16::from(crate::analog::pbus::BLUETOOTH_POWER_PATH) + 0x1c0,
                ),
                PhyBluetoothTxPowerStep::ForceRxPath,
            )?,
            (PhyBluetoothTxPowerStep::ForceRxPath, completion) => self.force_next(
                completion,
                ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
                PhyBluetoothTxPowerStep::ReadForcedPath,
            )?,
            (
                PhyBluetoothTxPowerStep::ReadForcedPath,
                PhyBluetoothTxPowerCompletion::PbusRead {
                    point: FORCED_PATH,
                    value,
                },
            ) => PhyBluetoothTxPowerStep::RestoreForcedPath { value },
            (PhyBluetoothTxPowerStep::RestoreForcedPath { value }, completion) => self.force_next(
                completion,
                ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), value | 2),
                PhyBluetoothTxPowerStep::ForceTxPath,
            )?,
            (PhyBluetoothTxPowerStep::ForceTxPath, completion) => self.force_next(
                completion,
                ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second),
                    u16::from(crate::analog::pbus::BLUETOOTH_TX_PATH) << 3,
                ),
                PhyBluetoothTxPowerStep::ProgramDco(0),
            )?,
            (PhyBluetoothTxPowerStep::ProgramDco(index), completion) => self.force_next(
                completion,
                bluetooth_dco_transaction(self.parameters.dco, index),
                if index == 3 {
                    PhyBluetoothTxPowerStep::Calibration
                } else {
                    // Below 3 here: no wrap.
                    PhyBluetoothTxPowerStep::ProgramDco(index.wrapping_add(1))
                },
            )?,
            (
                PhyBluetoothTxPowerStep::Calibration,
                PhyBluetoothTxPowerCompletion::Calibration(result),
            ) => {
                self.cleanup(match result {
                    Ok(outcome) => PhyBluetoothTxPowerTerminal::Complete(outcome),
                    Err(fault) => PhyBluetoothTxPowerTerminal::Failed(
                        PhyBluetoothTxPowerFailure::Calibration(fault),
                    ),
                });
                return Ok(());
            }
            (
                PhyBluetoothTxPowerStep::RestoreI2cControl(terminal),
                PhyBluetoothTxPowerCompletion::I2cControl(
                    oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlCompletion::Restored,
                ),
            ) => PhyBluetoothTxPowerStep::Cleanup(terminal),
            // The body's fault is kept over the take-down's.
            (
                PhyBluetoothTxPowerStep::Cleanup(terminal),
                PhyBluetoothTxPowerCompletion::Cleanup(fault),
            ) => match (terminal, fault) {
                (PhyBluetoothTxPowerTerminal::Failed(failure), _) => {
                    PhyBluetoothTxPowerStep::Failed(failure)
                }
                (PhyBluetoothTxPowerTerminal::Complete(_), Some(fault)) => {
                    PhyBluetoothTxPowerStep::Failed(PhyBluetoothTxPowerFailure::Calibration(fault))
                }
                (PhyBluetoothTxPowerTerminal::Complete(calibration), None) => {
                    PhyBluetoothTxPowerStep::Complete(calibration)
                }
            },
            (PhyBluetoothTxPowerStep::Complete(_) | PhyBluetoothTxPowerStep::Failed(_), _) => {
                return Err(PhyBluetoothTxPowerTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyBluetoothTxPowerTransitionError::WrongCompletion),
        };
        Ok(())
    }

    fn force_next(
        &mut self,
        completion: PhyBluetoothTxPowerCompletion,
        expected: crate::analog::pbus::ForceTest,
        next: PhyBluetoothTxPowerStep,
    ) -> Result<PhyBluetoothTxPowerStep, PhyBluetoothTxPowerTransitionError> {
        match completion {
            PhyBluetoothTxPowerCompletion::PbusCompleted(transaction)
                if transaction == expected =>
            {
                Ok(next)
            }
            PhyBluetoothTxPowerCompletion::PbusTimedOut(transaction) if transaction == expected => {
                self.cleanup(PhyBluetoothTxPowerTerminal::Failed(
                    PhyBluetoothTxPowerFailure::PbusTimedOut(transaction),
                ));
                Ok(self.step)
            }
            _ => Err(PhyBluetoothTxPowerTransitionError::WrongCompletion),
        }
    }
}

/// Complete semantic inputs of archive `phy_bt_tx_gain_init`.
///
/// The values are grouped by the Rust transitions which consume them; no
/// field represents an offset in the vendor parameter image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyBluetoothTxGainInitParameters {
    pub capacitance: [u8; 6],
    pub tx_power: PhyBluetoothTxPowerParameters,
    pub tx_dc_pwdet: crate::tx::dc_power_detector::PhyTxDcPwdetParameters,
    pub gain: PhyBluetoothTxGainParameters,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyBluetoothTxGainInitOutcome {
    pub dco: [[u16; 4]; 3],
    pub tx_power: PhyBluetoothTxPowerOutcome,
    pub gain: PhyBluetoothTxGainImage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyBluetoothTxGainInitFailure {
    /// The direct frequency; the record keeps
    /// [`crate::record::WaitSite::BluetoothTxGainFrequency`].
    Rfpll(crate::fault::PhyFault),
    /// Channel six's TX capacitance; the record keeps
    /// [`crate::record::WaitSite::TxCalibrationField`].
    TxCap(crate::fault::PhyFault),
    /// The TX DC offset; the record keeps
    /// [`crate::record::WaitSite::TxDcOffset`].
    TxDc(crate::fault::PhyFault),
    TxPower(PhyBluetoothTxPowerFailure),
    /// The TX DC through the power detector; the record keeps
    /// [`crate::record::WaitSite::TxDcPowerDetector`] or its search's.
    TxDcPwdet(crate::fault::PhyFault),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyBluetoothTxGainInitAction {
    /// The table frequency, whole: its driver runs
    /// [`crate::analog::rfpll::set_table_frequency`].
    Rfpll(crate::analog::rfpll::TableFrequency),
    /// Channel six's TX capacitance, whole: its driver runs
    /// [`crate::tx::power::bluetooth_tx_cap`].
    TxCap([u8; 6]),
    /// The TX DC offset in its Bluetooth graph, whole: its driver runs
    /// [`crate::tx::dc_offset::tx_dc`].
    TxDc,
    TxPower(PhyBluetoothTxPowerAction),
    /// The TX DC through the power detector in its Bluetooth use, whole,
    /// the restore slot's fields around it: its driver runs
    /// [`crate::tx::dc_power_detector::tx_dc_pwdet`].
    TxDcPwdet {
        parameters: crate::tx::dc_power_detector::PhyTxDcPwdetParameters,
    },
    /// The force or the release of the gain child's
    /// `phy_force_txrx_off_new` pair, whole.
    ForceTxRx(crate::analog::pbus::ForceTxRx),
    Publish(PhyBluetoothTxGainPublication),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyBluetoothTxGainInitCompletion {
    Rfpll(Result<(), crate::fault::PhyFault>),
    TxCap(Result<(), crate::fault::PhyFault>),
    /// The TX DC's three Bluetooth rows (24 bytes, by value: a completion
    /// of this step's machine).
    TxDc(Result<[[u16; 4]; 3], crate::fault::PhyFault>),
    TxPower(PhyBluetoothTxPowerCompletion),
    TxDcPwdet(Result<crate::tx::dc_power_detector::PhyTxDcPwdetOutcome, crate::fault::PhyFault>),
    TxRxForced(crate::analog::pbus::ForceTxRx),
    Published(PhyBluetoothTxGainPublication),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyBluetoothTxGainInitLocalStep {
    StateAdvanced,
    External(PhyBluetoothTxGainInitAction),
    Complete(PhyBluetoothTxGainInitOutcome),
    Failed(PhyBluetoothTxGainInitFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyBluetoothTxGainInitTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyBluetoothTxGainInitStep {
    Rfpll,
    TxCap,
    TxDc,
    TxPower(PhyBluetoothTxPowerTransition),
    TxDcPwdet,
    Gain(PhyBluetoothTxGainChild),
    Complete(PhyBluetoothTxGainInitOutcome),
    Failed(PhyBluetoothTxGainInitFailure),
}

/// Exact source-owned parent for archive `phy_bt_tx_gain_init`.
///
/// Vendor flag checks remain semantic: retained TX-DC and TX-power results
/// skip their respective expensive children, while RFPLL selection,
/// channel-six TX-cap publication, shared PWDET adjustment and gain-table
/// publication still run in the recovered parent order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyBluetoothTxGainInitTransition {
    parameters: PhyBluetoothTxGainInitParameters,
    /// Force-TX/RX nesting count held by the caller of the gain child.
    depth: crate::analog::pbus::PhyForceTxRxDepth,
    step: PhyBluetoothTxGainInitStep,
    dco: [[u16; 4]; 3],
    power: Option<PhyBluetoothTxPowerOutcome>,
    gain: PhyBluetoothTxGainParameters,
}

impl PhyBluetoothTxGainInitTransition {
    /// The step after the TX chain, whose places it reads: the
    /// capacitance, the TX power's reference codes and final attenuation,
    /// the TX DC's first row and the TX IQ's configuration word. Its own
    /// results start from the vendor's initial data (zero) and stay its
    /// own: nothing reads them after the step.
    pub(crate) fn after_chain(
        tx: &crate::tx::chain::TxResults,
        _done: crate::tx::chain::TxChainDone,
        depth: crate::analog::pbus::PhyForceTxRxDepth,
    ) -> Self {
        Self::new(
            PhyBluetoothTxGainInitParameters {
                capacitance: tx.capacitance().capacitance,
                tx_power: PhyBluetoothTxPowerParameters {
                    calibration: crate::tx::power::PhyTxPowerParameters {
                        environment: crate::tx::calibration::PhyTxCalibrationParameters {
                            dco: tx.dc().first_row(),
                        },
                        capacitance: tx.capacitance().capacitance,
                        initial_attenuation: tx.power().final_attenuation,
                        reference_codes: tx.power().reference_codes,
                    },
                    dco: [0; 4],
                },
                tx_dc_pwdet: crate::tx::dc_power_detector::PhyTxDcPwdetParameters {
                    dco: [[0; 4]; 3],
                },
                gain: PhyBluetoothTxGainParameters {
                    seed: [0; 6],
                    config: tx.iq().coefficient[0],
                    calibration_curve: [0; 3],
                    correction: 0,
                    // SOURCE: the vendor's Bluetooth gain base, 0 in the
                    // initial data (oer-notes/research/620-step2-2026-12-07.md).
                    base: 0,
                },
            },
            depth,
        )
    }

    /// `depth` is the force-TX/RX nesting count held when the vendor
    /// `phy_bt_set_tx_gain_new` child brackets its publication.
    pub const fn new(
        parameters: PhyBluetoothTxGainInitParameters,
        depth: crate::analog::pbus::PhyForceTxRxDepth,
    ) -> Self {
        Self {
            depth,
            step: PhyBluetoothTxGainInitStep::Rfpll,
            dco: parameters.tx_dc_pwdet.dco,
            power: None,
            gain: parameters.gain,
            parameters,
        }
    }

    fn tx_power_transition(&self) -> PhyBluetoothTxPowerTransition {
        let mut parameters = self.parameters.tx_power;
        parameters.dco = self.dco[0];
        PhyBluetoothTxPowerTransition::new(parameters)
    }

    fn tx_dc_pwdet_parameters(&self) -> crate::tx::dc_power_detector::PhyTxDcPwdetParameters {
        let mut parameters = self.parameters.tx_dc_pwdet;
        parameters.dco = self.dco;
        parameters
    }

    pub fn step_local(
        &mut self,
    ) -> Result<PhyBluetoothTxGainInitLocalStep, PhyBluetoothTxGainInitTransitionError> {
        let local = match self.step {
            PhyBluetoothTxGainInitStep::Rfpll => PhyBluetoothTxGainInitLocalStep::External(
                // SOURCE: libphy `phy_bt_tx_gain_init`'s
                // `phy_set_channel_rfpll_freq_new(0x985, …, 0)`: a frequency
                // of the table, its switch and no capacitor search
                // (tasks/648 row 5).
                PhyBluetoothTxGainInitAction::Rfpll(crate::analog::rfpll::table_frequency!(0x985)),
            ),
            PhyBluetoothTxGainInitStep::TxCap => PhyBluetoothTxGainInitLocalStep::External(
                PhyBluetoothTxGainInitAction::TxCap(self.parameters.capacitance),
            ),
            PhyBluetoothTxGainInitStep::TxDc => {
                PhyBluetoothTxGainInitLocalStep::External(PhyBluetoothTxGainInitAction::TxDc)
            }
            PhyBluetoothTxGainInitStep::TxPower(transition) => match transition.action() {
                PhyBluetoothTxPowerAction::Complete(outcome) => {
                    self.gain.calibration_curve = [
                        outcome.power_curve[0] as u8,
                        outcome.power_curve[1] as u8,
                        outcome.power_curve[2] as u8,
                    ];
                    self.gain.correction = outcome.power_adjustment;
                    self.power = Some(outcome);
                    self.step = PhyBluetoothTxGainInitStep::TxDcPwdet;
                    PhyBluetoothTxGainInitLocalStep::StateAdvanced
                }
                PhyBluetoothTxPowerAction::Failed(failure) => {
                    self.step = PhyBluetoothTxGainInitStep::Failed(
                        PhyBluetoothTxGainInitFailure::TxPower(failure),
                    );
                    PhyBluetoothTxGainInitLocalStep::StateAdvanced
                }
                action => PhyBluetoothTxGainInitLocalStep::External(
                    PhyBluetoothTxGainInitAction::TxPower(action),
                ),
            },
            PhyBluetoothTxGainInitStep::TxDcPwdet => {
                PhyBluetoothTxGainInitLocalStep::External(PhyBluetoothTxGainInitAction::TxDcPwdet {
                    parameters: self.tx_dc_pwdet_parameters(),
                })
            }
            PhyBluetoothTxGainInitStep::Gain(child) => match child.action() {
                PhyBluetoothTxGainChildAction::Complete => {
                    let power = self
                        .power
                        .ok_or(PhyBluetoothTxGainInitTransitionError::WrongCompletion)?;
                    self.step =
                        PhyBluetoothTxGainInitStep::Complete(PhyBluetoothTxGainInitOutcome {
                            dco: self.dco,
                            tx_power: power,
                            gain: child.publication().image(),
                        });
                    PhyBluetoothTxGainInitLocalStep::StateAdvanced
                }
                PhyBluetoothTxGainChildAction::Publish(publication) => {
                    PhyBluetoothTxGainInitLocalStep::External(
                        PhyBluetoothTxGainInitAction::Publish(publication),
                    )
                }
                PhyBluetoothTxGainChildAction::ForceTxRx(action) => {
                    PhyBluetoothTxGainInitLocalStep::External(
                        PhyBluetoothTxGainInitAction::ForceTxRx(action),
                    )
                }
            },
            PhyBluetoothTxGainInitStep::Complete(outcome) => {
                PhyBluetoothTxGainInitLocalStep::Complete(outcome)
            }
            PhyBluetoothTxGainInitStep::Failed(failure) => {
                PhyBluetoothTxGainInitLocalStep::Failed(failure)
            }
        };
        Ok(local)
    }

    pub fn advance_external(
        &mut self,
        completion: PhyBluetoothTxGainInitCompletion,
    ) -> Result<(), PhyBluetoothTxGainInitTransitionError> {
        self.step = match (self.step, completion) {
            (
                PhyBluetoothTxGainInitStep::Rfpll,
                PhyBluetoothTxGainInitCompletion::Rfpll(result),
            ) => match result {
                Ok(_) => PhyBluetoothTxGainInitStep::TxCap,
                Err(fault) => {
                    PhyBluetoothTxGainInitStep::Failed(PhyBluetoothTxGainInitFailure::Rfpll(fault))
                }
            },
            (
                PhyBluetoothTxGainInitStep::TxCap,
                PhyBluetoothTxGainInitCompletion::TxCap(result),
            ) => match result {
                Ok(()) => PhyBluetoothTxGainInitStep::TxDc,
                Err(fault) => {
                    PhyBluetoothTxGainInitStep::Failed(PhyBluetoothTxGainInitFailure::TxCap(fault))
                }
            },
            (PhyBluetoothTxGainInitStep::TxDc, PhyBluetoothTxGainInitCompletion::TxDc(result)) => {
                match result {
                    Ok(rows) => {
                        self.dco = rows;
                        PhyBluetoothTxGainInitStep::TxPower(self.tx_power_transition())
                    }
                    Err(fault) => PhyBluetoothTxGainInitStep::Failed(
                        PhyBluetoothTxGainInitFailure::TxDc(fault),
                    ),
                }
            }
            (
                PhyBluetoothTxGainInitStep::TxPower(mut transition),
                PhyBluetoothTxGainInitCompletion::TxPower(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyBluetoothTxGainInitTransitionError::WrongCompletion)?;
                PhyBluetoothTxGainInitStep::TxPower(transition)
            }
            (
                PhyBluetoothTxGainInitStep::TxDcPwdet,
                PhyBluetoothTxGainInitCompletion::TxDcPwdet(result),
            ) => match result {
                Ok(outcome) => {
                    self.dco = outcome.dco;
                    self.gain.seed = crate::channel::packed_seed(&self.dco);
                    let publication =
                        PhyBluetoothTxGainPublication::new(calculate_bluetooth_tx_gain(self.gain));
                    PhyBluetoothTxGainInitStep::Gain(PhyBluetoothTxGainChild::new(
                        publication,
                        self.depth,
                    ))
                }
                Err(fault) => PhyBluetoothTxGainInitStep::Failed(
                    PhyBluetoothTxGainInitFailure::TxDcPwdet(fault),
                ),
            },
            (
                PhyBluetoothTxGainInitStep::Gain(mut child),
                PhyBluetoothTxGainInitCompletion::Published(published),
            ) => {
                child.advance(PhyBluetoothTxGainChildCompletion::Published(published))?;
                PhyBluetoothTxGainInitStep::Gain(child)
            }
            (
                PhyBluetoothTxGainInitStep::Gain(mut child),
                PhyBluetoothTxGainInitCompletion::TxRxForced(force),
            ) => {
                child.advance(PhyBluetoothTxGainChildCompletion::TxRxForced(force))?;
                PhyBluetoothTxGainInitStep::Gain(child)
            }
            (
                PhyBluetoothTxGainInitStep::Complete(_) | PhyBluetoothTxGainInitStep::Failed(_),
                _,
            ) => return Err(PhyBluetoothTxGainInitTransitionError::AlreadyComplete),
            _ => return Err(PhyBluetoothTxGainInitTransitionError::WrongCompletion),
        };
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyBluetoothExternalBindingError {
    UnsupportedAction,
    IncompleteTransaction,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyBluetoothI2cAction {
    StartCommand,
    AwaitCompletionEdge,
    Complete,
}

/// Non-cloneable owner of one PAC-owned Bluetooth TX-power I²C transaction.
#[derive(Debug, Eq, PartialEq)]
pub struct PhyBluetoothI2cBinding {
    transaction: oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlTransaction,
}

impl PhyBluetoothI2cBinding {
    pub const fn new(
        operation: oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlOperation,
    ) -> Self {
        Self {
            transaction:
                oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlTransaction::new(
                    operation,
                ),
        }
    }

    pub const fn action(&self) -> PhyBluetoothI2cAction {
        match self.transaction.action() {
            oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlAction::StartCommand => {
                PhyBluetoothI2cAction::StartCommand
            }
            oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlAction::AwaitCompletionEdge => {
                PhyBluetoothI2cAction::AwaitCompletionEdge
            }
            oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlAction::Complete(_) => {
                PhyBluetoothI2cAction::Complete
            }
        }
    }

    pub fn start_target(
        &mut self,
        platform: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    ) -> Result<(), crate::calibration::cold::PhyColdI2cError> {
        oer_chips_esp32s31_hal::radio::phy::i2c::start_bluetooth_tx_power_control(
            &mut self.transaction,
            platform,
        )
        .map_err(|error| match error {
            oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlError::BusyAtStart => {
                crate::calibration::cold::PhyColdI2cError::BusyAtStart
            }
            _ => crate::calibration::cold::PhyColdI2cError::WrongEdge,
        })
    }

    pub fn observe_target_edge(
        &mut self,
        platform: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    ) -> Result<
        crate::calibration::cold::PhyColdI2cObservation,
        crate::calibration::cold::PhyColdI2cError,
    > {
        oer_chips_esp32s31_hal::radio::phy::i2c::observe_bluetooth_tx_power_control(
            &mut self.transaction,
            platform,
        )
        .map(|observation| match observation {
            oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlObservation::StillPending => {
                crate::calibration::cold::PhyColdI2cObservation::StillPending
            }
            oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlObservation::EdgeConsumed => {
                crate::calibration::cold::PhyColdI2cObservation::EdgeConsumed
            }
        })
        .map_err(|_| crate::calibration::cold::PhyColdI2cError::WrongEdge)
    }

    pub fn into_completion(
        self,
    ) -> Result<PhyBluetoothTxPowerCompletion, PhyBluetoothExternalBindingError> {
        let oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlAction::Complete(
            completion,
        ) = self.transaction.action()
        else {
            return Err(PhyBluetoothExternalBindingError::IncompleteTransaction);
        };
        Ok(PhyBluetoothTxPowerCompletion::I2cControl(completion))
    }
}

/// The force test of the Bluetooth power parent: its command, and the
/// parent's two inputs, done or its wait run out.
#[derive(Debug, Eq, PartialEq)]
pub struct PhyBluetoothPbusBinding {
    transaction: crate::analog::pbus::ForceTest,
}

impl PhyBluetoothPbusBinding {
    pub const fn new(transaction: crate::analog::pbus::ForceTest) -> Self {
        Self { transaction }
    }
}

impl crate::analog::pbus::ParentForceTest for PhyBluetoothPbusBinding {
    type Completion = PhyBluetoothTxPowerCompletion;

    fn command(&self) -> crate::analog::pbus::ForceTest {
        self.transaction
    }

    fn completed(self) -> PhyBluetoothTxPowerCompletion {
        PhyBluetoothTxPowerCompletion::PbusCompleted(self.transaction)
    }

    fn timed_out(self) -> PhyBluetoothTxPowerCompletion {
        PhyBluetoothTxPowerCompletion::PbusTimedOut(self.transaction)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct PhyBluetoothPbusReadBinding {
    point: crate::analog::pbus::PbusPoint,
}

impl PhyBluetoothPbusReadBinding {
    pub const fn new(point: crate::analog::pbus::PbusPoint) -> Self {
        Self { point }
    }

    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    ) -> PhyBluetoothTxPowerCompletion {
        PhyBluetoothTxPowerCompletion::PbusRead {
            point: self.point,
            value: oer_chips_esp32s31_hal::radio::phy::pbus::read_result(registers, self.point),
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum PhyBluetoothTxPowerExternalBinding {
    I2c(PhyBluetoothI2cBinding),
    Prepare(crate::tx::calibration::PhyTxCalibrationParameters),
    Cleanup,
    Pbus(PhyBluetoothPbusBinding),
    ReadPbus(PhyBluetoothPbusReadBinding),
    Calibration {
        parameters: crate::tx::power::PhyTxPowerParameters,
    },
}

impl PhyBluetoothTxPowerExternalBinding {
    pub fn lower(
        action: PhyBluetoothTxPowerAction,
    ) -> Result<Self, PhyBluetoothExternalBindingError> {
        match action {
            PhyBluetoothTxPowerAction::I2cControl(operation) => {
                Ok(Self::I2c(PhyBluetoothI2cBinding::new(operation)))
            }
            PhyBluetoothTxPowerAction::Prepare(parameters) => Ok(Self::Prepare(parameters)),
            PhyBluetoothTxPowerAction::Cleanup => Ok(Self::Cleanup),
            PhyBluetoothTxPowerAction::ForcePbus(transaction) => {
                Ok(Self::Pbus(PhyBluetoothPbusBinding::new(transaction)))
            }
            PhyBluetoothTxPowerAction::ReadPbus(point) => {
                Ok(Self::ReadPbus(PhyBluetoothPbusReadBinding::new(point)))
            }
            PhyBluetoothTxPowerAction::Calibration { parameters } => {
                Ok(Self::Calibration { parameters })
            }
            PhyBluetoothTxPowerAction::Complete(_) | PhyBluetoothTxPowerAction::Failed(_) => {
                Err(PhyBluetoothExternalBindingError::UnsupportedAction)
            }
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct PhyBluetoothTxGainPublicationBinding {
    publication: PhyBluetoothTxGainPublication,
}

impl PhyBluetoothTxGainPublicationBinding {
    pub const fn new(publication: PhyBluetoothTxGainPublication) -> Self {
        Self { publication }
    }

    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    ) -> PhyBluetoothTxGainInitCompletion {
        self.publication.execute_target(registers);
        PhyBluetoothTxGainInitCompletion::Published(self.publication)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum PhyBluetoothTxGainInitExternalBinding {
    Rfpll(crate::analog::rfpll::TableFrequency),
    TxCap([u8; 6]),
    TxDc,
    TxPower(PhyBluetoothTxPowerExternalBinding),
    TxDcPwdet {
        parameters: crate::tx::dc_power_detector::PhyTxDcPwdetParameters,
    },
    /// The force or the release of TX/RX, whole: its driver runs
    /// [`crate::analog::pbus::force_txrx`].
    ForceTxRx(crate::analog::pbus::ForceTxRx),
    Publish(PhyBluetoothTxGainPublicationBinding),
}

impl PhyBluetoothTxGainInitExternalBinding {
    pub fn lower(
        action: PhyBluetoothTxGainInitAction,
    ) -> Result<Self, PhyBluetoothExternalBindingError> {
        match action {
            PhyBluetoothTxGainInitAction::Rfpll(request) => Ok(Self::Rfpll(request)),
            PhyBluetoothTxGainInitAction::TxCap(capacitance) => Ok(Self::TxCap(capacitance)),
            PhyBluetoothTxGainInitAction::TxDc => Ok(Self::TxDc),
            PhyBluetoothTxGainInitAction::TxPower(action) => {
                PhyBluetoothTxPowerExternalBinding::lower(action).map(Self::TxPower)
            }
            PhyBluetoothTxGainInitAction::TxDcPwdet { parameters } => {
                Ok(Self::TxDcPwdet { parameters })
            }
            PhyBluetoothTxGainInitAction::ForceTxRx(force) => Ok(Self::ForceTxRx(force)),
            PhyBluetoothTxGainInitAction::Publish(publication) => Ok(Self::Publish(
                PhyBluetoothTxGainPublicationBinding::new(publication),
            )),
        }
    }
}

#[cfg(test)]
mod tests;
