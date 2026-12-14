//! `phy_bt_tx_gain_init`, whole, as one procedure: its calls in the
//! vendor's order, each a procedure or a HAL operation, its values locals
//! of the text. Its TX power, `phy_bt_tx_pwctrl_init`, runs inside one
//! level: the analog control's restore prepared and its calibration
//! configured, the TX calibration's environment entered; the control
//! restored and the environment left at its end, in the vendor's order.
//! The step's results are its own: nothing reads them after it.
//!
//! SOURCE: pinned libphy `phy_bt_tx_gain_init`, `phy_bt_tx_pwctrl_init`,
//! `phy_bt_set_tx_gain_new` (Blobray `function-records`); the order is
//! the machine's it replaces, block for block against the vendor
//! (`cargo vendor-run registration`).

use core::marker::PhantomData;

use oer_chips_esp32s31_hal::{
    radio::phy::i2c::{
        BluetoothTxPowerControlOperation as Control, run_bluetooth_tx_power_control,
    },
    system::owner::SharedPhyContext,
};

use super::{PhyTargetPortError, TargetCompleter, Timer};
use crate::{
    analog::pbus::{
        BLUETOOTH_POWER_PATH, BLUETOOTH_TX_PATH, ForceTest, PbusPath, PbusPoint, PhyForceTxRxDepth,
        Selector, force, force_txrx,
    },
    calibration::bluetooth::{
        PhyBluetoothTxGainInitFailure, PhyBluetoothTxGainParameters, PhyBluetoothTxPowerFailure,
        PhyBluetoothTxPowerOutcome, calculate_bluetooth_tx_gain,
    },
    executor::wait::{PhyShortDelay, Polled, poll::observed},
    fault::PhyFault,
    record::{PhyRecord, WaitSite},
    scope::{Level, within_waiting},
    state::PhyState,
    tx::{
        calibration::{PhyTxCalibrationParameters, enter_tx_calibration, exit_tx_calibration},
        dc_offset::{PhyTxDcMode, TxDc, tx_dc},
        dc_power_detector::PhyTxDcPwdetMode,
        power::{
            PhyTxPowerMode, PhyTxPowerOutcome, PhyTxPowerParameters, bluetooth_tx_cap, tx_power,
        },
        sar::Unwatched,
    },
};

/// The path the TX power calibration reads and forces again.
const FORCED_PATH: PbusPoint = PbusPoint::new(Selector::Bb, PbusPath::First);

/// `phy_bt_tx_gain_init`, whole, after the TX chain whose places it reads
/// (`_done`): the table frequency, channel six's TX capacitance, the TX DC,
/// the TX power, the TX DC through the power detector and the gain image,
/// published between the force-TX/RX pair its nesting `depth` asks for.
/// The radio's failure is the inner answer, with its site in the record;
/// the port's the outer.
pub(super) async fn bluetooth_tx_gain_init<D, T, R>(
    completer: &TargetCompleter<'_, D, T>,
    registers: &mut R,
    state: &mut PhyState,
    _done: crate::tx::chain::TxChainDone,
    depth: PhyForceTxRxDepth,
) -> Result<Result<(), PhyBluetoothTxGainInitFailure>, PhyTargetPortError>
where
    D: PhyShortDelay,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
    R: SharedPhyContext,
{
    use PhyBluetoothTxGainInitFailure as Failure;
    let timer = completer.timer;
    // The byte the registration's analog I2C configuration wrote into the
    // four Bluetooth TX-power control registers: what their level writes
    // back at its end.
    let registration = state
        .rf_init_parameter_snapshot()
        .filter_dcap()
        .bluetooth_tx_power_control();
    let (tx, record) = state.tx_results_and_record();
    let capacitance = tx.capacitance().capacitance;
    let power = PhyTxPowerParameters {
        environment: PhyTxCalibrationParameters {
            dco: tx.dc().first_row(),
        },
        capacitance,
        initial_attenuation: tx.power().final_attenuation,
        reference_codes: tx.power().reference_codes,
    };
    let config = tx.iq().coefficient[0];

    // SOURCE: libphy `phy_bt_tx_gain_init`'s
    // `phy_set_channel_rfpll_freq_new(0x985, …, 0)`: a frequency of the
    // table, its switch and no capacitor search (tasks/648 row 5).
    if let Err(fault) = crate::analog::rfpll::set_table_frequency::<D, _>(
        timer,
        registers,
        crate::analog::rfpll::table_frequency!(0x985),
        record,
        WaitSite::BluetoothTxGainFrequency,
    ) {
        return Ok(Err(Failure::Rfpll(fault)));
    }
    if let Err(fault) = bluetooth_tx_cap(timer, registers, capacitance, record) {
        return Ok(Err(Failure::TxCap(fault)));
    }
    // COPY: the three Bluetooth rows (24 bytes) out of this frame's place,
    // the step's own: nothing reads them after it.
    let mut dc = TxDc::UNMEASURED;
    let rows = match tx_dc::<D, _>(
        timer,
        registers,
        PhyTxDcMode::Bluetooth,
        &mut dc,
        record,
        WaitSite::TxDcOffset,
    ) {
        Ok(written) => written.place().power_detector_rows(),
        Err(fault) => return Ok(Err(Failure::TxDc(fault))),
    };
    let power =
        match bluetooth_tx_power::<D, _, _>(timer, registers, record, power, registration, rows[0])
            .await?
        {
            Ok(power) => power,
            Err(failure) => return Ok(Err(Failure::TxPower(failure))),
        };
    // COPY: the rows into this frame's place and out of it again (24 bytes
    // each way), the step's own.
    let mut place = TxDc::with_power_detector_rows(rows);
    if let Err(fault) = super::calibration::tx_dc_pwdet::<D, _, _>(
        timer,
        registers,
        &mut place,
        PhyTxDcPwdetMode::Bluetooth,
        &mut Unwatched,
        record,
    ) {
        return Ok(Err(Failure::TxDcPwdet(fault)));
    }
    let rows = place.power_detector_rows();
    let image = calculate_bluetooth_tx_gain(PhyBluetoothTxGainParameters {
        seed: crate::channel::packed_seed(&rows),
        config,
        calibration_curve: power.power_curve.map(|point| point as u8),
        correction: power.power_adjustment,
        // SOURCE: the vendor's Bluetooth gain base, 0 in the initial data
        // (oer-notes/research/620-step2-2026-12-07.md).
        base: 0,
    });
    publish_gain::<D, _, _>(timer, registers, &image, depth);
    Ok(Ok(()))
}

/// `phy_bt_set_tx_gain_new` after its calculation: the gain memory
/// between a `phy_force_txrx_off_new` pair entered at `depth`; the grant
/// callbacks around the pair are empty on this target.
pub(super) fn publish_gain<D, K, R>(
    timer: &K,
    registers: &mut R,
    image: &crate::calibration::bluetooth::PhyBluetoothTxGainImage,
    depth: PhyForceTxRxDepth,
) where
    D: PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: SharedPhyContext,
{
    if let Some(enter) = depth.enter() {
        force_txrx::<D, _>(timer, registers, enter);
    }
    crate::hardware::publish_bluetooth_tx_gain_memory(registers, image);
    if let Some(leave) = depth.leave() {
        force_txrx::<D, _>(timer, registers, leave);
    }
}

/// What the TX power's level can meet: the analog control's refusal (the
/// port's) or the environment's fault (the radio's).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BluetoothTxPowerFault {
    Port(PhyTargetPortError),
    Radio(PhyFault),
}

/// How the TX power's body ends early.
enum Stop {
    Port(PhyTargetPortError),
    Failure(PhyBluetoothTxPowerFailure),
}

impl From<BluetoothTxPowerFault> for Stop {
    fn from(fault: BluetoothTxPowerFault) -> Self {
        match fault {
            BluetoothTxPowerFault::Port(error) => Self::Port(error),
            BluetoothTxPowerFault::Radio(fault) => {
                Self::Failure(PhyBluetoothTxPowerFailure::Calibration(fault))
            }
        }
    }
}

/// The TX power's level: the analog control's calibration configured, then
/// the TX calibration's environment entered; taken down by the control
/// written back to the registration's value, then the environment's exit,
/// the vendor's order. The vendor reads the control's first low and high
/// bytes at the set-up to write them back; ours writes the value the
/// registration's analog I2C configuration wrote there (`registration`),
/// which they hold whenever this level is made (tasks/681).
pub struct BluetoothTxPowerLevel<'a, D, K: ?Sized, R> {
    pub(super) timer: &'a K,
    pub(super) registers: &'a mut R,
    pub(super) record: &'a mut PhyRecord,
    pub(super) environment: PhyTxCalibrationParameters,
    /// The registration's value of the four control registers.
    pub(super) registration: u8,
    pub(super) short: PhantomData<D>,
}

impl<'a, D, K: ?Sized, R> BluetoothTxPowerLevel<'a, D, K, R> {
    /// The level over the PHY's `registers`, its environment
    /// `environment`, the control written back to `registration` at its
    /// end; not yet set up: [`crate::scope::within`] or its waiting form
    /// sets it up and takes it down. Its waits run on `timer`, kept in
    /// `record`.
    pub const fn new(
        timer: &'a K,
        registers: &'a mut R,
        record: &'a mut PhyRecord,
        environment: PhyTxCalibrationParameters,
        registration: u8,
    ) -> Self {
        Self {
            timer,
            registers,
            record,
            environment,
            registration,
            short: PhantomData,
        }
    }
}

impl<D, K, R> BluetoothTxPowerLevel<'_, D, K, R>
where
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: SharedPhyContext,
{
    /// One operation of the analog control, whole. Its polls, an observation
    /// settle each: the calibration's configuration and the write-back
    /// write two bytes and read and write two more (10 polls, 200 µs). A bus
    /// wait that ran out is its edge's timeout, the record keeping which
    /// byte.
    fn control(&mut self, operation: Control) -> Result<(), PhyTargetPortError> {
        run_bluetooth_tx_power_control(
            self.registers,
            operation,
            observed(self.timer, Polled::BusCommand),
        )
        .map_err(|fault| {
            self.record.exhausted(
                WaitSite::BluetoothTxPowerControl,
                crate::record::Transaction::AnalogBus(fault.address),
            );
            PhyTargetPortError::HardwareEdgeTimedOut
        })
    }

    /// One force test of the body, at the TX power's site.
    fn force(&mut self, command: ForceTest) -> Result<(), PhyBluetoothTxPowerFailure> {
        force(
            self.timer,
            self.registers,
            command,
            self.record,
            WaitSite::BluetoothTxPower,
        )
        .map_err(|_| PhyBluetoothTxPowerFailure::PbusTimedOut(command))
    }

    /// The body's paths before the TX power: the power path and the
    /// receive path forced, the forced path read and forced again, the TX
    /// path forced, then the four DC codes `dco`.
    ///
    /// # Errors
    ///
    /// The force test that ran out.
    pub fn force_paths(&mut self, dco: [u16; 4]) -> Result<(), PhyBluetoothTxPowerFailure> {
        self.force(ForceTest::new(
            PbusPoint::new(Selector::RftxB, PbusPath::First),
            u16::from(BLUETOOTH_POWER_PATH) + 0x1c0,
        ))?;
        self.force(ForceTest::new(
            PbusPoint::new(Selector::Bb, PbusPath::Second),
            0,
        ))?;
        let value =
            oer_chips_esp32s31_hal::radio::phy::pbus::read_result(self.registers, FORCED_PATH);
        self.force(ForceTest::new(FORCED_PATH, value | 2))?;
        self.force(ForceTest::new(
            PbusPoint::new(Selector::RftxA, PbusPath::Second),
            u16::from(BLUETOOTH_TX_PATH) << 3,
        ))?;
        for (point, code) in [
            PbusPoint::new(Selector::DcoA, PbusPath::First),
            PbusPoint::new(Selector::DcoB, PbusPath::First),
            PbusPoint::new(Selector::DcoA, PbusPath::Second),
            PbusPoint::new(Selector::DcoB, PbusPath::Second),
        ]
        .into_iter()
        .zip(dco)
        {
            self.force(ForceTest::new(point, code))?;
        }
        Ok(())
    }
}

impl<D, K, R> Level for BluetoothTxPowerLevel<'_, D, K, R>
where
    D: PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: SharedPhyContext,
{
    type Fault = BluetoothTxPowerFault;

    fn set_up(&mut self) -> Result<(), BluetoothTxPowerFault> {
        self.control(Control::ConfigureCalibration)
            .map_err(BluetoothTxPowerFault::Port)?;
        enter_tx_calibration(
            self.timer,
            self.registers,
            self.environment,
            self.record,
            WaitSite::TxCalibrationEnvironment,
        )
        .map_err(BluetoothTxPowerFault::Radio)
    }

    fn take_down(&mut self) -> Option<BluetoothTxPowerFault> {
        let control = self
            .control(Control::Restore {
                registration: self.registration,
            })
            .err()
            .map(BluetoothTxPowerFault::Port);
        let environment = exit_tx_calibration::<D, _>(
            self.timer,
            self.registers,
            self.record,
            WaitSite::TxCalibrationEnvironment,
        )
        .map(BluetoothTxPowerFault::Radio);
        control.or(environment)
    }
}

/// `phy_bt_tx_pwctrl_init`, whole, inside its level: the power path and
/// the receive path forced, the forced path read and forced again, the TX
/// path forced, the four DC codes `dco` programmed, and the TX power in
/// its Bluetooth mode. The body's failure is kept over the take-down's.
pub(super) async fn bluetooth_tx_power<D, K, R>(
    timer: &K,
    registers: &mut R,
    record: &mut PhyRecord,
    parameters: PhyTxPowerParameters,
    registration: u8,
    dco: [u16; 4],
) -> Result<Result<PhyBluetoothTxPowerOutcome, PhyBluetoothTxPowerFailure>, PhyTargetPortError>
where
    D: PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: SharedPhyContext,
{
    let level = BluetoothTxPowerLevel::<D, K, R> {
        timer,
        registers,
        record,
        environment: parameters.environment,
        registration,
        short: PhantomData,
    };
    let answer = within_waiting(
        level,
        async |level: &mut BluetoothTxPowerLevel<'_, D, K, R>| {
            level.force_paths(dco).map_err(Stop::Failure)?;
            let mut place = PhyTxPowerOutcome::UNMEASURED;
            tx_power::<D, _>(
                level.timer,
                level.registers,
                &parameters,
                PhyTxPowerMode::Bluetooth,
                &mut place,
                level.record,
                WaitSite::TxPower,
            )
            .map(|written| PhyBluetoothTxPowerOutcome::of(written.place()))
            .map_err(|fault| Stop::Failure(PhyBluetoothTxPowerFailure::Calibration(fault)))
        },
    )
    .await;
    match answer {
        Ok(outcome) => Ok(Ok(outcome)),
        Err(Stop::Failure(failure)) => Ok(Err(failure)),
        Err(Stop::Port(error)) => Err(error),
    }
}
