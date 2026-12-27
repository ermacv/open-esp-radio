//! The SoftAP TSF lifecycle edges over the journal of register accesses.

use std::collections::BTreeSet;

use oer_soc_espressif_esp32s31_pac::modem_pwr::{
    softap_control, tsf_load_control, value_high, value_low,
};

use crate::radio::ieee80211::registers::over::Registers;

#[test]
fn a_reset_clears_the_load_words_and_restarts_the_domain() {
    let words = Registers::filled(u32::MAX);
    words.owners().power.reset_and_start_softap_tsf();
    // The control word is cleared and set again, and the load request was
    // already set: only the two load words keep a change.
    assert_eq!(
        words.changes(),
        [
            ("modem_pwr", value_low::OFFSET, 0),
            ("modem_pwr", value_high::OFFSET, 0),
        ]
    );
}

#[test]
fn a_reset_from_zero_requests_the_softap_load_and_enables_both_bits() {
    let words = Registers::filled(0);
    words.owners().power.reset_and_start_softap_tsf();
    assert_eq!(
        words.changed(),
        BTreeSet::from([
            ("modem_pwr", softap_control::OFFSET),
            ("modem_pwr", tsf_load_control::OFFSET),
        ])
    );
    let registers = words.owners();
    let control = registers.power.aux_tsf_control.read_softap_control();
    assert!(control.tsf_enable() && control.bit_30_opaque());
    assert_eq!(control.tbtt_ahead_time(), 0);
    assert_eq!(control.bits_16_24_opaque().get(), 0);
    assert!(
        !(control.tbtt_rf_control_enable()
            || control.tbtt_enable()
                == oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::Run::Running
            || control.bit_27_opaque()
            || control.tbtt_modem_wakeup_enable()
            || control.tbtt_soc_wakeup_enable())
    );
    let load = registers.power.tsf_load.read_tsf_load_control();
    assert!(load.load_softap_tsf());
    assert!(!(load.load_station_tsf() || load.load_station_tbtt_target()));
}

#[test]
fn a_stop_clears_both_high_control_bits() {
    let words = Registers::filled(u32::MAX);
    words.owners().power.stop_softap_tsf();
    let changes = words.changes();
    assert_eq!(changes.len(), 1);
    let registers = words.owners();
    let control = registers.power.aux_tsf_control.read_softap_control();
    assert!(!(control.tsf_enable() || control.bit_30_opaque()));
    assert_eq!(control.tbtt_ahead_time(), u16::MAX);
    assert_eq!(control.bits_16_24_opaque().get(), 0x1ff);
    assert!(
        control.tbtt_rf_control_enable()
            && control.tbtt_enable()
                == oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::Run::Running
            && control.bit_27_opaque()
            && control.tbtt_modem_wakeup_enable()
            && control.tbtt_soc_wakeup_enable()
    );
}
