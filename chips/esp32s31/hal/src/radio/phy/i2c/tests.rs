use std::{cell::RefCell, collections::VecDeque, vec::Vec};

use crate::radio::phy::i2c::Placed;

use super::{
    BluetoothTxPowerControlAction, BluetoothTxPowerControlCompletion, BluetoothTxPowerControlError,
    BluetoothTxPowerControlI2cAccess, BluetoothTxPowerControlObservation,
    BluetoothTxPowerControlOperation, BluetoothTxPowerControlPrepareError,
    BluetoothTxPowerControlRegister, BluetoothTxPowerControlRestoreError,
    BluetoothTxPowerControlTransaction, UNCAPTURED_HIGH,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Operation {
    Read(BluetoothTxPowerControlRegister),
    Write(BluetoothTxPowerControlRegister, u8),
}

struct FakeI2c {
    restore: Option<(u8, Placed)>,
    reads: RefCell<VecDeque<u8>>,
    operations: Vec<Operation>,
    busy_starts: u8,
    temperature_unavailable: bool,
}

impl FakeI2c {
    fn new(reads: impl IntoIterator<Item = u8>) -> Self {
        Self {
            restore: None,
            reads: RefCell::new(reads.into_iter().collect()),
            operations: Vec::new(),
            busy_starts: 0,
            temperature_unavailable: false,
        }
    }

    fn accept_start(&mut self) -> Result<(), ()> {
        if self.busy_starts == 0 {
            Ok(())
        } else {
            self.busy_starts -= 1;
            Err(())
        }
    }
}

impl BluetoothTxPowerControlI2cAccess for FakeI2c {
    fn reserve_restore(&mut self) -> Result<(), BluetoothTxPowerControlPrepareError> {
        if self.temperature_unavailable {
            Err(BluetoothTxPowerControlPrepareError::TemperatureUnavailable)
        } else if self.restore.is_some() {
            Err(BluetoothTxPowerControlPrepareError::RestorePending)
        } else {
            self.restore = Some((0, UNCAPTURED_HIGH));
            Ok(())
        }
    }

    fn capture_low(&mut self, value: u8) -> Result<(), BluetoothTxPowerControlRestoreError> {
        let Some((_, high)) = self.restore else {
            return Err(BluetoothTxPowerControlRestoreError::RestoreNotPending);
        };
        self.restore = Some((value, high));
        Ok(())
    }

    fn capture_high(&mut self, value: Placed) -> Result<(), BluetoothTxPowerControlRestoreError> {
        let Some((low, _)) = self.restore else {
            return Err(BluetoothTxPowerControlRestoreError::RestoreNotPending);
        };
        self.restore = Some((low, value));
        Ok(())
    }

    fn restore_values(&self) -> Result<(u8, Placed), BluetoothTxPowerControlRestoreError> {
        self.restore
            .ok_or(BluetoothTxPowerControlRestoreError::RestoreNotPending)
    }

    fn finish_restore(&mut self) -> Result<(), BluetoothTxPowerControlRestoreError> {
        self.restore_values()?;
        self.restore = None;
        Ok(())
    }

    fn start_read(&mut self, register: BluetoothTxPowerControlRegister) -> Result<(), ()> {
        self.accept_start()?;
        self.operations.push(Operation::Read(register));
        Ok(())
    }

    fn start_write(
        &mut self,
        register: BluetoothTxPowerControlRegister,
        value: u8,
    ) -> Result<(), ()> {
        self.accept_start()?;
        self.operations.push(Operation::Write(register, value));
        Ok(())
    }

    fn observe_read(&self) -> Result<u8, ()> {
        self.reads.borrow_mut().pop_front().ok_or(())
    }

    fn observe_write(&self) -> Result<(), ()> {
        Ok(())
    }
}

fn drive(
    transaction: &mut BluetoothTxPowerControlTransaction,
    access: &mut FakeI2c,
) -> BluetoothTxPowerControlCompletion {
    for _ in 0..32 {
        match transaction.action() {
            BluetoothTxPowerControlAction::StartCommand => {
                transaction.start_with(access).unwrap();
            }
            BluetoothTxPowerControlAction::AwaitCompletionEdge => {
                assert_eq!(
                    transaction.observe_with(access).unwrap(),
                    BluetoothTxPowerControlObservation::EdgeConsumed
                );
            }
            BluetoothTxPowerControlAction::Complete(completion) => return completion,
        }
    }
    panic!("Bluetooth TX-power control transaction exceeded its finite plan")
}

#[test]
fn prepare_configure_and_restore_preserve_analog_order_and_snapshot() {
    let mut access = FakeI2c::new([0xa5, 0xd5]);
    let mut prepare =
        BluetoothTxPowerControlTransaction::new(BluetoothTxPowerControlOperation::PrepareRestore);
    assert_eq!(
        drive(&mut prepare, &mut access),
        BluetoothTxPowerControlCompletion::RestorePrepared
    );
    assert_eq!(
        access.restore.map(|(low, high)| (low, high.value())),
        Some((0xa5, 0x15))
    );

    access.operations.clear();
    *access.reads.borrow_mut() = [0xc0, 0x80].into_iter().collect();
    let mut configure = BluetoothTxPowerControlTransaction::new(
        BluetoothTxPowerControlOperation::ConfigureCalibration,
    );
    assert_eq!(
        drive(&mut configure, &mut access),
        BluetoothTxPowerControlCompletion::CalibrationConfigured
    );
    assert_eq!(
        access.operations,
        [
            Operation::Write(BluetoothTxPowerControlRegister::Low0, 2),
            Operation::Write(BluetoothTxPowerControlRegister::Low1, 2),
            Operation::Read(BluetoothTxPowerControlRegister::High0),
            Operation::Write(BluetoothTxPowerControlRegister::High0, 0xc2),
            Operation::Read(BluetoothTxPowerControlRegister::High1),
            Operation::Write(BluetoothTxPowerControlRegister::High1, 0x82),
        ]
    );

    access.operations.clear();
    *access.reads.borrow_mut() = [0xc0, 0x80].into_iter().collect();
    let mut restore =
        BluetoothTxPowerControlTransaction::new(BluetoothTxPowerControlOperation::Restore);
    assert_eq!(
        drive(&mut restore, &mut access),
        BluetoothTxPowerControlCompletion::Restored
    );
    assert_eq!(
        access.operations,
        [
            Operation::Write(BluetoothTxPowerControlRegister::Low0, 0xa5),
            Operation::Write(BluetoothTxPowerControlRegister::Low1, 0xa5),
            Operation::Read(BluetoothTxPowerControlRegister::High0),
            Operation::Write(BluetoothTxPowerControlRegister::High0, 0xd5),
            Operation::Read(BluetoothTxPowerControlRegister::High1),
            Operation::Write(BluetoothTxPowerControlRegister::High1, 0x95),
        ]
    );
    assert_eq!(access.restore, None);
}

#[test]
fn prepare_rejects_an_owned_restore_before_starting_i2c() {
    let mut access = FakeI2c::new([]);
    access.restore = Some((0, UNCAPTURED_HIGH));
    let mut transaction =
        BluetoothTxPowerControlTransaction::new(BluetoothTxPowerControlOperation::PrepareRestore);
    assert_eq!(
        transaction.start_with(&mut access),
        Err(BluetoothTxPowerControlError::RestorePending)
    );
    assert!(access.operations.is_empty());
}

#[test]
fn prepare_retries_a_busy_first_command_without_reserving_restore_twice() {
    let mut access = FakeI2c::new([0xa5, 0xd5]);
    access.busy_starts = 1;
    let mut transaction =
        BluetoothTxPowerControlTransaction::new(BluetoothTxPowerControlOperation::PrepareRestore);

    assert_eq!(
        transaction.start_with(&mut access),
        Err(BluetoothTxPowerControlError::BusyAtStart)
    );
    assert_eq!(
        transaction.action(),
        BluetoothTxPowerControlAction::StartCommand
    );
    assert!(access.operations.is_empty());

    assert_eq!(
        drive(&mut transaction, &mut access),
        BluetoothTxPowerControlCompletion::RestorePrepared
    );
    assert_eq!(
        access.restore.map(|(low, high)| (low, high.value())),
        Some((0xa5, 0x15))
    );
}

/// The bytes of the entries the inputs give, slots 20 and 24 to 41.
fn derived_bytes(inputs: super::commands::PhyI2cCommandMemoryInputs) -> std::vec::Vec<u8> {
    oer_portable_bounded::Index::<{ oer_chips_esp32s31_pac::i2c_ana_mst_mem::command_memory::COUNT }>::every()
        .into_iter()
        .filter(|slot| slot.get() == 20 || (24..=41).contains(&slot.get()))
        .map(|slot| inputs.command_memory_entry(slot).1)
        .collect()
}

#[test]
fn the_derived_entries_take_their_inputs_the_filters_saturated() {
    // SOURCE: BLOB_LIBPHY_PHY_I2C (`phy_i2c_master_cmd_mem_init`): the
    // high filter is parameter ED plus six and the low filter ED less
    // two, each kept within 2..=0x3c; the auxiliary is EE plus two; the
    // first Bluetooth high byte is F0 with bit 6 set.
    assert_eq!(
        derived_bytes(super::commands::PhyI2cCommandMemoryInputs::new(
            0x11, 0x22, 0x33, 0x3e, 0x55, 0x66
        )),
        [
            0x11, 0x22, 0x22, 0x33, 0x33, 0x22, 0x22, 0x33, 0x33, 0x3c, 0x3c, 0x3c, 0x3e, 0x57,
            0x57, 0x66, 0x66, 0x66, 0x66,
        ]
    );
    assert_eq!(
        derived_bytes(super::commands::PhyI2cCommandMemoryInputs::new(
            0x01, 0x02, 0x03, 0x00, 0xff, 0x22
        )),
        [
            0x01, 0x02, 0x02, 0x03, 0x03, 0x02, 0x02, 0x03, 0x03, 0x06, 0x06, 0x02, 0x00, 0x01,
            0x01, 0x22, 0x22, 0x62, 0x22,
        ]
    ); // ED above 0x3e: both filters held at 0x3c.
    assert_eq!(
        derived_bytes(super::commands::PhyI2cCommandMemoryInputs::new(
            0x11, 0x22, 0x33, 0x40, 0x55, 0x66
        )),
        [
            0x11, 0x22, 0x22, 0x33, 0x33, 0x22, 0x22, 0x33, 0x33, 0x3c, 0x3c, 0x3c, 0x40, 0x57,
            0x57, 0x66, 0x66, 0x66, 0x66,
        ]
    );
}

/// Every slot of the command memory, its byte and its value, the inputs
/// of `the_derived_entries_take_their_inputs_the_filters_saturated`.
#[test]
fn the_command_memory_holds_the_vendor_s_bytes_in_the_vendor_s_order() {
    // SOURCE: BLOB_LIBPHY_PHY_I2C (`phy_i2c_master_cmd_mem_init`).
    use super::analog_i2c::{bbpll, bbtop, bias, rfpll, sdm, txrf};
    let expected = [
        (bbtop::rf_close_control::ADDRESS, 0x07),
        (txrf::byte_01_opaque::ADDRESS, 0x01),
        (txrf::tx_capacitor_low::ADDRESS, 0x73),
        (txrf::wifi_tx_temperature_tracking_0::ADDRESS, 0xba),
        (txrf::byte_04_opaque::ADDRESS, 0x88),
        (txrf::byte_05_opaque::ADDRESS, 0x01),
        (txrf::byte_06_opaque::ADDRESS, 0x11),
        (txrf::wifi_tx_temperature_tracking_1::ADDRESS, 0xfd),
        (txrf::byte_08_opaque::ADDRESS, 0xbf),
        (txrf::byte_09_opaque::ADDRESS, 0x02),
        (txrf::byte_0a_opaque::ADDRESS, 0x08),
        (txrf::byte_0b_opaque::ADDRESS, 0x04),
        (txrf::byte_0c_opaque::ADDRESS, 0xa7),
        (txrf::byte_0d_opaque::ADDRESS, 0x77),
        (txrf::byte_0e_opaque::ADDRESS, 0xf4),
        (txrf::rc_configuration_1::ADDRESS, 0x81),
        (rfpll::restart_high::ADDRESS, 0x68),
        (rfpll::dcode_ckgen_reset::ADDRESS, 0xa8),
        (rfpll::capacitor_search_enable::ADDRESS, 0x44),
        (rfpll::byte_0d_opaque::ADDRESS, 0x0a),
        (rfpll::charge_pump_calibration_enable::ADDRESS, 0x11),
        (rfpll::byte_15_opaque::ADDRESS, 0x08),
        (bbpll::oc_ref_div::ADDRESS, 0x70),
        (bbtop::rf_close_control::ADDRESS, 0x27),
        (bbtop::byte_04_opaque::ADDRESS, 0x22),
        (bbtop::byte_05_opaque::ADDRESS, 0x22),
        (bbtop::byte_06_opaque::ADDRESS, 0x33),
        (bbtop::byte_07_opaque::ADDRESS, 0x33),
        (bbtop::byte_0c_opaque::ADDRESS, 0x22),
        (bbtop::byte_0d_opaque::ADDRESS, 0x22),
        (bbtop::byte_0e_opaque::ADDRESS, 0x33),
        (bbtop::byte_0f_opaque::ADDRESS, 0x33),
        (bbtop::byte_14_opaque::ADDRESS, 0x3c),
        (bbtop::byte_15_opaque::ADDRESS, 0x3c),
        (bbtop::byte_16_opaque::ADDRESS, 0x3c),
        (bbtop::byte_17_opaque::ADDRESS, 0x3e),
        (bbtop::byte_18_opaque::ADDRESS, 0x57),
        (bbtop::byte_19_opaque::ADDRESS, 0x57),
        (bbtop::byte_1c_opaque::ADDRESS, 0x66),
        (bbtop::byte_1d_opaque::ADDRESS, 0x66),
        (bbtop::bluetooth_tx_power_high_0::ADDRESS, 0x66),
        (bbtop::bluetooth_tx_power_high_1::ADDRESS, 0x66),
        (sdm::low::ADDRESS, 0x00),
        (bias::i2c_bias_dreg_1p6::ADDRESS, 0xaf),
        (bias::i2c_bias_dreg_1p1_pvt::ADDRESS, 0x7f),
    ];
    let inputs =
        super::commands::PhyI2cCommandMemoryInputs::new(0x11, 0x22, 0x33, 0x3e, 0x55, 0x66);
    let entries: std::vec::Vec<_> = oer_portable_bounded::Index::<
        { oer_chips_esp32s31_pac::i2c_ana_mst_mem::command_memory::COUNT },
    >::every()
    .into_iter()
    .map(|slot| inputs.command_memory_entry(slot))
    .collect();
    assert_eq!(entries, expected);
}

/// One expected step of a configuration operation: a byte read, a byte
/// written whole, or a field written with its value.
#[derive(Clone, Copy, Debug)]
enum Step {
    Read(super::Address),
    Write(super::Address, u8),
    Modify(super::Field, u8),
}

/// `operation`'s commands, in order, against `expected`.
fn same_steps(operation: super::commands::PhyI2cConfigurationOperation, expected: &[Step]) {
    use super::commands::RoutedCommand;
    let mut commands = std::vec::Vec::new();
    for index in 0..=u8::MAX {
        match operation.command(index) {
            Some(command) => commands.push(command),
            None => break,
        }
    }
    assert_eq!(commands.len(), expected.len(), "{operation:?}");
    for (index, (command, step)) in commands.into_iter().zip(expected).enumerate() {
        let same = match (command, *step) {
            (RoutedCommand::Read(byte), Step::Read(address)) => byte.address() == address,
            (RoutedCommand::Write(byte, value), Step::Write(address, expected)) => {
                byte.address() == address && value == expected
            }
            (RoutedCommand::Modify(placed), Step::Modify(field, value)) => {
                placed.address().address() == field.address()
                    && placed.field().same_lanes(field)
                    && placed.value() == value
            }
            _ => false,
        };
        assert!(
            same,
            "{operation:?} step {index}: {command:?} against {step:?}"
        );
    }
}

#[test]
fn each_configuration_operation_makes_the_vendor_s_steps() {
    // SOURCE: ROM_REV0_PHY_I2C and BLOB_LIBPHY_PHY_I2C: the leaves of
    // `phy_i2c_init1`, the ADC rate, the bias, the BBPLL calibration, the
    // filter DCAP, the RC calibration settings and the SAR2 start.
    use super::{
        analog_i2c::{bbpll, bbtop, bias, rfpll, saradc, sdm, txrf},
        commands::{
            PhyAdcRate, PhyFilterDcapInputs, PhyI2cConfigurationOperation as Operation,
            PhyI2cInitializationStageOneInputs,
        },
    };
    use Step::{Modify, Read, Write};
    let rate = bbpll::rstb_div_adc::ADC_RATE_CONFIGURATION;
    same_steps(
        Operation::ConfigureAdcRate(PhyAdcRate::Low),
        &[Modify(
            rate,
            bbpll::rstb_div_adc::ADC_RATE_CONFIGURATION_LOW,
        )],
    );
    same_steps(
        Operation::ConfigureAdcRate(PhyAdcRate::High),
        &[Modify(
            rate,
            bbpll::rstb_div_adc::ADC_RATE_CONFIGURATION_HIGH,
        )],
    );
    same_steps(
        Operation::BiasRegisters,
        &[
            Write(bias::i2c_bias_dreg_1p6::ADDRESS, 0xaf),
            Write(bias::i2c_bias_dreg_1p1_pvt::ADDRESS, 0x7f),
        ],
    );
    same_steps(
        Operation::EnableBbpllCalibration,
        &[Modify(rate, 0), Read(bbpll::rstb_div_adc::ADDRESS)],
    );
    // The high filter is ED + 6, the low ED - 2; EE is written as given;
    // the first Bluetooth high byte is F0 with bit 6 set.
    same_steps(
        Operation::FilterDcap(PhyFilterDcapInputs::new(0x21, 0x43, 0x10, 0x30, 0x26)),
        &[
            Write(bbtop::byte_14_opaque::ADDRESS, 0x16),
            Write(bbtop::byte_15_opaque::ADDRESS, 0x16),
            Write(bbtop::byte_16_opaque::ADDRESS, 0x0e),
            Write(bbtop::byte_17_opaque::ADDRESS, 0x10),
            Write(bbtop::byte_18_opaque::ADDRESS, 0x30),
            Write(bbtop::byte_19_opaque::ADDRESS, 0x30),
            Write(bbtop::byte_1c_opaque::ADDRESS, 0x26),
            Write(bbtop::byte_1d_opaque::ADDRESS, 0x26),
            Write(bbtop::bluetooth_tx_power_high_0::ADDRESS, 0x66),
            Write(bbtop::bluetooth_tx_power_high_1::ADDRESS, 0x26),
            Write(bbtop::byte_04_opaque::ADDRESS, 0x21),
            Write(bbtop::byte_05_opaque::ADDRESS, 0x21),
            Write(bbtop::byte_06_opaque::ADDRESS, 0x43),
            Write(bbtop::byte_07_opaque::ADDRESS, 0x43),
            Write(bbtop::byte_0c_opaque::ADDRESS, 0x21),
            Write(bbtop::byte_0d_opaque::ADDRESS, 0x21),
            Write(bbtop::byte_0e_opaque::ADDRESS, 0x43),
            Write(bbtop::byte_0f_opaque::ADDRESS, 0x43),
        ],
    );
    // EE is written plus two here.
    same_steps(
        Operation::InitializationStageOne(PhyI2cInitializationStageOneInputs::new(0x5a, 0x30)),
        &[
            Write(txrf::byte_01_opaque::ADDRESS, 0x01),
            Write(txrf::tx_capacitor_low::ADDRESS, 0x73),
            Write(txrf::wifi_tx_temperature_tracking_0::ADDRESS, 0xba),
            Write(txrf::byte_04_opaque::ADDRESS, 0x88),
            Write(txrf::byte_0e_opaque::ADDRESS, 0xf4),
            Write(txrf::byte_09_opaque::ADDRESS, 0x02),
            Write(txrf::wifi_tx_temperature_tracking_1::ADDRESS, 0xfd),
            Write(txrf::byte_08_opaque::ADDRESS, 0xbf),
            Write(txrf::byte_05_opaque::ADDRESS, 0x01),
            Write(txrf::byte_06_opaque::ADDRESS, 0x11),
            Write(txrf::byte_0c_opaque::ADDRESS, 0xa7),
            Write(txrf::byte_0d_opaque::ADDRESS, 0x77),
            Write(txrf::byte_0a_opaque::ADDRESS, 0x08),
            Write(txrf::byte_0b_opaque::ADDRESS, 0x04),
            Write(txrf::rc_configuration_1::ADDRESS, 0x81),
            Write(rfpll::restart_high::ADDRESS, 0x68),
            Write(rfpll::dcode_ckgen_reset::ADDRESS, 0xa8),
            Write(rfpll::charge_pump_calibration_enable::ADDRESS, 0x5a),
            Write(rfpll::capacitor_search_enable::ADDRESS, 0x44),
            Write(rfpll::byte_15_opaque::ADDRESS, 0x08),
            Write(sdm::low::ADDRESS, 0x00),
            Write(rfpll::byte_0d_opaque::ADDRESS, 0x0a),
            Write(bbtop::rf_close_control::ADDRESS, 0x27),
            Write(bbpll::oc_ref_div::ADDRESS, 0x70),
            Write(bbtop::byte_18_opaque::ADDRESS, 0x32),
            Write(bbtop::byte_19_opaque::ADDRESS, 0x32),
        ],
    );
    same_steps(
        Operation::RcCalibrationSettings,
        &[
            Modify(txrf::rc_configuration_0::RC_CONFIGURATION_0, 3),
            Modify(txrf::rc_configuration_1::RC_CONFIGURATION_1, 1),
            Modify(txrf::rc_calibration_enable::RC_CONFIGURATION_2, 9),
        ],
    );
    same_steps(
        Operation::Sar2Initialization,
        &[
            Modify(
                saradc::adc_sar2_initial_code_high_addr::ADC_SAR2_INITIAL_CODE_HIGH_ADDR,
                0x05,
            ),
            Write(saradc::adc_sar2_initial_code_low_addr::ADDRESS, 0x78),
        ],
    );
}

#[test]
fn the_preparation_reads_the_low_byte_then_the_high_byte() {
    let mut access = FakeI2c::new([0xa5, 0xd5]);
    let mut prepare =
        BluetoothTxPowerControlTransaction::new(BluetoothTxPowerControlOperation::PrepareRestore);
    drive(&mut prepare, &mut access);
    assert_eq!(
        access.operations,
        [
            Operation::Read(BluetoothTxPowerControlRegister::Low0),
            Operation::Read(BluetoothTxPowerControlRegister::High0),
        ]
    );
}

#[test]
fn the_preparation_without_tsens_is_refused_by_that_name_before_any_command() {
    let mut access = FakeI2c::new([]);
    access.temperature_unavailable = true;
    let mut prepare =
        BluetoothTxPowerControlTransaction::new(BluetoothTxPowerControlOperation::PrepareRestore);
    assert_eq!(
        prepare.start_with(&mut access),
        Err(BluetoothTxPowerControlError::TemperatureUnavailable)
    );
    assert!(access.operations.is_empty());
}

/// Each call out of its phase is refused by its name; an edge not yet
/// there is pending and keeps the phase.
#[test]
fn a_call_out_of_its_phase_is_refused_by_name_and_a_missing_edge_is_pending() {
    for operation in [
        BluetoothTxPowerControlOperation::PrepareRestore,
        BluetoothTxPowerControlOperation::ConfigureCalibration,
    ] {
        let mut access = FakeI2c::new([]);
        access.restore = Some((0, UNCAPTURED_HIGH));
        if operation == BluetoothTxPowerControlOperation::PrepareRestore {
            access.restore = None;
        }
        let mut transaction = BluetoothTxPowerControlTransaction::new(operation);
        assert_eq!(
            transaction.observe_with(&mut access),
            Err(BluetoothTxPowerControlError::WrongAction),
            "{operation:?}: an observation before the start"
        );
        transaction.start_with(&mut access).unwrap();
        assert_eq!(
            transaction.start_with(&mut access),
            Err(BluetoothTxPowerControlError::WrongAction),
            "{operation:?}: a second start before the edge"
        );
        if operation == BluetoothTxPowerControlOperation::PrepareRestore {
            assert_eq!(
                transaction.observe_with(&mut access),
                Ok(BluetoothTxPowerControlObservation::StillPending),
                "{operation:?}: no data yet"
            );
            assert_eq!(
                transaction.action(),
                BluetoothTxPowerControlAction::AwaitCompletionEdge
            );
        }
        *access.reads.borrow_mut() = [0xa5, 0xd5, 0xc0, 0x80].into_iter().collect();
        drive(&mut transaction, &mut access);
        assert_eq!(
            transaction.start_with(&mut access),
            Err(BluetoothTxPowerControlError::AlreadyComplete),
            "{operation:?}: a start after the end"
        );
        assert_eq!(
            transaction.observe_with(&mut access),
            Err(BluetoothTxPowerControlError::AlreadyComplete),
            "{operation:?}: an observation after the end"
        );
    }
}

#[test]
fn each_bluetooth_power_register_is_its_vendor_byte() {
    // SOURCE: ROM_REV0_PHY_BT_TX_POWER: the two low bytes 0x1c and 0x1d,
    // and the two high bytes, of BBTOP.
    use super::analog_i2c::bbtop;
    for (register, address) in [
        (
            BluetoothTxPowerControlRegister::Low0,
            bbtop::byte_1c_opaque::ADDRESS,
        ),
        (
            BluetoothTxPowerControlRegister::Low1,
            bbtop::byte_1d_opaque::ADDRESS,
        ),
        (
            BluetoothTxPowerControlRegister::High0,
            bbtop::bluetooth_tx_power_high_0::ADDRESS,
        ),
        (
            BluetoothTxPowerControlRegister::High1,
            bbtop::bluetooth_tx_power_high_1::ADDRESS,
        ),
    ] {
        assert_eq!(register.address(), address);
    }
}

#[test]
fn the_filter_bytes_of_the_dcap_operation_are_held_within_2_and_0x3c() {
    // SOURCE: BLOB_LIBPHY_PHY_I2C: high ED + 6, low ED - 2, each within
    // 2..=0x3c; ED 0 holds the low at 2, ED 0x40 both at 0x3c.
    use super::analog_i2c::bbtop;
    for (ed, high, low) in [(0x00, 0x06, 0x02), (0x40, 0x3c, 0x3c)] {
        let operation = super::commands::PhyI2cConfigurationOperation::FilterDcap(
            super::commands::PhyFilterDcapInputs::new(0x21, 0x43, ed, 0x30, 0x26),
        );
        let first: Vec<_> = (0..4)
            .map(|index| match operation.command(index) {
                Some(super::commands::RoutedCommand::Write(byte, value)) => {
                    Some((byte.address(), value))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            first,
            [
                Some((bbtop::byte_14_opaque::ADDRESS, high)),
                Some((bbtop::byte_15_opaque::ADDRESS, high)),
                Some((bbtop::byte_16_opaque::ADDRESS, low)),
                Some((bbtop::byte_17_opaque::ADDRESS, ed)),
            ]
        );
    }
}
