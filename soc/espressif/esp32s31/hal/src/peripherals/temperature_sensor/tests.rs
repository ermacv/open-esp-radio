//! The temperature sensor's device over the journal: what each operation
//! writes, written out with the PAC's accessors on the device's own
//! blocks and the steps of the sensor's unit, whose bits its own tests hold;
//! and the state its switch-off leaves.

use super::*;
use crate::radio::phy::registers::journal::JournalPlacement;
use crate::radio::phy::registers::journal::RadioMemories;
use crate::radio::phy::registers::journal::with_temperature_device;
use oer_portable_machine_model::{AsWritten, JournalLog, Unmarked, compare_runs};
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::phy::temperature::SensorOutput;
use oer_soc_espressif_esp32s31_testing_models::phy::temperature::TemperatureSensor;

type Devices = PhyDevices<AsWritten>;
type Device<'l> = TemperatureDevice<JournalPlacement<'l, Devices, Unmarked>>;
type Side<'l> = SarSide<JournalPlacement<'l, Devices, Unmarked>>;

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
fn on_journal<R>(
    log: &mut JournalLog<Devices>,
    run: impl for<'l> FnOnce(&mut Device<'l>, &mut Side<'l>) -> R,
) -> R {
    let memories = RadioMemories::new(log, 0);
    with_temperature_device(&*log, memories, run).expect("each memory holds its block's window")
}

/// Whether `operation` and `expected` make the same accesses.
fn same_accesses(
    operation: impl for<'l> FnOnce(&mut Device<'l>, &mut Side<'l>),
    expected: impl for<'l> FnOnce(&mut Device<'l>, &mut Side<'l>),
) {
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
fn powered_on(device: &mut Device<'_>, side: &mut Side<'_>, settled: impl FnOnce()) {
    side.word.modify_ana_peri_pwr_ctrl(|w| {
        w.clear_rstb_perif_i2c();
    });
    settled();
    side.word.modify_ana_peri_pwr_ctrl(|w| {
        w.set_xpd_perif_i2c();
    });
    side.word.modify_ana_peri_pwr_ctrl(|w| {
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
    device.sensor.power(PowerUp::Enabled);
}

/// The switch-off as the PAC's accessors write it.
fn switched_off(device: &mut Device<'_>, side: &mut Side<'_>) {
    device.sensor.power(PowerUp::Disabled);
    device.clock_reset.modify_tsens_ctrl(|w| {
        w.set_lp_tsens_clk_en(LpTsensClkEn::Disabled);
    });
    side.word.modify_ana_peri_pwr_ctrl(|w| {
        w.clear_xpd_perif_i2c();
    });
    side.word.modify_ana_peri_pwr_ctrl(|w| {
        w.clear_rstb_perif_i2c();
    });
}

#[test]
fn a_power_on_holds_the_sar_reset_across_its_settle_then_powers_the_sensor() {
    same_accesses(
        |device, side| {
            let mut settled = 0;
            let powered = device.power_on(side, || settled += 1);
            core::mem::drop(powered);
            assert_eq!(settled, 1);
        },
        |device, side| {
            powered_on(device, side, || {});
            switched_off(device, side);
        },
    );
}

#[test]
fn the_registration_s_power_on_opens_the_phy_s_readout_first() {
    same_accesses(
        |device, side| {
            core::mem::drop(device.power_on_for_registration(side, || {}));
        },
        |device, side| {
            device.sensor.enable_register_bank();
            device.clock_reset.modify_tsens_ctrl(|w| {
                w.set_lp_tsens_clk_en(LpTsensClkEn::Enabled);
            });
            device.sensor.enable_readout();
            device.sensor.enable_conversion();
            powered_on(device, side, || {});
            switched_off(device, side);
        },
    );
}

#[test]
fn the_settle_comes_between_the_reset_held_and_the_power() {
    let mut log = JournalLog::new(devices(SensorOutput::AsWritten));
    let (before, after) = on_journal(&mut log, |device, side| {
        let mut seen = None;
        let powered = device.power_on(side, || {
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
        oer_soc_espressif_esp32s31_pac::pmu::ana_peri_pwr_ctrl::XPD_PERIF_I2C_MASK
            | oer_soc_espressif_esp32s31_pac::pmu::ana_peri_pwr_ctrl::RSTB_PERIF_I2C_MASK
    );
}

#[test]
fn the_switch_off_leaves_the_sar_word_as_the_power_on_begins_from() {
    let mut log = JournalLog::new(devices(SensorOutput::AsWritten));
    let words = on_journal(&mut log, |device, side| {
        let before = side.observe_power_word();
        drop(device.power_on(side, || {}));
        let after = side.observe_power_word();
        (before, after)
    });
    assert_eq!(words, (0, 0));
}

#[test]
fn a_second_power_on_after_a_switch_off_writes_as_the_first() {
    let mut log = JournalLog::new(devices(SensorOutput::AsWritten));
    on_journal(&mut log, |device, side| {
        drop(device.power_on(side, || {}));
        drop(device.power_on(side, || {}));
    });
    let all = log.entries();
    let half = all.len() / 2;
    assert_eq!(all.len() % 2, 0);
    assert_eq!(all.get(..half), all.get(half..));
}

#[test]
fn a_switch_off_and_a_power_on_again_write_as_the_drop_and_the_first_power_on() {
    same_accesses(
        |device, side| {
            let off = device.power_on(side, || {}).switch_off();
            drop(off.power_on(|| {}));
        },
        |device, side| {
            powered_on(device, side, || {});
            switched_off(device, side);
            powered_on(device, side, || {});
            switched_off(device, side);
        },
    );
}

#[test]
fn a_switched_off_sensor_let_go_writes_the_switch_off_again() {
    same_accesses(
        |device, side| {
            drop(device.power_on(side, || {}).switch_off());
        },
        |device, side| {
            powered_on(device, side, || {});
            switched_off(device, side);
            switched_off(device, side);
        },
    );
}

#[test]
fn the_code_is_the_sensor_s_output_read_once() {
    for code in [0, 0x5a, 0xff] {
        let mut log = JournalLog::new(devices(SensorOutput::Code(code)));
        assert_eq!(
            on_journal(&mut log, |device, _side| device
                .reader_taken_as_powered()
                .code()),
            Code::new(code)
        );
        let difference = compare_runs(
            || devices(SensorOutput::Code(code)),
            |log| {
                on_journal(log, |device, _side| {
                    device.reader_taken_as_powered().code();
                })
            },
            |log| {
                on_journal(log, |device, _side| {
                    device.sensor.code();
                })
            },
        );
        assert_eq!(difference, None, "{code}");
    }
}

/// Each range is its own number, in its field.
#[test]
fn a_range_is_written_as_its_number() {
    for range in [
        Range::To125,
        Range::To100,
        Range::To80,
        Range::To50,
        Range::To20,
    ] {
        assert_eq!(placed(range).value(), range.dac(), "{range:?}");
    }
}

/// The guard is there from the first write: a settle that does not return leaves the sensor and
/// its side off.
#[test]
fn a_registration_s_power_on_that_is_cut_short_leaves_them_off() {
    let mut log = JournalLog::new(devices(SensorOutput::AsWritten));
    on_journal(&mut log, |device, side| {
        let cut = std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| {
            drop(device.power_on_for_registration(side, || {
                std::panic::resume_unwind(std::boxed::Box::new(()))
            }));
        }));
        assert!(cut.is_err());
        assert_eq!(side.observe_power_word(), 0);
        assert_eq!(
            device.clock_reset.read_tsens_ctrl().lp_tsens_clk_en(),
            LpTsensClkEn::Disabled
        );
    });
}

/// The writes that take a sensor left on by an earlier program for off.
#[test]
fn a_switch_off_ends_what_an_earlier_program_left_on() {
    let mut log = JournalLog::new(devices(SensorOutput::AsWritten));
    on_journal(&mut log, |device, side| {
        powered_on(device, side, || {});
        device.switch_off(side);
        assert_eq!(side.observe_power_word(), 0);
        assert_eq!(
            device.clock_reset.read_tsens_ctrl().lp_tsens_clk_en(),
            LpTsensClkEn::Disabled
        );
    });
}

/// A range written is told once, and a power-on forgets it.
#[test]
fn a_written_range_is_told_once() {
    let mut log = JournalLog::new(devices(SensorOutput::AsWritten));
    on_journal(&mut log, |device, side| {
        device.range = RangeSince::Written;
        let mut powered = device.power_on(side, || {});
        assert_eq!(powered.range_since(), RangeSince::Stands);
        *powered.reader().range = RangeSince::Written;
        assert_eq!(powered.range_since(), RangeSince::Written);
        assert_eq!(powered.range_since(), RangeSince::Stands);
    });
}
