use super::*;
use crate::radio::phy::registration::PhyRegistration;
use crate::system::root::RadioPartitions;

pub(super) fn radio_domain() -> RadioDomain {
    let RadioPartitions { shared, .. } = RadioPartitions::for_host_test();
    RadioDomain::new(
        shared,
        PhyRouteState::new(PhyRegistration::new()),
        crate::system::root::host_reference(),
    )
}

/// The analog bus of a host test's fictitious root: no test reaches a
/// register through it.
pub(super) fn host_bus() -> oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus {
    RadioPartitions::for_host_test().analog
}

#[test]
fn registration_epoch_persists_in_the_domain() {
    let mut radio = radio_domain();
    let epoch = {
        let domain = &mut radio;
        assert_eq!(domain.registration_epoch(), None);
        // Protocol transactions and PHY operations borrow the same owner.
        let _shared = domain.registers().radio_phy();
        domain.begin_registration_for_host_test().epoch()
    };
    let domain = &mut radio;
    assert_eq!(domain.registration_epoch(), Some(epoch));
    let (_registers, phy, _reference) = radio.into_parts();
    assert_eq!(phy.registration_epoch(), Some(epoch));
}

/// The PHY's and calibration's holds turn their dependencies on; a release
/// keeps on what the other module still lists.
#[test]
fn the_phy_and_its_calibration_hold_their_dependencies_until_released() {
    use crate::radio::phy::registers::journal::{RadioMemories, with_domain};
    use oer_portable_machine_model::{AsWritten, JournalLog, Unmarked};

    let mut log = JournalLog::<AsWritten, Unmarked>::new(AsWritten);
    let memories = RadioMemories::new(&mut log, 0);
    let log = &log;
    with_domain(log, memories, |mut radio| {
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
    })
    .expect("each memory holds its block's window");
}

/// The pulse is the first two writes, one word held and let go; what the domain keeps in the block
/// follows it, and nothing goes before it.
#[test]
fn the_mac_block_reset_pulses_before_it_writes_back() {
    use crate::radio::phy::registers::journal::{RadioMemories, with_domain};
    use oer_ip_espressif_wifi_mac_block::registers::resets;
    use oer_portable_machine_mmio::ResetLine;
    use oer_portable_machine_model::{AsWritten, Direction, JournalLog, Unmarked};
    use oer_soc_espressif_esp32s31_testing_models::regions;

    let mut log = JournalLog::<AsWritten, Unmarked>::new(AsWritten);
    let memories = RadioMemories::new(&mut log, 0);
    let log = &log;
    let pulsed = with_domain(log, memories, |mut domain| {
        domain.reset_wifi_mac_block(
            crate::radio::phy::PhyChannelWidth::Mhz40SecondaryBelow,
            |line| {
                assert!(log.accesses().is_empty());
                ResetLine::<resets::Mac>::assert(line);
                ResetLine::<resets::Mac>::release(line);
                log.accesses().len()
            },
        )
    })
    .expect("each memory holds its block's window");
    let made = log.accesses();
    let writes = |accesses: &[oer_portable_machine_model::Access]| {
        accesses
            .iter()
            .filter(|access| access.direction == Direction::Write)
            .map(|access| (access.region, access.value))
            .collect::<std::vec::Vec<_>>()
    };
    let (pulse, back) = made.split_at(pulsed);
    assert_eq!(
        writes(pulse),
        [
            (regions::modem_syscon::REGION, 0x200),
            (regions::modem_syscon::REGION, 0)
        ]
    );
    assert!(
        !writes(back).is_empty(),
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

/// The registers lent at rest are over the domain's own route
/// state: a registration begun through them is the domain's. The clocked view's are the next test's.
#[test]
fn the_registers_at_rest_are_over_the_domain_s_own_route_state() {
    use crate::system::owner::PhyInitializationAccess;
    let mut radio = radio_domain();
    let mut right = PhyStateRight::issued();
    let mut bus = host_bus();
    let through_rest = radio
        .phy_module(&mut right, &mut bus)
        .registers_at_rest()
        .reborrow()
        .begin_registration()
        .epoch();
    assert_eq!(radio.registration_epoch(), Some(through_rest));
    right.returned();
    let _parts = radio.into_parts();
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

/// The pass's guard holds the coexistence's clock for its life, by itself where nobody else does; a
/// registration begun through its loan is the domain's; and its request is the one of event 48.
#[test]
fn the_pass_s_guard_holds_the_arbiter_s_clock_and_lends_the_domain_s_registers() {
    use crate::radio::phy::registers::journal::{RadioMemories, with_phy_module};
    use crate::system::owner::PhyInitializationAccess as _;
    use oer_ip_espressif_coex_block::grant_protect::Priority;
    use oer_portable_machine_model::{AsWritten, Direction, JournalLog};
    use oer_soc_espressif_esp32s31_testing_models::regions;

    let mut log = JournalLog::new(AsWritten);
    let memories = RadioMemories::new(&mut log, 0);
    let requests = || {
        let accesses = log.accesses();
        let of_the_block = accesses.iter().filter(|access| {
            access.region == regions::coex::REGION && access.direction == Direction::Write
        });
        of_the_block.count()
    };
    with_phy_module(&log, memories, |mut module, _sensor| {
        let mut clocked = module.clocked();
        let clocked_epoch = clocked.hardware().begin_registration().epoch();
        assert_eq!(requests(), 0);
        let through = {
            let mut protecting = clocked.protecting();
            let mut loan = protecting.loan();
            let (hardware, mut grant) = loan.hardware_and_grant();
            let through = hardware.begin_registration().epoch();
            let requested = grant.request(Priority::constant::<15>());
            assert_eq!(requests(), 6);
            drop(requested);
            assert_eq!(requests(), 8);
            through
        };
        let radio = module.radio();
        assert_eq!(radio.registration_epoch(), Some(through));
        assert_ne!(through, clocked_epoch);
        assert!(!radio.module_held(ModemClockModule::Coexistence));
        assert!(radio.module_held(ModemClockModule::Phy));
        module.clocked().release();
    })
    .expect("each memory holds its block's window");
}

/// Where Wi-Fi's module holds the arbiter's clock, the pass's guard writes nothing of the clocks.
#[test]
fn under_wifi_the_pass_s_guard_writes_no_clock() {
    use crate::radio::phy::registers::journal::{RadioMemories, with_phy_module};
    use oer_portable_machine_model::{AsWritten, JournalLog};

    let mut log = JournalLog::new(AsWritten);
    let memories = RadioMemories::new(&mut log, 0);
    let written = with_phy_module(&log, memories, |mut module, _sensor| {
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
    })
    .expect("each memory holds its block's window");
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
    use crate::radio::phy::registers::journal::{RadioMemories, with_domain};
    use oer_portable_machine_model::{AsWritten, JournalLog, Unmarked};

    for (code, crystal) in [(0, false), (1, true), (2, false), (7, false)] {
        let mut log = JournalLog::<AsWritten, Unmarked>::new(AsWritten);
        let memories = RadioMemories::new(&mut log, code << 23);
        let selected = with_domain(&log, memories, |mut radio| {
            let _powered = radio.hold_wifi().power_up();
            let word = radio
                .registers()
                .radio_phy
                .peripherals
                .modem_lpcon_power
                .wifi();
            (
                word.clk_wifipwr_lp_sel_xtal32k(),
                word.clk_wifipwr_lp_sel_osc_slow(),
            )
        })
        .expect("each memory holds its block's window");
        assert_eq!(selected, (crystal, !crystal), "code {code}");
    }
}
