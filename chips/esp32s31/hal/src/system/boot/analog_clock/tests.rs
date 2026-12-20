//! The analog bus master's clock: on opens the gate and selects the 160 MHz
//! source; its end writes the two known values and keeps every other bit.
use super::AnalogMasterClock;
use oer_chips_esp32s31_pac::{
    dictionaries::ClockGate, instances, modem_lpcon::ModemLpconChipClocks,
    modem_syscon::ModemSysconClockReset, modem_syscon::clk_conf::ClkI2cMstSel160m,
};
use std::{vec, vec::Vec};

fn words(size: usize, fill: u32) -> Vec<u32> {
    vec![fill; size / 4]
}

/// The gate's and the select's fields as the hardware has them.
fn fields(lpcon: &mut [u32], syscon: &mut [u32]) -> (ClockGate, ClkI2cMstSel160m) {
    let gate = ModemLpconChipClocks::host(lpcon).expect("memory holds the word");
    let select = ModemSysconClockReset::host(syscon).expect("memory holds the word");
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
            ModemLpconChipClocks::host(&mut lpcon).expect("memory holds the word"),
            ModemSysconClockReset::host(&mut syscon).expect("memory holds the word"),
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
            ModemLpconChipClocks::host(&mut lpcon).expect("memory holds the word"),
            ModemSysconClockReset::host(&mut syscon).expect("memory holds the word"),
        );
        let _on = clock.on();
    }
    assert_eq!(
        fields(&mut lpcon, &mut syscon),
        (ClockGate::Disabled, ClkI2cMstSel160m::Default)
    );
}
