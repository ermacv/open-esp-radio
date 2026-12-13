use std::vec::Vec;

use oer_chips_esp32s31_pac::analog_i2c::Address;
use oer_chips_esp32s31_pac::i2c_ana_mst::dictionaries::ReadWrite;
use oer_portable_settle::{Settle, SettleLimit, Unsettled};
use oer_portable_time::Duration;
use oer_portable_time_virtual::VirtualCounter;
use oer_tools_test_journal::{Entry, JournalLog};

use super::{
    BluetoothTxPowerControlCompletion, BluetoothTxPowerControlFailure,
    BluetoothTxPowerControlOperation, BluetoothTxPowerControlRegister,
    run_bluetooth_tx_power_control,
};
use crate::peripherals::analog_bus::{
    self,
    model::{AnalogAsWritten, AnalogMaster, HostScript, OnTheBus, bus_view},
};
use crate::radio::phy::on_journal::{Hardware, on_journal, quiet};
use crate::radio::phy::registers::journal::HostIdle;

type Outcome = Result<BluetoothTxPowerControlCompletion, BluetoothTxPowerControlFailure<Unsettled>>;

/// Each command on the bus: its direction, its byte's address and the byte
/// written or read.
fn bus_commands<A: oer_tools_test_journal::Answers>(
    log: &JournalLog<A>,
) -> Vec<(ReadWrite, Address, u8)> {
    bus_view(&log.entries())
        .into_iter()
        .filter_map(|(_, entry)| match entry {
            Entry::Mark(OnTheBus::Command(command)) => {
                Some((command.direction, command.address, command.byte))
            }
            _ => None,
        })
        .collect()
}

/// `operations` in order on a PHY over `log`, its TSENS acquired when
/// `tsens`, the bytes `seeded` written first; each operation's outcome.
fn run<A: oer_tools_test_journal::Answers>(
    log: &mut JournalLog<A>,
    tsens: bool,
    seeded: &[(BluetoothTxPowerControlRegister, u8)],
    operations: &[BluetoothTxPowerControlOperation],
) -> Vec<Outcome> {
    on_journal(log, 0, |hardware: &mut Hardware<'_, '_, A>| {
        if tsens {
            crate::radio::phy::temperature::acquire(hardware, || {}).expect("TSENS is idle");
        }
        let counter = VirtualCounter::new(0, 1);
        const LIMIT: SettleLimit = match SettleLimit::new(Duration::from_micros(20)) {
            Some(limit) => limit,
            None => panic!("the settle limit is within the settle bound"),
        };
        let wait = Settle::new(LIMIT, &counter);
        for &(register, value) in seeded {
            analog_bus::write_byte(
                crate::radio::phy::registers::analog_master(hardware),
                register.request(),
                value,
                wait,
            )
            .expect("the seed's bus is idle");
        }
        operations
            .iter()
            .map(|&operation| run_bluetooth_tx_power_control(hardware, operation, wait))
            .collect()
    })
}

use BluetoothTxPowerControlOperation::{ConfigureCalibration, PrepareRestore, Restore};
use BluetoothTxPowerControlRegister::{High0, High1, Low0, Low1};

/// The bytes the bus holds before the operations: the low byte 0xa5, the
/// high bytes 0xd5 and 0x80.
const SEEDED: [(BluetoothTxPowerControlRegister, u8); 3] =
    [(Low0, 0xa5), (High0, 0xd5), (High1, 0x80)];

#[test]
fn prepare_configure_and_restore_are_the_vendor_s_bytes_in_the_vendor_s_order() {
    // SOURCE: pinned `libphy.a`, `phy_bt_tx_gain_init`'s save and restore
    // of the four BBTOP bytes: the low bytes whole, each high byte read and
    // its six-bit field replaced.
    let mut log = JournalLog::new(quiet());
    let outcomes = run(
        &mut log,
        true,
        &SEEDED,
        &[PrepareRestore, ConfigureCalibration, Restore],
    );
    assert_eq!(
        outcomes,
        [
            Ok(BluetoothTxPowerControlCompletion::RestorePrepared),
            Ok(BluetoothTxPowerControlCompletion::CalibrationConfigured),
            Ok(BluetoothTxPowerControlCompletion::Restored),
        ]
    );
    let read = |register: BluetoothTxPowerControlRegister, byte| {
        (ReadWrite::Read, register.address(), byte)
    };
    let write = |register: BluetoothTxPowerControlRegister, byte| {
        (ReadWrite::Write, register.address(), byte)
    };
    assert_eq!(
        bus_commands(&log)[SEEDED.len()..],
        [
            // The preparation: the first low byte, then the first high.
            read(Low0, 0xa5),
            read(High0, 0xd5),
            // The calibration's: 2 into both low bytes and both fields.
            write(Low0, 2),
            write(Low1, 2),
            read(High0, 0xd5),
            write(High0, 0xc2),
            read(High1, 0x80),
            write(High1, 0x82),
            // The restore: the captured low byte and field.
            write(Low0, 0xa5),
            write(Low1, 0xa5),
            read(High0, 0xc2),
            write(High0, 0xd5),
            read(High1, 0x82),
            write(High1, 0x95),
        ]
    );
}

#[test]
fn a_refused_operation_publishes_no_command() {
    // Without TSENS the preparation is refused by that name.
    let mut log = JournalLog::new(quiet());
    assert_eq!(
        run(&mut log, false, &[], &[PrepareRestore]),
        [Err(BluetoothTxPowerControlFailure::TemperatureUnavailable)]
    );
    assert!(bus_commands(&log).is_empty());
    // A configuration or a restore without a capture is refused.
    for operation in [ConfigureCalibration, Restore] {
        let mut log = JournalLog::new(quiet());
        assert_eq!(
            run(&mut log, true, &[], &[operation]),
            [Err(BluetoothTxPowerControlFailure::RestoreNotPending)],
            "{operation:?}"
        );
        assert!(bus_commands(&log).is_empty(), "{operation:?}");
    }
    // A second preparation finds the slot held.
    let mut log = JournalLog::new(quiet());
    assert_eq!(
        run(&mut log, true, &[], &[PrepareRestore, PrepareRestore]),
        [
            Ok(BluetoothTxPowerControlCompletion::RestorePrepared),
            Err(BluetoothTxPowerControlFailure::RestorePending)
        ]
    );
    assert_eq!(
        bus_commands(&log).len(),
        2,
        "the first preparation's two reads"
    );
    // A finished restore releases the slot: a preparation after it is taken.
    let mut log = JournalLog::new(quiet());
    assert_eq!(
        run(
            &mut log,
            true,
            &[],
            &[PrepareRestore, Restore, PrepareRestore, Restore]
        ),
        [
            Ok(BluetoothTxPowerControlCompletion::RestorePrepared),
            Ok(BluetoothTxPowerControlCompletion::Restored),
            Ok(BluetoothTxPowerControlCompletion::RestorePrepared),
            Ok(BluetoothTxPowerControlCompletion::Restored),
        ]
    );
}

#[test]
fn a_bus_wait_that_runs_out_names_its_byte() {
    let mut log = JournalLog::new(crate::radio::phy::devices::PhyDevices::with_analog(
        crate::radio::phy::pbus::model::PbusScript::Idle(HostIdle::AtFirstRead),
        crate::radio::phy::devices::WifiBaseband::Enabled,
        AnalogMaster::new(HostScript::Idle(HostIdle::Never), AnalogAsWritten::new(0)),
        oer_tools_test_journal::AsWritten,
    ));
    let outcome = run(&mut log, true, &[], &[PrepareRestore]);
    assert_eq!(
        outcome
            .into_iter()
            .map(|outcome| outcome.map_err(|failure| match failure {
                BluetoothTxPowerControlFailure::Bus(fault) => Some(fault.address),
                _ => None,
            }))
            .collect::<Vec<_>>(),
        [Err(Some(Low0.address()))]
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
