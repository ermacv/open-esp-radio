use super::*;
use crate::radio::over_journal::kept_log;
use oer_portable_machine_model::{JournalPlaces, Unmarked};
use oer_soc_espressif_esp32s31_pac::ownership::AnalogBusPeripherals;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

type Kept = JournalPlaces<'static, FromFacts, Unmarked>;

pub(super) fn radio_domain() -> RadioDomain<Kept> {
    crate::radio::partitions::domain_over(kept_log())
}

/// An analog bus over a journal that nobody reads.
pub(super) fn host_bus() -> crate::radio::places::RadioAnalogBus<Kept> {
    let AnalogBusPeripherals {
        i2c_ana_mst,
        phy_i2c_command_ram,
    } = AnalogBusPeripherals::hooked(kept_log());
    oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus::new(
        i2c_ana_mst,
        phy_i2c_command_ram,
    )
}

/// The PHY's and calibration's holds turn their dependencies on; a release
/// keeps on what the other module still lists.
#[test]
fn the_phy_and_its_calibration_hold_their_dependencies_until_released() {
    use crate::radio::over_journal::with_domain;
    use oer_portable_machine_model::{JournalLog, Unmarked};

    let log = JournalLog::<FromFacts, Unmarked>::new(FromFacts);
    let log = &log;
    with_domain(log, |mut radio| {
        let (phy, calibration) = (ModemClockModule::Phy, ModemClockModule::PhyCalibration);
        radio.acquire_module(phy);
        assert!(radio.module_held(phy));
        assert!(radio.module_dependencies_on(phy).iter().all(|on| *on));
        radio.acquire_module(calibration);
        radio.release_module(calibration);
        // `Pll160AndModemSource` and `WifiBb80x1` stay on for the PHY.
        assert!(radio.module_dependencies_on(phy).iter().all(|on| *on));
        let shared = radio.module_dependencies_on(calibration);
        assert_eq!(shared.iter().filter(|on| **on).count(), 2);
        radio.release_module(phy);
        assert!(!radio.module_held(phy));
        for module in [phy, calibration] {
            assert!(radio.module_dependencies_on(module).iter().all(|on| !*on));
        }
    });
}

/// The pulse is the first two writes, one word held and let go; what the domain keeps in the block
/// follows it, and nothing goes before it.
#[test]
fn the_mac_block_reset_pulses_before_it_writes_back() {
    use crate::radio::over_journal::with_domain;
    use oer_ip_espressif_wifi_mac_block::registers::resets;
    use oer_portable_machine_mmio::{Block, ResetLine, hook::Hooked};
    use oer_portable_machine_model::{Direction, JournalLog, Probe, Unmarked};
    use oer_soc_espressif_esp32s31_pac::{
        dictionaries::Reset, instances, modem_syscon::ModemSysconResets,
    };

    let log = JournalLog::<FromFacts, Unmarked>::new(FromFacts);
    let log = &log;
    let pulsed = with_domain(log, |mut domain| {
        domain.reset_wifi_mac_block(
            crate::radio::phy::PhyChannelWidth::Mhz40SecondaryBelow,
            &super::WifiBusHeld::by_a_module(),
            |line| {
                assert!(log.accesses().is_empty());
                ResetLine::<resets::Mac>::assert(line);
                ResetLine::<resets::Mac>::release(line);
                log.accesses().len()
            },
        )
    });
    let made = log.accesses();
    let is_write =
        |access: &&oer_portable_machine_model::Access| access.direction == Direction::Write;
    let (pulse, back) = made.split_at(pulsed);
    let resets: std::vec::Vec<_> = pulse
        .iter()
        .filter(is_write)
        .map(|write| {
            write.by(|at| {
                ModemSysconResets::<Hooked<'_, Probe, instances::ModemSyscon>>::new(Block::hooked(
                    at,
                ))
                .read_modem_rst_conf()
                .rst_wifimac()
            })
        })
        .collect();
    assert_eq!(resets, [Some(Reset::Asserted), Some(Reset::Released)]);
    assert!(
        back.iter().any(|access| is_write(&access)),
        "the domain's words are written back"
    );
}

/// The take-down's record is kept as the last one; absent before the first.
#[test]
fn the_last_take_down_is_the_one_recorded_last() {
    let mut radio = radio_domain();
    let mut right = PhyStateRight::issued();
    let mut bus = host_bus();
    assert_eq!(radio.last_phy_take_down(), None);
    for record in [
        PhyTakeDown {
            close_control: Written::Made,
        },
        PhyTakeDown {
            close_control: Written::Missed,
        },
    ] {
        radio
            .phy_module(&mut right, &mut bus)
            .record_take_down(record);
        assert_eq!(radio.last_phy_take_down(), Some(record));
    }
    right.returned();
    let _parts = radio.into_parts();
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
/// loan has the domain's registers; and its request is the one of event 48.
#[test]
fn the_pass_s_guard_holds_the_arbiter_s_clock_and_lends_the_domain_s_registers() {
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
        let radio = module.radio();
        assert!(!radio.module_held(ModemClockModule::Coexistence));
        assert!(radio.module_held(ModemClockModule::Phy));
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
        let _held = module.radio().hold_wifi();
        let before = log.accesses().len();
        drop(module.clocked().protecting());
        let under = log.accesses().len() - before;
        module.radio().wifi_held().release();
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
    use crate::radio::over_journal::with_domain;
    use oer_portable_machine_model::{JournalLog, Unmarked};

    for (code, crystal) in [(0, false), (1, true), (2, false), (7, false)] {
        let log = JournalLog::<FromFacts, Unmarked>::new(FromFacts);
        log.fill(code << 23);
        let selected = with_domain(&log, |mut radio| {
            let _powered = radio.hold_wifi().power_up();
            let word = radio
                .registers()
                .radio_phy
                .peripherals
                .modem_lpcon_power
                .read(&())
                .read_wifi_lp_clk_conf();
            (
                word.clk_wifipwr_lp_sel_xtal32k(),
                word.clk_wifipwr_lp_sel_osc_slow(),
            )
        });
        assert_eq!(selected, (crystal, !crystal), "code {code}");
    }
}
