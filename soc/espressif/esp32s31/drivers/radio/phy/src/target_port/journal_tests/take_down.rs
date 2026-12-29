//! The PHY's take-down over a radio domain placed on a journal: the clock
//! words answer what was written (`FromFacts`), the rest of the PHY's
//! devices as the other journal tests model them.

use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_portable_machine_model::JournalLog;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RegModemClkEn;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::modem_bus_clock;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_phy_module;
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;

/// The guard's destructor's take-down, from RF open: the module's clock
/// held before it, as the registration holds it; after it the modem's
/// register bus clock, which the module's last release closes last, reads
/// disabled again, and the take-down's record says its close was made.
#[test]
fn the_take_down_leaves_the_module_s_clock_released() {
    let log = JournalLog::new(PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        FromFacts,
    ));
    let (held, record) = with_phy_module(&log, |mut module, _sensor| {
        let _clocked = module.clocked();
        let held = modem_bus_clock(&log);
        let record = crate::target_port::owner::take_down_hardware::<_>(&log, &mut module);
        (held, record)
    });
    assert_eq!(held, Some(RegModemClkEn::Enabled));
    assert_eq!(modem_bus_clock(&log), Some(RegModemClkEn::Disabled));
    assert_eq!(
        record.close_control,
        oer_soc_espressif_esp32s31_hal::radio::domain::Written::Made
    );
}

/// The watchdog that a registration arms is taken back by the guard's end, and before anything else of
/// the baseband or its clocks is written: behind that no timeout resets the baseband amid the end.
#[test]
fn the_take_down_disarms_the_baseband_s_watchdog_first() {
    use oer_ip_espressif_wifi_bb_block::registers::{
        baseband_watchdog_control as control, baseband_watchdog_enable as enable,
    };
    use oer_portable_machine_model::{Direction, Place, Width, offset};
    use oer_soc_espressif_esp32s31_testing_models::{regions::modem_syscon, regions::wifi_bb};
    let log = JournalLog::new(PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        FromFacts,
    ));
    let writes = with_phy_module(&log, |mut module, _sensor| {
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband_configuration(
            &mut module.clocked().hardware(),
        )
        .configure_watchdog();
        let armed = log.accesses().len();
        crate::target_port::owner::take_down_hardware::<_>(&log, &mut module);
        log.accesses()
            .split_off(armed)
            .into_iter()
            .filter(|access| access.direction == Direction::Write && access.width == Width::Word)
            .filter(|access| [wifi_bb::REGION, modem_syscon::REGION].contains(&access.region))
            .map(|access| access.place())
            .collect::<std::vec::Vec<_>>()
    });
    let (first, second) = (
        Place::at(wifi_bb::REGION, offset!(enable::OFFSET)),
        Place::at(wifi_bb::REGION, offset!(control::OFFSET)),
    );
    assert_eq!(writes.get(..2), Some([first, second].as_slice()));
    let left = |place| log.stands_at(place).expect("a word that was written");
    assert_eq!(left(first) & enable::WATCHDOG_RESET_ENABLE_MASK, 0);
    assert_eq!(left(second) & control::SEARCH_CHECK_ENABLE_MASK, 0);
}
