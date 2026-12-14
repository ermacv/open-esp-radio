//! The temperature sensor's device over the journal: what each operation
//! writes, written out with the PAC's accessors on the device's own
//! blocks, and the state its switch-off leaves.

use super::*;
use crate::radio::phy::{
    devices::{PbusScript, PhyDevices, SensorOutput, TemperatureSensor, WifiBaseband},
    registers::journal::{HostIdle, JournalPlacement, RadioMemories, with_temperature_device},
};
use oer_tools_test_journal::{AsWritten, JournalLog, Unmarked, compare_runs};

type Devices = PhyDevices<AsWritten>;
type Device<'l> = TemperatureDevice<JournalPlacement<'l, Devices, Unmarked>>;

/// The models, the sensor's output as `output` says.
fn devices(output: SensorOutput) -> Devices {
    let mut devices = PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AsWritten,
    );
    devices.temperature = TemperatureSensor::new(output);
    devices
}

/// `run` over the device on `log`'s memories.
fn on_journal<R>(log: &mut JournalLog<Devices>, run: impl FnOnce(&mut Device<'_>) -> R) -> R {
    let memories = RadioMemories::new(log, 0);
    with_temperature_device(&*log, memories, run).expect("each memory holds its block's window")
}

/// Whether `operation` and `expected` make the same accesses.
fn same_accesses(operation: impl FnOnce(&mut Device<'_>), expected: impl FnOnce(&mut Device<'_>)) {
    let difference = compare_runs(
        || devices(SensorOutput::AsWritten),
        |log| on_journal(log, operation),
        |log| on_journal(log, expected),
    );
    assert_eq!(difference, None);
}

/// The power-on as the PAC's accessors write it: the SAR I2C's reset
/// held, `settled`, its power, its reset released, then the sensor's
/// clock, its reset pulse and its power.
fn powered_on(device: &mut Device<'_>, settled: impl FnOnce()) {
    device.sar.modify_ana_peri_pwr_ctrl(|w| {
        w.clear_rstb_perif_i2c();
    });
    settled();
    device.sar.modify_ana_peri_pwr_ctrl(|w| {
        w.set_xpd_perif_i2c();
    });
    device.sar.modify_ana_peri_pwr_ctrl(|w| {
        w.set_rstb_perif_i2c();
    });
    device.clock_reset.modify_tsens_ctrl(|w| {
        w.set_lp_tsens_clk_en(LpTsensClkEn::Enabled);
    });
    device.clock_reset.modify_tsens_ctrl(|w| {
        w.set_lp_tsens_rst_en(Reset::Asserted);
    });
    device.clock_reset.modify_tsens_ctrl(|w| {
        w.set_lp_tsens_rst_en(Reset::Released);
    });
    device.sensor.modify_ctrl(|w| {
        w.set_power_up(PowerUp::Enabled);
    });
}

/// The switch-off as the PAC's accessors write it.
fn switched_off(device: &mut Device<'_>) {
    device.sensor.modify_ctrl(|w| {
        w.set_power_up(PowerUp::Disabled);
    });
    device.clock_reset.modify_tsens_ctrl(|w| {
        w.set_lp_tsens_clk_en(LpTsensClkEn::Disabled);
    });
    device.sar.modify_ana_peri_pwr_ctrl(|w| {
        w.clear_xpd_perif_i2c();
    });
    device.sar.modify_ana_peri_pwr_ctrl(|w| {
        w.clear_rstb_perif_i2c();
    });
}

#[test]
fn a_power_on_holds_the_sar_reset_across_its_settle_then_powers_the_sensor() {
    same_accesses(
        |device| {
            let mut settled = 0;
            let powered = device.power_on(|| settled += 1);
            core::mem::drop(powered);
            assert_eq!(settled, 1);
        },
        |device| {
            powered_on(device, || {});
            switched_off(device);
        },
    );
}

#[test]
fn the_registration_s_power_on_opens_the_phy_s_readout_first() {
    same_accesses(
        |device| {
            core::mem::drop(device.power_on_for_registration(|| {}));
        },
        |device| {
            device.sensor.modify_clk_conf(|w| {
                w.set_clk_en();
            });
            device.clock_reset.modify_tsens_ctrl(|w| {
                w.set_lp_tsens_clk_en(LpTsensClkEn::Enabled);
            });
            device.sensor.modify_clk_conf(|w| {
                w.set_bit_23_opaque();
            });
            device.sensor.modify_clk_conf(|w| {
                w.set_bit_9_opaque();
            });
            powered_on(device, || {});
            switched_off(device);
        },
    );
}

#[test]
fn the_settle_comes_between_the_reset_held_and_the_power() {
    let mut log = JournalLog::new(devices(SensorOutput::AsWritten));
    let (before, after) = on_journal(&mut log, |device| {
        let mut seen = None;
        let powered = device.power_on(|| {
            seen = Some(());
        });
        let after = powered.observe_power_word();
        drop(powered);
        (seen, after)
    });
    assert_eq!(before, Some(()));
    // Powered: the SAR I2C's power and its reset released.
    assert_eq!(
        after,
        oer_chips_esp32s31_pac::pmu::ana_peri_pwr_ctrl::XPD_PERIF_I2C_MASK
            | oer_chips_esp32s31_pac::pmu::ana_peri_pwr_ctrl::RSTB_PERIF_I2C_MASK
    );
}

#[test]
fn the_switch_off_leaves_the_sar_word_as_the_power_on_begins_from() {
    let mut log = JournalLog::new(devices(SensorOutput::AsWritten));
    let words = on_journal(&mut log, |device| {
        let before = device.observe_power_word();
        drop(device.power_on(|| {}));
        let after = device.observe_power_word();
        (before, after)
    });
    assert_eq!(words, (0, 0));
}

#[test]
fn a_second_power_on_after_a_switch_off_writes_as_the_first() {
    let mut log = JournalLog::new(devices(SensorOutput::AsWritten));
    on_journal(&mut log, |device| {
        drop(device.power_on(|| {}));
        drop(device.power_on(|| {}));
    });
    let all = log.entries();
    let half = all.len() / 2;
    assert_eq!(all.len() % 2, 0);
    assert_eq!(all.get(..half), all.get(half..));
}

#[test]
fn a_switch_off_and_a_power_on_again_write_as_the_drop_and_the_first_power_on() {
    same_accesses(
        |device| {
            let off = device.power_on(|| {}).switch_off();
            drop(off.power_on(|| {}));
        },
        |device| {
            powered_on(device, || {});
            switched_off(device);
            powered_on(device, || {});
            switched_off(device);
        },
    );
}

#[test]
fn a_switched_off_sensor_let_go_writes_the_switch_off_again() {
    same_accesses(
        |device| {
            drop(device.power_on(|| {}).switch_off());
        },
        |device| {
            powered_on(device, || {});
            switched_off(device);
            switched_off(device);
        },
    );
}

#[test]
fn the_code_is_the_sensor_s_output_read_once() {
    for code in [0, 0x5a, 0xff] {
        let mut log = JournalLog::new(devices(SensorOutput::Code(code)));
        assert_eq!(
            on_journal(&mut log, |device| device.reader_taken_as_powered().code()),
            code
        );
        let difference = compare_runs(
            || devices(SensorOutput::Code(code)),
            |log| {
                on_journal(log, |device| {
                    device.reader_taken_as_powered().code();
                })
            },
            |log| {
                on_journal(log, |device| {
                    device.sensor.read_ctrl();
                })
            },
        );
        assert_eq!(difference, None, "{code}");
    }
}

#[test]
fn each_range_is_known_by_its_dac_and_no_other_dac_names_one() {
    for range in [
        TemperatureRange::Dac5,
        TemperatureRange::Dac7,
        TemperatureRange::Dac15,
        TemperatureRange::Dac11,
        TemperatureRange::Dac10,
    ] {
        assert_eq!(TemperatureRange::of_dac(range.dac()), Some(range));
    }
    assert_eq!(TemperatureRange::of_dac(0), None);
}
