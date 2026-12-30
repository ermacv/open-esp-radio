use super::*;
use crate::radio::over_journal::clocks_and_phy;
use oer_portable_machine_model::{JournalLog, Unmarked};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

/// The PHY's and calibration's holds turn their dependencies on; a release
/// keeps on what the other module still lists.
#[test]
fn the_phy_and_its_calibration_hold_their_dependencies_until_released() {
    let log = JournalLog::<FromFacts, Unmarked>::new(FromFacts);
    let log = &log;
    let mut radio = clocks_and_phy(log).clocks;
    let (phy, calibration) = (ModemClockModule::Phy, ModemClockModule::PhyCalibration);
    radio.acquire(phy);
    assert!(radio.holds(phy));
    assert!(radio.module_dependencies_on(phy).iter().all(|on| *on));
    radio.acquire(calibration);
    radio.release(calibration);
    // `Pll160AndModemSource` and `WifiBb80x1` stay on for the PHY.
    assert!(radio.module_dependencies_on(phy).iter().all(|on| *on));
    let shared = radio.module_dependencies_on(calibration);
    assert_eq!(shared.iter().filter(|on| **on).count(), 2);
    radio.release(phy);
    assert!(!radio.holds(phy));
    for module in [phy, calibration] {
        assert!(radio.module_dependencies_on(module).iter().all(|on| !*on));
    }
}

/// A reading at rest has the PHY's module held for its length and no longer, and writes the clocks'
/// words alone.
#[test]
fn a_reading_at_rest_is_made_with_the_clocks_on_and_writes_no_word_of_the_front_end() {
    use crate::radio::over_journal::with_phy_module;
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

/// The MAC's reset is held by its own line of the modem's reset word: what the unit's
/// code asks for before it pulses it.
#[test]
fn the_macs_reset_is_its_own_line() {
    use oer_ip_espressif_wifi_mac_block::registers::resets;
    use oer_portable_machine_mmio::{At, ResetBy};
    use oer_soc_espressif_esp32s31_pac::{
        instances::{ModemSyscon, WifiMac},
        modem_syscon::ModemSysconResetsWifiMac,
    };
    fn held<L, P: ResetBy<resets::Mac, L>>() {}
    held::<ModemSysconResetsWifiMac<'_, At<ModemSyscon>>, At<WifiMac>>();
}

/// The pass's guard holds the coexistence's clock for its life, by itself where nobody else does; its
/// loan has the PHY's registers; and its request is the one of event 48.
#[test]
fn the_pass_s_guard_holds_the_arbiter_s_clock_and_lends_the_phy_s_registers() {
    use crate::radio::over_journal::with_phy_module;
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
            crate::radio::phy::prelude::configure_fixed_xtal_40mhz(hardware);
            assert!(log.accesses().len() > before);
            let requested = grant.request(Priority::constant::<15>());
            assert_eq!(requests(), 6);
            drop(requested);
            assert_eq!(requests(), 8);
        }
        let radio = module.clocks();
        assert!(!radio.holds(ModemClockModule::Coexistence));
        assert!(radio.holds(ModemClockModule::Phy));
        module.clocked().release();
    });
}

/// Where Wi-Fi's module holds the arbiter's clock, the pass's guard writes nothing of the clocks.
#[test]
fn under_wifi_the_pass_s_guard_writes_no_clock() {
    use crate::radio::over_journal::with_phy_module;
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

/// Wi-Fi's low-power clock follows the RTC's slow clock: the crystal where it runs from it, and the
/// oscillator for every other source, one with no name among them. Bits 25:23 hold it.
///
/// SOURCE: ESP_IDF_4D59230D_S31_WIFI_LOW_POWER_CLOCK.
#[test]
fn wifi_s_low_power_clock_follows_the_rtc_s() {
    for (code, crystal) in [(0, false), (1, true), (2, false), (7, false)] {
        let log = JournalLog::<FromFacts, Unmarked>::new(FromFacts);
        log.fill(code << 23);
        let mut radio = clocks_and_phy(&log).clocks;
        let selected = {
            let _held = radio.switch_wifi_on();
            let word = radio
                .parts
                .modem_lpcon_power
                .read(&())
                .read_wifi_lp_clk_conf();
            (
                word.clk_wifipwr_lp_sel_xtal32k(),
                word.clk_wifipwr_lp_sel_osc_slow(),
            )
        };
        assert_eq!(selected, (crystal, !crystal), "code {code}");
    }
}

/// Wi-Fi's power-down takes back all its power-up wrote, the low-power clock's
/// selection among it: every word of the two holds at the end what it held.
#[test]
fn the_power_down_leaves_every_word_as_the_power_up_found_it() {
    use oer_portable_machine_model::{Access, Direction};

    let log = JournalLog::<FromFacts, Unmarked>::new(FromFacts);
    log.begins_at_the_reset();
    let mut radio = clocks_and_phy(&log).clocks;
    let mut clocked = radio.hold_wifi();
    let from = log.accesses().len();
    clocked.power_up();
    let up = log.accesses().len();
    clocked.power_down();
    assert!(log.accesses().len() > up);
    let made = log.accesses().split_off(from);
    for word in &made {
        let same = |access: &&Access| access.place() == word.place();
        // Nothing is written unread, so the first access found the word.
        let (Some(found), Some(left)) = (made.iter().find(same), made.iter().rfind(same)) else {
            panic!("the word itself is among them");
        };
        assert_eq!(found.direction, Direction::Read, "{word:?}");
        assert!(found.has_the_word_of(left), "{found:?} {left:?}");
    }
}
