use std::vec::Vec;

use super::Control::{self, ConfigureCalibration, Restore};
use super::{HIGH, LOW, SITE, control};
use crate::{
    analog::i2c::{FilterCode, analog_i2c::Address},
    fault::PhyFault,
    record::{PhyRecord, Transaction},
};
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{Entry, JournalLog};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::{
    AnalogAsWritten, AnalogMaster, HostScript, OnTheBus, ReadWrite, bus_view,
};
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;

type Devices = PhyDevices<FromFacts>;

/// The four registers, the low ones first.
fn registers() -> [Address; 4] {
    [
        LOW[0].address(),
        LOW[1].address(),
        HIGH[0].address().address(),
        HIGH[1].address().address(),
    ]
}

fn models(hosts: HostIdle) -> Devices {
    PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(HostScript::Idle(hosts), AnalogAsWritten::new(0)),
        FromFacts,
    )
}

/// Each command on the bus: its direction, its byte's address and the byte
/// written or read.
fn bus_commands(log: &JournalLog<Devices>) -> Vec<(ReadWrite, Address, u8)> {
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

/// `operations` in order on a PHY over `log`, the bytes `seeded` written
/// first; each operation's outcome, and the record after them.
fn run(
    log: &JournalLog<Devices>,
    seeded: &[(Address, u8)],
    operations: &[Control],
) -> (Vec<Result<(), PhyFault>>, PhyRecord) {
    let mut record = PhyRecord::CLEAN;
    let outcomes = with_sensed_hardware(log, |hardware| {
        for &(register, value) in seeded {
            let byte = oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed(register)
                .expect("a host serves the block");
            crate::analog::i2c::write_byte(log, hardware, byte, value, &mut record, SITE)
                .expect("the seed's bus is idle");
        }
        operations
            .iter()
            .map(|&operation| control(log, hardware, operation, &mut record))
            .collect()
    });
    (outcomes, record)
}

/// The bytes the bus holds before the operations: the low byte 0xa5, the
/// high bytes 0xd5 and 0x80.
#[test]
fn configure_and_restore_are_the_vendor_s_bytes_in_the_vendor_s_order_unread() {
    // SOURCE: pinned `libphy.a`, `phy_bt_tx_gain_init`'s save and restore
    // of the four BBTOP bytes: the low bytes whole, each high byte read and
    // its six-bit field replaced. The vendor reads the first low and high
    // bytes to write them back; ours writes the registration's value
    // (0xa5 here: the low bytes whole, its field 0x25 into the high bytes)
    // and reads nothing to write back.
    let [low_0, low_1, high_0, high_1] = registers();
    let seeded = [(low_0, 0xa5), (high_0, 0xd5), (high_1, 0x80)];
    let log = JournalLog::new(models(HostIdle::AtFirstRead));
    let (outcomes, record) = run(
        &log,
        &seeded,
        &[
            ConfigureCalibration,
            Restore {
                registration: FilterCode::new(0xa5),
            },
        ],
    );
    assert_eq!(record, PhyRecord::CLEAN);
    assert_eq!(outcomes, [Ok(()), Ok(())]);
    let read = |register, byte| (ReadWrite::Read, register, byte);
    let write = |register, byte| (ReadWrite::Write, register, byte);
    assert_eq!(
        bus_commands(&log)[seeded.len()..],
        [
            // The calibration's: 2 into both low bytes and both fields.
            write(low_0, 2),
            write(low_1, 2),
            read(high_0, 0xd5),
            write(high_0, 0xc2),
            read(high_1, 0x80),
            write(high_1, 0x82),
            // The restore: the registration's low byte and field.
            write(low_0, 0xa5),
            write(low_1, 0xa5),
            read(high_0, 0xc2),
            write(high_0, 0xe5),
            read(high_1, 0x82),
            write(high_1, 0xa5),
        ]
    );
}

#[test]
fn a_bus_wait_that_runs_out_names_its_byte() {
    let log = JournalLog::new(models(HostIdle::Never));
    let (outcomes, record) = run(&log, &[], &[ConfigureCalibration]);
    assert_eq!(outcomes, [Err(PhyFault)]);
    assert_eq!(
        record.last().map(|last| (last.site, last.transaction)),
        Some((SITE, Transaction::AnalogBus(LOW[0].address())))
    );
}

#[test]
fn each_bluetooth_power_register_is_its_vendor_byte() {
    // SOURCE: ROM_REV0_PHY_BT_TX_POWER: the two low bytes 0x1c and 0x1d,
    // and the two high bytes, of BBTOP.
    use crate::analog::i2c::analog_i2c::bbtop;
    assert_eq!(
        registers(),
        [
            bbtop::bluetooth_tx_filter_capacitor_0::ADDRESS,
            bbtop::bluetooth_tx_filter_capacitor_1::ADDRESS,
            bbtop::bluetooth_tx_filter_capacitor_2::ADDRESS,
            bbtop::bluetooth_tx_filter_capacitor_3::ADDRESS,
        ]
    );
}
