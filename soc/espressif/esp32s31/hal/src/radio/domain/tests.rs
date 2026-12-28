use super::*;
use crate::radio::phy::registration::PhyRegistration;
use crate::system::root::RadioPartitions;

pub(super) fn radio_domain() -> RadioDomain {
    let RadioPartitions { shared, .. } = RadioPartitions::for_host_test();
    RadioDomain::new(shared, PhyRouteState::new(PhyRegistration::new()))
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
    let (_registers, phy) = radio.into_parts();
    assert_eq!(phy.registration_epoch(), Some(epoch));
}

/// A port that records nothing: the held modules are what these tests check.
struct Silent;

impl crate::power::platform::I2cMasterSource for Silent {
    fn set_i2c_master_source(
        &mut self,
        _source: oer_soc_espressif_esp32s31_pac::modem_syscon::clk_conf::ClkI2cMstSel160m,
    ) {
    }
}

impl crate::power::clock::ModemClockPort for Silent {
    fn publish_power_state(&mut self) {}
    fn withdraw_power_state(&mut self) {}
    fn enable_device(&mut self, _device: crate::radio::modem::ModemClockDevice) {}
    fn disable_device(&mut self, _device: crate::radio::modem::ModemClockDevice) {}
}

/// Hold `module`, or release it, over a silent port.
fn step(
    radio: &mut RadioDomain,
    platform: &mut crate::power::test_gates::RecordingGates,
    module: ModemClockModule,
    acquire: bool,
) {
    let state = radio.state_mut();
    let mut execution = ModemExecution {
        port: &mut Silent,
        platform,
    };
    if acquire {
        oer_soc_espressif_family_radio_modem_clock::execution::acquire(
            &mut state.clocks,
            module,
            &mut execution,
        );
    } else {
        oer_soc_espressif_family_radio_modem_clock::execution::release(
            &mut state.clocks,
            module,
            &mut execution,
        );
    }
}

/// The PHY's and calibration's holds turn their dependencies on; a release
/// keeps on what the other module still lists, and a second hold or a
/// release of a module not held changes nothing.
#[test]
fn the_phy_and_its_calibration_hold_their_dependencies_until_released() {
    let mut radio = radio_domain();
    let mut platform = crate::power::test_gates::RecordingGates::new();
    step(&mut radio, &mut platform, ModemClockModule::Phy, true);
    step(&mut radio, &mut platform, ModemClockModule::Phy, true);
    assert!(radio.module_held(ModemClockModule::Phy));
    assert!(
        radio
            .module_dependencies_on(ModemClockModule::Phy)
            .iter()
            .all(|on| *on)
    );
    step(
        &mut radio,
        &mut platform,
        ModemClockModule::PhyCalibration,
        true,
    );
    step(
        &mut radio,
        &mut platform,
        ModemClockModule::PhyCalibration,
        false,
    );
    // `Pll160AndModemSource` and `WifiBb80x1` stay on for the PHY.
    assert!(
        radio
            .module_dependencies_on(ModemClockModule::Phy)
            .iter()
            .all(|on| *on)
    );
    assert_eq!(
        radio
            .module_dependencies_on(ModemClockModule::PhyCalibration)
            .iter()
            .filter(|on| **on)
            .count(),
        2
    );
    step(&mut radio, &mut platform, ModemClockModule::Phy, false);
    step(&mut radio, &mut platform, ModemClockModule::Phy, false);
    assert!(!radio.module_held(ModemClockModule::Phy));
    for module in [ModemClockModule::Phy, ModemClockModule::PhyCalibration] {
        assert!(radio.module_dependencies_on(module).iter().all(|on| !*on));
    }
    assert!(platform.held().is_empty());
    let _parts = radio.into_parts();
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

/// Each view the domain lends the PHY is over the domain's own route
/// state: a registration begun through it is the domain's.
#[test]
fn each_lent_view_is_over_the_domain_s_own_route_state() {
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
    let through_hardware = {
        let mut module = radio.phy_module(&mut right, &mut bus);
        module
            .clocked_for_host_test()
            .hardware()
            .begin_registration()
            .epoch()
    };
    assert_eq!(radio.registration_epoch(), Some(through_hardware));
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
        let _held = module.radio().wifi_clocked();
        let before = log.accesses().len();
        drop(module.clocked().protecting());
        let under = log.accesses().len() - before;
        module.radio().wifi_clocked().release();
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
