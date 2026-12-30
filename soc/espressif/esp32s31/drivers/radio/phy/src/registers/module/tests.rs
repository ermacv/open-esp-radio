use oer_soc_espressif_esp32s31_drivers_radio_clocks::{hooked::ModemClockModule, hooked::holds};

use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

/// The calibration guard over a domain on a journal: the calibration
/// module held while it lives, released at its end, the PHY module's
/// hold untouched.
#[test]
fn the_calibration_guard_releases_the_calibration_module() {
    use crate::hooked::with_phy_module;
    use oer_portable_machine_model::JournalLog;

    let log = JournalLog::new(FromFacts);
    let (inside, after, phy) = with_phy_module(&log, |mut module, _sensor| {
        let mut clocked = module.clocked();
        let from = log.accesses().len();
        let calibrating = clocked.calibrating();
        let inside = log.accesses().len() > from;
        drop(calibrating);
        (
            inside,
            holds(module.clocks(), ModemClockModule::PhyCalibration),
            holds(module.clocks(), ModemClockModule::Phy),
        )
    });
    assert!(inside, "the module's clocks go on");
    assert!(!after, "the guard's end releases the calibration module");
    assert!(
        phy,
        "the PHY module's hold is the PHY's guard's, not this one's"
    );
}

/// A take-down with RF closed: the frame switches the clocks on for its writes and off behind
/// them, as it leaves them where it found them on.
#[test]
fn a_take_down_with_the_clocks_off_switches_them_on_for_its_body() {
    use crate::hooked::with_phy_module;
    use oer_portable_machine_model::JournalLog;
    use oer_soc_espressif_esp32s31_testing_models::radio::RegModemClkEn;
    use oer_soc_espressif_esp32s31_testing_models::radio::modem_bus_clock;

    let log = JournalLog::new(FromFacts);
    let body = with_phy_module(&log, |mut module, _sensor| {
        assert!(!holds(module.clocks(), ModemClockModule::Phy));
        module.take_down(|_hardware| modem_bus_clock(&log))
    });
    assert_eq!(body, Some(RegModemClkEn::Enabled));
    assert_eq!(modem_bus_clock(&log), Some(RegModemClkEn::Disabled));
}

/// Two guards of a pass inside the PHY's module do not stand at once:
/// each borrows the view (`Clocked::calibrating`, `Clocked::protecting`), so one module is
/// held once. Each opening after the first is as the first.
#[test]
fn a_second_calibration_makes_the_first_one_s_accesses() {
    use crate::hooked::with_phy_module;
    use oer_portable_machine_model::JournalLog;

    let log = JournalLog::new(FromFacts);
    with_phy_module(&log, |mut module, _sensor| {
        let mut clocked = module.clocked();
        let mut from = log.accesses().len();
        let mut one = || {
            drop(clocked.calibrating());
            let made = log.accesses().split_off(from);
            from = log.accesses().len();
            made.iter()
                .map(|access| (access.place(), access.direction))
                .collect::<std::vec::Vec<_>>()
        };
        let first = one();
        assert!(!first.is_empty());
        assert_eq!(one(), first);
    });
}

/// The take-down's frame over a domain on a journal whose clock words
/// answer what was written: the module's clock held before it (as a
/// registration holds it), and after it the modem's register bus clock,
/// which the module's last release closes last, reads disabled again.
#[test]
fn the_take_down_frame_releases_the_module_s_clock() {
    use crate::hooked::with_phy_module;
    use oer_portable_machine_model::JournalLog;
    use oer_soc_espressif_esp32s31_testing_models::radio::RegModemClkEn;
    use oer_soc_espressif_esp32s31_testing_models::radio::modem_bus_clock;

    let log = JournalLog::new(FromFacts);
    let (held, body) = with_phy_module(&log, |mut module, _sensor| {
        let _clocked = module.clocked();
        let held = modem_bus_clock(&log);
        let body = module.take_down(|_hardware| modem_bus_clock(&log));
        (held, body)
    });
    assert_eq!(held, Some(RegModemClkEn::Enabled));
    assert_eq!(body, Some(RegModemClkEn::Enabled), "the body runs clocked");
    assert_eq!(modem_bus_clock(&log), Some(RegModemClkEn::Disabled));
}

/// A reading at rest has the PHY's module held for its length and no longer, and writes the clocks'
/// words alone.
#[test]
fn a_reading_at_rest_is_made_with_the_clocks_on_and_writes_no_word_of_the_front_end() {
    use crate::hooked::with_phy_module;
    use oer_portable_machine_model::{Direction, JournalLog};
    use oer_soc_espressif_esp32s31_testing_models::radio::{RegModemClkEn, modem_bus_clock};
    use oer_soc_espressif_esp32s31_testing_models::regions;

    let log = JournalLog::new(FromFacts);
    let clocked = with_phy_module(&log, |mut module, _sensor| {
        module.read_front_end(|front_end| {
            let _ = front_end.receive_dc_offset.observe_control();
            let _ = front_end.baseband.observe_txdc_power_detector();
            modem_bus_clock(&log)
        })
    });
    assert_eq!(clocked, Some(RegModemClkEn::Enabled));
    assert_eq!(modem_bus_clock(&log), Some(RegModemClkEn::Disabled));
    let of_the_front_end: std::vec::Vec<_> = log
        .accesses()
        .iter()
        .filter(|access| access.region == regions::fe::REGION)
        .map(|access| access.direction)
        .collect();
    assert_eq!(of_the_front_end, [Direction::Read; 3]);
}

/// The pass's guard holds the coexistence's clock for its life, by itself where nobody else does; its
/// loan has the PHY's registers; and its request is the one of event 48.
#[test]
fn the_pass_s_guard_holds_the_arbiter_s_clock_and_lends_the_phy_s_registers() {
    use crate::hooked::with_phy_module;
    use oer_ip_espressif_coex_block::grant_protect::Priority;
    use oer_portable_machine_model::{Direction, JournalLog};
    use oer_soc_espressif_esp32s31_testing_models::regions;

    let log = JournalLog::new(FromFacts);
    let requests = || {
        let accesses = log.accesses();
        let of_the_block = accesses.iter().filter(|access| {
            access.region == regions::coex::REGION && access.direction == Direction::Write
        });
        of_the_block.count()
    };
    with_phy_module(&log, |mut module, _sensor| {
        let mut clocked = module.clocked();
        assert_eq!(requests(), 0);
        {
            let mut protecting = clocked.protecting();
            let mut loan = protecting.loan();
            let (hardware, mut grant) = loan.hardware_and_grant();
            let before = log.accesses().len();
            crate::registers::prelude::configure_fixed_xtal_40mhz(hardware);
            assert!(log.accesses().len() > before);
            let requested = grant.request(Priority::constant::<15>());
            assert_eq!(requests(), 6);
            drop(requested);
            assert_eq!(requests(), 8);
        }
        let radio = module.clocks();
        assert!(!holds(radio, ModemClockModule::Coexistence));
        assert!(holds(radio, ModemClockModule::Phy));
        module.clocked().release();
    });
}

/// Where Wi-Fi's module holds the arbiter's clock, the pass's guard writes nothing of the clocks.
#[test]
fn under_wifi_the_pass_s_guard_writes_no_clock() {
    use crate::hooked::with_phy_module;
    use oer_portable_machine_model::JournalLog;

    let log = JournalLog::new(FromFacts);
    let written = with_phy_module(&log, |mut module, _sensor| {
        module.clocked();
        let held = module.clocks().switch_wifi_on();
        let before = log.accesses().len();
        drop(module.clocked().protecting());
        let under = log.accesses().len() - before;
        module.clocks().switch_wifi_off(&held);
        let before = log.accesses().len();
        drop(module.clocked().protecting());
        let alone = log.accesses().len() - before;
        module.clocked().release();
        (under, alone)
    });
    assert_eq!(written.0, 0);
    assert_ne!(
        written.1, 0,
        "the clock goes on and off where nobody else holds it"
    );
}
