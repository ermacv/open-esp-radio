//! The analog bus master's clock: on opens the gate and selects the 160 MHz
//! source; its end writes the two known values and keeps every other bit.
use super::{AnalogMasterClock, LowPowerGates, ModemGates};
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::ClockGate, instances, modem_lpcon::ModemLpconChipClocks,
    modem_syscon::ModemSysconClocks, modem_syscon::clk_conf::ClkI2cMstSel160m,
};
use std::{vec, vec::Vec};

fn words(size: usize, fill: u32) -> Vec<u32> {
    vec![fill; size / 4]
}

/// The gate's and the select's fields as the hardware has them.
fn fields(lpcon: &mut [u32], syscon: &mut [u32]) -> (ClockGate, ClkI2cMstSel160m) {
    let gate = ModemLpconChipClocks::host(lpcon).expect("memory holds the word");
    let select = ModemSysconClocks::host(syscon).expect("memory holds the word");
    (
        gate.read_clk_conf().clk_i2c_mst_en(),
        select.read_clk_conf().clk_i2c_mst_sel_160m(),
    )
}

#[test]
fn on_opens_the_gate_and_selects_the_source_and_its_end_writes_both_back() {
    // Every other bit set in a pattern; the two fields at their reset values.
    let mut lpcon = words(instances::modem_lpcon::SIZE, 0xa5a5_a5a0);
    let mut syscon = words(instances::modem_syscon::SIZE, 0xa5a5_a5a5);
    let (lpcon_before, syscon_before) = (lpcon.clone(), syscon.clone());
    assert_eq!(
        fields(&mut lpcon, &mut syscon),
        (ClockGate::Disabled, ClkI2cMstSel160m::Default)
    );
    {
        let mut clock = AnalogMasterClock::new(
            LowPowerGates::new(
                ModemLpconChipClocks::host(&mut lpcon).expect("memory holds the word"),
            ),
            ModemGates::new(ModemSysconClocks::host(&mut syscon).expect("memory holds the word")),
        );
        let on = clock.on();
        assert_eq!(
            on.fields(),
            (ClockGate::Enabled, ClkI2cMstSel160m::I2cMst160m)
        );
    }
    // The end wrote the two reset values and touched nothing else.
    assert_eq!(lpcon, lpcon_before);
    assert_eq!(syscon, syscon_before);
}

#[test]
fn the_end_writes_the_known_values_whatever_it_found() {
    // The gate open and the source selected before the guard, as the
    // vendor's loader leaves them: the end writes the clock off all the same.
    let mut lpcon = words(instances::modem_lpcon::SIZE, u32::MAX);
    let mut syscon = words(instances::modem_syscon::SIZE, u32::MAX);
    {
        let mut clock = AnalogMasterClock::new(
            LowPowerGates::new(
                ModemLpconChipClocks::host(&mut lpcon).expect("memory holds the word"),
            ),
            ModemGates::new(ModemSysconClocks::host(&mut syscon).expect("memory holds the word")),
        );
        let _on = clock.on();
    }
    assert_eq!(
        fields(&mut lpcon, &mut syscon),
        (ClockGate::Disabled, ClkI2cMstSel160m::Default)
    );
}

#[test]
fn the_bus_runs_its_clock_for_its_lend_and_writes_a_field_through_it() {
    use super::AnalogBus;
    /// Some byte of host 0's, with a value of a field in it.
    const FIELD: oer_portable_bus_byte_registers::FieldValue<
        oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Request,
    > = const {
        match oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field(
            oer_soc_espressif_esp32s31_pac::analog_i2c::mpll::ir_cal_ext_cap::IR_CAL_EXT_CAP,
        ) {
            Some(field) => match field.place(3) {
                Some(value) => value,
                None => panic!("3 fits the field"),
            },
            None => panic!("a host serves the block"),
        }
    };
    use oer_portable_time_values::Duration;
    use oer_soc_espressif_esp32s31_pac::{
        i2c_ana_mst::I2cAnaMst, i2c_ana_mst::dictionaries::ReadWrite,
        i2c_ana_mst_mem::PhyI2cCommandRam,
    };
    use oer_soc_espressif_family_boot::wait::{BootBudget, BootDeadline, BootWait};

    /// The boot's clock over the test's virtual time: each reading one
    /// microsecond on, so a wait that never ends meets its bound.
    struct Ticking(oer_portable_time_model::VirtualClock);
    impl oer_portable_time_contracts_clock::Clock<oer_soc_espressif_family_boot::wait::Boot>
        for Ticking
    {
        fn now(&self) -> oer_soc_espressif_family_boot::wait::BootInstant {
            let now = self
                .0
                .advance(Duration::from_micros(1))
                .expect("the test's virtual time does not overflow");
            oer_soc_espressif_family_boot::wait::BootInstant::from_micros(now.as_micros())
        }
    }
    let mut master = words(instances::i2c_ana_mst::SIZE, 0);
    let mut command_memory = words(instances::i2c_ana_mst_mem::SIZE, 0);
    let mut lpcon = words(instances::modem_lpcon::SIZE, 0);
    let mut syscon = words(instances::modem_syscon::SIZE, 0);
    let budget = BootBudget::below(Duration::from_millis(10), Duration::from_secs(9))
        .expect("the budget lies below the watchdog");
    let wait = BootWait::new("analog", Duration::from_millis(1)).expect("a nonzero bound");
    let clock = Ticking(oer_portable_time_model::VirtualClock::new());
    let deadline =
        BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&clock, budget);
    {
        let mut bus = AnalogBus::new(
            oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus::new(
                I2cAnaMst::host(&mut master).expect("memory holds the block"),
                PhyI2cCommandRam::host(&mut command_memory).expect("memory holds the block"),
            ),
            AnalogMasterClock::new(
                LowPowerGates::new(
                    ModemLpconChipClocks::host(&mut lpcon).expect("memory holds the word"),
                ),
                ModemGates::new(
                    ModemSysconClocks::host(&mut syscon).expect("memory holds the word"),
                ),
            ),
        );
        let mut on = bus.on();
        assert_eq!(
            on._clock.fields(),
            (ClockGate::Enabled, ClkI2cMstSel160m::I2cMst160m)
        );
        assert_eq!(
            oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::write_field(
                on.master(),
                FIELD,
                deadline.bounded(wait)
            ),
            Ok(())
        );
    }
    let command = I2cAnaMst::host(&mut master)
        .expect("memory holds the block")
        .read_i2c0_ctrl();
    assert_eq!(
        (
            command.slave_addr(),
            command.slave_reg_addr(),
            command.read_write(),
            command.data()
        ),
        (0x0b, 1, ReadWrite::Write, 3)
    );
    assert_eq!(
        fields(&mut lpcon, &mut syscon),
        (ClockGate::Disabled, ClkI2cMstSel160m::Default)
    );
}
