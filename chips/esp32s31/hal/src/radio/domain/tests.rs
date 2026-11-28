use super::*;
use crate::radio::phy::registration::PhyRegistration;
use crate::system::root::RadioPartitions;

fn radio_domain() -> RadioDomain {
    let RadioPartitions { shared, .. } = RadioPartitions::for_host_test();
    RadioDomain::new(shared, PhyRouteState::new(PhyRegistration::new()))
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
    drop(domain);
    let (_registers, phy) = radio
        .into_parts()
        .unwrap_or_else(|_| panic!("an idle domain gives its parts back"));
    assert_eq!(phy.registration_epoch(), Some(epoch));
}

fn radio_holders(module: ModemClockModule, holders: u8) -> std::vec::Vec<u8> {
    std::vec![holders; module.dependencies().len()]
}

/// A port that records nothing: the counts are what these tests check.
struct Silent;

impl crate::power::platform::I2cMasterSource for Silent {
    fn i2c_master_source(
        &self,
    ) -> oer_chips_esp32s31_pac::modem_syscon::clk_conf::ClkI2cMstSel160m {
        oer_chips_esp32s31_pac::modem_syscon::clk_conf::ClkI2cMstSel160m::Default
    }
    fn set_i2c_master_source(
        &mut self,
        _source: oer_chips_esp32s31_pac::modem_syscon::clk_conf::ClkI2cMstSel160m,
    ) {
    }
}

impl crate::power::clock::ModemClockPort for Silent {
    type PowerState = crate::radio::modem::power_state::ModemPowerFound;
    fn publish_power_state(&mut self) -> Self::PowerState {
        crate::radio::modem::power_state::ModemPowerFound::for_test()
    }
    fn withdraw_power_state(&mut self, _found: Self::PowerState) {}
    fn enable_device(&mut self, _device: crate::radio::modem::ModemClockDevice) {}
    fn disable_device(&mut self, _device: crate::radio::modem::ModemClockDevice) {}
}

/// Count `module` held once more, or once less, over a silent port.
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
    let set = crate::power::clock::module_dependencies(module);
    if acquire {
        oer_chips_family_radio_modem_clock::execution::acquire(
            &mut state.clocks,
            set,
            &mut execution,
        );
    } else {
        oer_chips_family_radio_modem_clock::execution::release(
            &mut state.clocks,
            set,
            &mut execution,
        );
    }
}

/// The PHY's and calibration's holds count each of their dependencies once;
/// their releases give every one back, and the shared dependencies stay held
/// while the other module holds them.
#[test]
fn the_phy_and_its_calibration_hold_their_dependencies_until_released() {
    let mut radio = radio_domain();
    let mut platform = crate::power::test_gates::RecordingGates::new();
    step(&mut radio, &mut platform, ModemClockModule::Phy, true);
    assert_eq!(
        radio.module_holders(ModemClockModule::Phy),
        radio_holders(ModemClockModule::Phy, 1)
    );
    step(
        &mut radio,
        &mut platform,
        ModemClockModule::PhyCalibration,
        true,
    );
    // `Pll160AndModemSource` and `WifiBb80x1` are both modules'.
    assert_eq!(
        radio
            .module_holders(ModemClockModule::Phy)
            .iter()
            .filter(|holders| **holders == 2)
            .count(),
        2
    );
    step(
        &mut radio,
        &mut platform,
        ModemClockModule::PhyCalibration,
        false,
    );
    assert_eq!(
        radio.module_holders(ModemClockModule::Phy),
        radio_holders(ModemClockModule::Phy, 1)
    );
    step(&mut radio, &mut platform, ModemClockModule::Phy, false);
    assert_eq!(
        radio.module_holders(ModemClockModule::Phy),
        radio_holders(ModemClockModule::Phy, 0)
    );
    assert_eq!(
        radio.module_holders(ModemClockModule::PhyCalibration),
        radio_holders(ModemClockModule::PhyCalibration, 0)
    );
    assert!(radio.into_parts().is_ok());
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
    drop(domain);
    assert!(radio.into_parts().is_ok());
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
        WriteBack(u8),
    }
    struct Port(std::vec::Vec<Write>);
    impl super::MacBlockResetPort for Port {
        fn set_wifi_mac_reset(&mut self, reset: oer_chips_esp32s31_pac::dictionaries::Reset) {
            self.0.push(Write::Reset(reset));
        }
        fn write_back_wifi_mac_foreign_words(&mut self, cbw: u8) {
            self.0.push(Write::WriteBack(cbw));
        }
    }
    let mut port = Port(std::vec::Vec::new());
    let crate::radio::ieee80211::init::MacBlockReset { .. } =
        super::reset_wifi_mac_block(&mut port, 3);
    assert_eq!(
        port.0,
        [
            Write::Reset(oer_chips_esp32s31_pac::dictionaries::Reset::Asserted),
            Write::Reset(oer_chips_esp32s31_pac::dictionaries::Reset::Released),
            Write::WriteBack(3)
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
        WriteBack(u8),
    }
    struct Port(std::vec::Vec<Write>);
    impl super::MacBlockResetPort for Port {
        fn set_wifi_mac_reset(&mut self, reset: oer_chips_esp32s31_pac::dictionaries::Reset) {
            self.0.push(Write::Reset(reset));
        }
        fn write_back_wifi_mac_foreign_words(&mut self, cbw: u8) {
            self.0.push(Write::WriteBack(cbw));
        }
    }
    let mut port = Port(std::vec::Vec::new());
    let stop = crate::radio::ieee80211::mac::StopRequested { _private: () };
    let (
        crate::radio::ieee80211::init::MacBlockReset { .. },
        crate::radio::ieee80211::init::MacStopReset { .. },
    ) = super::reset_stopped_wifi_mac_block(&mut port, stop, 1);
    assert_eq!(
        port.0,
        [
            Write::Reset(oer_chips_esp32s31_pac::dictionaries::Reset::Asserted),
            Write::Reset(oer_chips_esp32s31_pac::dictionaries::Reset::Released),
            Write::WriteBack(1)
        ]
    );
}

/// The domain gives the accounting its Wi-Fi initialization: while Wi-Fi is
/// initialized, disabling the Wi-Fi module keeps the Wi-Fi clock group.
#[test]
fn wifi_initialization_reaches_the_accounting_and_keeps_the_wifi_clocks() {
    use crate::power::clock::ModemClockPort;
    use crate::radio::ieee80211::client::WifiInitialization;
    use crate::radio::modem::ModemClockDevice;

    #[derive(Default)]
    struct Port(std::vec::Vec<(ModemClockDevice, bool)>);
    impl crate::power::platform::I2cMasterSource for Port {
        fn i2c_master_source(
            &self,
        ) -> oer_chips_esp32s31_pac::modem_syscon::clk_conf::ClkI2cMstSel160m {
            oer_chips_esp32s31_pac::modem_syscon::clk_conf::ClkI2cMstSel160m::Default
        }
        fn set_i2c_master_source(
            &mut self,
            _source: oer_chips_esp32s31_pac::modem_syscon::clk_conf::ClkI2cMstSel160m,
        ) {
        }
    }
    impl ModemClockPort for Port {
        type PowerState = crate::radio::modem::power_state::ModemPowerFound;
        fn publish_power_state(&mut self) -> Self::PowerState {
            crate::radio::modem::power_state::ModemPowerFound::for_test()
        }
        fn withdraw_power_state(&mut self, _found: Self::PowerState) {}
        fn enable_device(&mut self, device: ModemClockDevice) {
            self.0.push((device, true));
        }
        fn disable_device(&mut self, device: ModemClockDevice) {
            self.0.push((device, false));
        }
    }

    for (initialization, mac_disabled) in [
        (WifiInitialization::Uninitialized, true),
        (WifiInitialization::Initialized, false),
    ] {
        let wifi = WifiRadioRegisters::new(RadioPartitions::for_host_test().wifi.into_parts().0);
        let mut radio = radio_domain();
        radio.set_wifi_initialized(&wifi, initialization);
        let mut platform = crate::power::test_gates::RecordingGates::new();
        let mut port = Port::default();
        let state = radio.state_mut();
        let wifi_set = crate::power::clock::module_dependencies(ModemClockModule::Wifi);
        oer_chips_family_radio_modem_clock::execution::acquire(
            &mut state.clocks,
            wifi_set,
            &mut ModemExecution {
                port: &mut port,
                platform: &mut platform,
            },
        );
        port.0.clear();
        oer_chips_family_radio_modem_clock::execution::release(
            &mut state.clocks,
            wifi_set,
            &mut ModemExecution {
                port: &mut port,
                platform: &mut platform,
            },
        );
        assert_eq!(
            port.0.contains(&(ModemClockDevice::WifiMac, false)),
            mac_disabled,
            "{initialization:?}"
        );
    }
}
