//! A module's hold and its release on the journal, each against the units' operations in the
//! vendor's order, written out.

use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

use oer_soc_espressif_esp32s31_ip_modem_lpcon_block::LowPowerSources;

use super::*;
use crate::power::clock::{ModemClockModule, ModemClocks};
use oer_portable_machine_model::{JournalLog, JournalPlaces, Unmarked, compare_runs};
use oer_soc_espressif_esp32s31_pac::ownership::RadioClockPeripherals;

type Parts<'a> = ClockParts<JournalPlaces<'a, FromFacts, Unmarked>>;

/// The modem's power state published: the first hold's edge before any gate.
fn published(parts: &mut Parts<'_>) {
    parts.modem_clocks.open_register_bus();
    parts.gating.gate_as_active();
    parts.modem_syscon_clocks.publish_maps();
    LowPowerSources::new(parts.modem_lpcon_power.opened(&())).publish_maps();
}

/// And withdrawn, the register bus last.
fn withdrawn(parts: &mut Parts<'_>) {
    LowPowerSources::new(parts.modem_lpcon_power.opened(&())).empty_maps();
    parts.modem_syscon_clocks.empty_maps();
    parts.gating.gate_as_asleep();
    parts.modem_clocks.close_register_bus();
}

/// `module` held and released over what the last program left, zeros or ones: the accesses of
/// `opened` between the power state's two edges, then those of `closed`.
fn held_and_released(
    module: ModemClockModule,
    opened: impl Fn(&mut Parts<'_>),
    closed: impl Fn(&mut Parts<'_>),
) {
    for fill in [0, u32::MAX] {
        let over = |log: &mut JournalLog<FromFacts>, run: &dyn Fn(&mut Parts<'_>)| {
            log.fill(fill);
            run(&mut ClockParts::new(RadioClockPeripherals::hooked(&*log)));
        };
        let parted = compare_runs(
            || FromFacts,
            |log| {
                over(log, &|parts| {
                    let mut clocks = ModemClocks::new();
                    clocks.acquire(module, parts);
                    clocks.release(module, parts);
                });
            },
            |log| {
                over(log, &|parts| {
                    published(parts);
                    opened(parts);
                    closed(parts);
                    withdrawn(parts);
                });
            },
        );
        assert_eq!(parted, None, "over {fill:#x}");
    }
}

/// The PHY's registration runs before Wi-Fi's power-up: the power state is published before its
/// first gate, the analog master's source is selected behind its gate and let go before it.
#[test]
fn the_phy_s_module_opens_its_clocks_behind_the_power_state_and_closes_each() {
    let (on, off) = (ClockGate::Enabled, ClockGate::Disabled);
    held_and_released(
        ModemClockModule::Phy,
        |parts| {
            parts.modem_syscon_clocks.set(Gates::FrontEndCommon, on);
            parts.modem_syscon_clocks.set(Gates::FrontEndPrivate, on);
            parts.modem_clocks.run_from_pll();
            LowPowerGates::new(parts.modem_lpcon_chip_clocks.opened(&())).set_analog_master(on);
            parts
                .modem_syscon_clocks
                .select_analog_master_source(ClkI2cMstSel160m::I2cMst160m);
            parts.modem_syscon_clocks.set(Gates::WifiBaseband80x1, on);
        },
        |parts| {
            parts.modem_syscon_clocks.set(Gates::FrontEndCommon, off);
            parts.modem_syscon_clocks.set(Gates::FrontEndPrivate, off);
            parts.modem_clocks.run_from_crystal();
            parts
                .modem_syscon_clocks
                .select_analog_master_source(ClkI2cMstSel160m::Default);
            LowPowerGates::new(parts.modem_lpcon_chip_clocks.opened(&())).set_analog_master(off);
            parts.modem_syscon_clocks.set(Gates::WifiBaseband80x1, off);
        },
    );
}

/// Wi-Fi's module: the coexistence's gate among its own, and the baseband opened behind the pulse of
/// its reset, which its closing does not make.
#[test]
fn wifi_s_module_opens_the_coexistence_and_pulses_the_baseband_once() {
    let (on, off) = (ClockGate::Enabled, ClockGate::Disabled);
    held_and_released(
        ModemClockModule::Wifi,
        |parts| {
            parts.modem_clocks.run_from_pll();
            LowPowerGates::new(parts.modem_lpcon_chip_clocks.opened(&())).set_coexistence(on);
            parts.modem_syscon_clocks.set(Gates::WifiApb, on);
            parts.modem_syscon_clocks.set(Gates::WifiBaseband44m, on);
            parts.modem_syscon_clocks.set(Gates::WifiMac, on);
            parts
                .modem_syscon_clocks
                .open_wifi_baseband(&mut parts.modem_syscon_resets);
            parts.modem_syscon_clocks.set(Gates::WifiBaseband80x1, on);
        },
        |parts| {
            parts.modem_clocks.run_from_crystal();
            LowPowerGates::new(parts.modem_lpcon_chip_clocks.opened(&())).set_coexistence(off);
            parts.modem_syscon_clocks.set(Gates::WifiApb, off);
            parts.modem_syscon_clocks.set(Gates::WifiBaseband44m, off);
            parts.modem_syscon_clocks.set(Gates::WifiMac, off);
            parts.modem_syscon_clocks.close_wifi_baseband();
            parts.modem_syscon_clocks.set(Gates::WifiBaseband80x1, off);
        },
    );
}
