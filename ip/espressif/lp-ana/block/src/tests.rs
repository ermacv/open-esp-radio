//! The detector's atoms over host memory: each writes its own fields and
//! keeps every other bit of its words.

use std::vec;

use super::*;

const SETTINGS: Mode0Settings = Mode0Settings {
    interrupt_wait: Cycles::constant::<2>(),
    reset_wait: Cycles::constant::<0x3ff>(),
    flash: BodMode0CloseFlashEna::FlashSuspended,
    rf: BodMode0PdRfEna::RfPoweredDown,
    reset: BodMode0ResetEna::Reset,
    reset_level: BodMode0ResetSel::System,
};

fn words() -> std::vec::Vec<u32> {
    vec![0; registers::SIZE / 4]
}

#[test]
fn mode_0_s_configuration_writes_each_setting_and_leaves_the_event_disarmed() {
    let mut words = words();
    BrownoutDetector::new(Brownout::host(&mut words).expect("memory holds the part"))
        .configure_mode0(SETTINGS);
    let view = Brownout::host(&mut words).expect("memory holds the part");
    let mode0 = view.read_bod_mode0_cntl();
    assert_eq!(
        (
            mode0.bod_mode0_intr_wait(),
            mode0.bod_mode0_reset_wait(),
            mode0.bod_mode0_close_flash_ena(),
            mode0.bod_mode0_pd_rf_ena(),
            mode0.bod_mode0_reset_ena(),
            mode0.bod_mode0_reset_sel(),
            mode0.bod_mode0_cnt_clr(),
            mode0.bod_mode0_intr_ena(),
        ),
        (
            SETTINGS.interrupt_wait.0,
            SETTINGS.reset_wait.0,
            BodMode0CloseFlashEna::FlashSuspended,
            BodMode0PdRfEna::RfPoweredDown,
            BodMode0ResetEna::Reset,
            BodMode0ResetSel::System,
            false,
            false
        )
    );
}

#[test]
fn mode_1_goes_to_software_with_its_reset_disarmed() {
    let mut words = words();
    {
        let mut view = Brownout::host(&mut words).expect("memory holds the part");
        view.modify_fib_enable(|w| {
            w.set_bod_mode1_fib();
        });
        view.modify_bod_mode1_cntl(|w| {
            w.set_bod_mode1_reset_ena();
        });
    }
    BrownoutDetector::new(Brownout::host(&mut words).expect("memory holds the part"))
        .configure_mode0(SETTINGS);
    let view = Brownout::host(&mut words).expect("memory holds the part");
    assert!(!view.read_fib_enable().bod_mode1_fib());
    assert!(!view.read_bod_mode1_cntl().bod_mode1_reset_ena());
}

#[test]
fn the_other_value_of_each_dictionary_is_written_as_given() {
    let mut words = words();
    BrownoutDetector::new(Brownout::host(&mut words).expect("memory holds the part"))
        .configure_mode0(Mode0Settings {
            flash: BodMode0CloseFlashEna::FlashLeftOn,
            rf: BodMode0PdRfEna::RfLeftOn,
            reset: BodMode0ResetEna::NoReset,
            reset_level: BodMode0ResetSel::Chip,
            ..SETTINGS
        });
    let view = Brownout::host(&mut words).expect("memory holds the part");
    let mode0 = view.read_bod_mode0_cntl();
    assert_eq!(
        (
            mode0.bod_mode0_close_flash_ena(),
            mode0.bod_mode0_pd_rf_ena(),
            mode0.bod_mode0_reset_ena(),
            mode0.bod_mode0_reset_sel(),
        ),
        (
            BodMode0CloseFlashEna::FlashLeftOn,
            BodMode0PdRfEna::RfLeftOn,
            BodMode0ResetEna::NoReset,
            BodMode0ResetSel::Chip
        )
    );
}

#[test]
fn the_event_s_enable_sets_its_bit_alone() {
    let mut words = words();
    BrownoutDetector::new(Brownout::host(&mut words).expect("memory holds the part"))
        .configure_mode0(SETTINGS);
    let before = Brownout::host(&mut words)
        .expect("memory holds the part")
        .read_bod_mode0_cntl();
    BrownoutDetector::new(Brownout::host(&mut words).expect("memory holds the part"))
        .enable_event();
    let after = Brownout::host(&mut words)
        .expect("memory holds the part")
        .read_bod_mode0_cntl();
    assert!(!before.bod_mode0_intr_ena());
    assert!(after.bod_mode0_intr_ena());
    assert_eq!(
        (
            after.bod_mode0_intr_wait(),
            after.bod_mode0_reset_wait(),
            after.bod_mode0_reset_sel()
        ),
        (
            before.bod_mode0_intr_wait(),
            before.bod_mode0_reset_wait(),
            before.bod_mode0_reset_sel()
        )
    );
}
