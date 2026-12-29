//! The PHY's take-down over a radio domain placed on a journal: the clock
//! words answer what was written (`FromFacts`), the rest of the PHY's
//! devices as the other journal tests model them.

use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_portable_machine_model::JournalLog;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RegModemClkEn;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::modem_bus_clock;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_phy_module;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::modem::WifiBaseband;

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
