use super::*;
use crate::radio::over_journal::clocks;
use oer_portable_machine_model::{JournalLog, Unmarked};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

/// The PHY's and calibration's holds turn their dependencies on; a release
/// keeps on what the other module still lists.
#[test]
fn the_phy_and_its_calibration_hold_their_dependencies_until_released() {
    let log = JournalLog::<FromFacts, Unmarked>::new(FromFacts);
    let log = &log;
    let mut radio = clocks(log);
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

/// Wi-Fi's low-power clock follows the RTC's slow clock: the crystal where it runs from it, and the
/// oscillator for every other source, one with no name among them. Bits 25:23 hold it.
///
/// SOURCE: ESP_IDF_4D59230D_S31_WIFI_LOW_POWER_CLOCK.
#[test]
fn wifi_s_low_power_clock_follows_the_rtc_s() {
    for (code, crystal) in [(0, false), (1, true), (2, false), (7, false)] {
        let log = JournalLog::<FromFacts, Unmarked>::new(FromFacts);
        log.fill(code << 23);
        let mut radio = clocks(&log);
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
    let mut radio = clocks(&log);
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
