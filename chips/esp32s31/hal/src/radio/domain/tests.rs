use super::*;
use crate::radio::phy::registration::PhyRegistration;
use crate::system::root::RadioPartitions;

pub(super) fn radio_domain() -> RadioDomain {
    let RadioPartitions { shared, .. } = RadioPartitions::for_host_test();
    RadioDomain::new(shared, PhyRouteState::new(PhyRegistration::new()))
}

/// The analog bus of a host test's fictitious root: no test reaches a
/// register through it.
pub(super) fn host_bus() -> crate::radio::phy::registers::AnalogBus {
    RadioPartitions::for_host_test().analog
}

#[test]
fn registration_epoch_persists_in_the_domain() {
    let mut radio = radio_domain();
    let epoch = {
        let domain = &mut radio;
        assert_eq!(domain.registration_epoch(), None);
        // Protocol transactions and PHY operations borrow the same owner.
        let _shared = domain.registers_mut().radio_phy();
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
        _source: oer_chips_esp32s31_pac::modem_syscon::clk_conf::ClkI2cMstSel160m,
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
        oer_chips_family_radio_modem_clock::execution::acquire(
            &mut state.clocks,
            module,
            &mut execution,
        );
    } else {
        oer_chips_family_radio_modem_clock::execution::release(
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

#[test]
fn the_phy_grant_protect_request_cannot_be_withdrawn_before_it_is_programmed() {
    let mut radio = radio_domain();
    let domain = &mut radio;
    assert!(!domain.phy_grant_protected());
    // Rejected before any register access.
    assert_eq!(
        domain.release_phy_grant_protect(),
        Err(crate::radio::coex::PhyGrantProtectError::NotProtected)
    );
    let _parts = radio.into_parts();
}

#[test]
fn a_held_host_test_grant_protect_is_owned_by_the_domain() {
    let mut radio = radio_domain();
    {
        let domain = &mut radio;
        assert!(!domain.phy_grant_protected());
        assert_eq!(
            domain.release_phy_grant_protect(),
            Err(PhyGrantProtectError::NotProtected)
        );
    }
    radio.hold_phy_grant_protect_for_host_test();
    let domain = &mut radio;
    assert!(domain.phy_grant_protected());
    assert_eq!(
        domain.acquire_phy_grant_protect(),
        Err(PhyGrantProtectError::AlreadyProtected)
    );
}

#[test]
fn the_mac_block_reset_pulses_before_it_writes_back() {
    #[derive(Debug, PartialEq)]
    enum Write {
        Reset(oer_chips_esp32s31_pac::dictionaries::Reset),
        WriteBack(crate::radio::phy::frequency::PhyChannelWidth),
    }
    struct Port(std::vec::Vec<Write>);
    impl super::MacBlockResetPort for Port {
        fn set_wifi_mac_reset(&mut self, reset: oer_chips_esp32s31_pac::dictionaries::Reset) {
            self.0.push(Write::Reset(reset));
        }
        fn write_back_wifi_mac_foreign_words(
            &mut self,
            width: crate::radio::phy::frequency::PhyChannelWidth,
        ) {
            self.0.push(Write::WriteBack(width));
        }
    }
    let mut port = Port(std::vec::Vec::new());
    let crate::radio::ieee80211::init::MacBlockReset { .. } = super::reset_wifi_mac_block(
        &mut port,
        crate::radio::phy::frequency::PhyChannelWidth::Mhz40SecondaryBelow,
    );
    assert_eq!(
        port.0,
        [
            Write::Reset(oer_chips_esp32s31_pac::dictionaries::Reset::Asserted),
            Write::Reset(oer_chips_esp32s31_pac::dictionaries::Reset::Released),
            Write::WriteBack(crate::radio::phy::frequency::PhyChannelWidth::Mhz40SecondaryBelow)
        ]
    );
}

/// The reset after a stop is the same pulse and write-back, made once for
/// the stop request it takes, with the release's proof beside the block's.
#[test]
fn the_reset_after_a_stop_is_the_same_pulse_and_gives_the_release_proof() {
    #[derive(Debug, PartialEq)]
    enum Write {
        Reset(oer_chips_esp32s31_pac::dictionaries::Reset),
        WriteBack(crate::radio::phy::frequency::PhyChannelWidth),
    }
    struct Port(std::vec::Vec<Write>);
    impl super::MacBlockResetPort for Port {
        fn set_wifi_mac_reset(&mut self, reset: oer_chips_esp32s31_pac::dictionaries::Reset) {
            self.0.push(Write::Reset(reset));
        }
        fn write_back_wifi_mac_foreign_words(
            &mut self,
            width: crate::radio::phy::frequency::PhyChannelWidth,
        ) {
            self.0.push(Write::WriteBack(width));
        }
    }
    let mut port = Port(std::vec::Vec::new());
    let stop = crate::radio::ieee80211::mac::StopRequested { _private: () };
    let (
        crate::radio::ieee80211::init::MacBlockReset { .. },
        crate::radio::ieee80211::init::MacStopReset { .. },
    ) = super::reset_stopped_wifi_mac_block(
        &mut port,
        stop,
        crate::radio::phy::frequency::PhyChannelWidth::Mhz40SecondaryAbove,
    );
    assert_eq!(
        port.0,
        [
            Write::Reset(oer_chips_esp32s31_pac::dictionaries::Reset::Asserted),
            Write::Reset(oer_chips_esp32s31_pac::dictionaries::Reset::Released),
            Write::WriteBack(crate::radio::phy::frequency::PhyChannelWidth::Mhz40SecondaryAbove)
        ]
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
            bluetooth_restore: Written::Missed,
        },
        PhyTakeDown {
            close_control: Written::Missed,
            bluetooth_restore: Written::Made,
        },
    ] {
        super::PhyModule::for_host_test(&mut radio, &mut right, &mut bus)
            .0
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
        .phy_registers_at_rest(&mut right, &mut bus)
        .reborrow()
        .begin_registration()
        .epoch();
    assert_eq!(radio.registration_epoch(), Some(through_rest));
    let through_hardware = {
        let (mut module, on) = super::PhyModule::for_host_test(&mut radio, &mut right, &mut bus);
        module.hardware(&on).begin_registration().epoch()
    };
    assert_eq!(radio.registration_epoch(), Some(through_hardware));
    let through_loan = {
        let (mut module, on) = super::PhyModule::for_host_test(&mut radio, &mut right, &mut bus);
        let mut loan = module.loan(&on);
        loan.hardware_mut().begin_registration().epoch()
    };
    assert_eq!(radio.registration_epoch(), Some(through_loan));
    let through_split = {
        let (mut module, on) = super::PhyModule::for_host_test(&mut radio, &mut right, &mut bus);
        let mut loan = module.loan(&on);
        let (hardware, _grant) = loan.hardware_and_grant();
        hardware.begin_registration().epoch()
    };
    assert_eq!(radio.registration_epoch(), Some(through_split));
    assert_ne!(through_hardware, through_split);
    right.returned();
    let _parts = radio.into_parts();
}

/// With no grant-protect request and nothing owed, the obligations end
/// with nothing and no write.
#[test]
fn the_obligations_of_an_idle_phy_end_with_nothing() {
    let mut radio = radio_domain();
    let mut right = PhyStateRight::issued();
    let mut bus = host_bus();
    assert!(matches!(
        super::PhyModule::for_host_test(&mut radio, &mut right, &mut bus)
            .0
            .end_obligations(),
        crate::radio::phy::restore::Owed::Nothing
    ));
    right.returned();
    let _parts = radio.into_parts();
}
