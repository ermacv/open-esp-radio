//! The baseband's entries the PHY calls, on the journal of register
//! accesses: each against the PAC's accessors with literal values on a
//! second journal, over memory of no bits and of every bit set.

use oer_ip_espressif_wifi_bb_block::registers::baseband_watchdog_enable::WatchdogResetEnable;
use oer_portable_values_bounded::bits::U32;

use super::ops;
use crate::{
    phy_blocks_mut,
    radio::phy::on_journal::{Hardware, quiet, same_accesses},
};

/// `operation` and `expected` make the same accesses over each fill.
fn same(operation: impl Fn(&mut Hardware<'_, '_>), expected: impl Fn(&mut Hardware<'_, '_>)) {
    for fill in [0, u32::MAX] {
        same_accesses(quiet, fill, &operation, &expected);
    }
}

#[test]
fn the_i2c_transmit_rate_writes_its_two_fields() {
    same(
        |hardware| {
            super::configure_i2c_tx_rate(hardware);
        },
        |hardware| {
            let bb = &mut phy_blocks_mut(hardware).phy_baseband_config_oracle;
            bb.wifi_mac.modify_i2c_tx_rate_control(|w| {
                w.set_bits_18_25_opaque(0x55);
            });
            bb.wifi_mac.modify_i2c_tx_rate_control(|w| {
                w.set_bits_0_1_opaque(U32::constant::<0x2>());
            });
        },
    );
}

#[test]
fn the_watchdog_writes_its_period_then_its_reset_enable() {
    same(
        |hardware| {
            super::configure_watchdog(hardware);
        },
        |hardware| {
            let bb = &mut phy_blocks_mut(hardware).phy_baseband_config_oracle;
            bb.wifi_bb.modify_baseband_watchdog_control(|w| {
                w.set_search_limit(0xaa).set_search_check_enable();
            });
            bb.wifi_bb.modify_baseband_watchdog_enable(|w| {
                w.set_watchdog_reset_enable(WatchdogResetEnable::Enabled);
            });
        },
    );
}

#[test]
fn the_automatic_noise_floor_sets_its_four_bits_in_order() {
    same(
        |hardware| {
            super::configure_noise_floor_auto(hardware);
        },
        |hardware| {
            let bb = &mut phy_blocks_mut(hardware).phy_baseband_config_oracle;
            bb.wifi_bb.modify_noise_floor_control(|w| {
                w.set_measure_enable();
            });
            bb.wifi_bb.modify_noise_floor_control(|w| {
                w.set_measure_repeat();
            });
            bb.wifi_bb.modify_noise_floor_enable_0(|w| {
                w.set_bit_0_opaque();
            });
            bb.wifi_bb.modify_noise_floor_enable_1(|w| {
                w.set_bit_0_opaque();
            });
        },
    );
}

#[test]
fn the_baseband_initialization_puts_the_synthesizer_and_the_agc_mode_between_its_parts() {
    // SOURCE: ROM_REV0_PHY_BASEBAND_CONFIG (`phy_bb_init`): the prefix, the
    // NRX frequency image, the middle, the AGC update mode, the tail. The
    // three baseband parts hold their own tests (`ops::tests`).
    same(
        |hardware| {
            super::initialize_baseband(hardware);
        },
        |hardware| {
            let blocks = phy_blocks_mut(hardware);
            ops::initialize_baseband_prefix(&mut blocks.phy_baseband_config_oracle);
            let frequency = &mut blocks.phy_frequency_channel_oracle;
            frequency.wifi_bb.modify_nrx_frequency_control(|w| {
                w.set_frequency_reciprocal(U32::constant::<0x433af>());
            });
            frequency.wifi_bb.modify_nrx_frequency_control(|w| {
                w.set_frequency_numerator_shift(U32::constant::<0x17>());
            });
            ops::initialize_baseband_middle(&mut blocks.phy_baseband_config_oracle);
            blocks.modem_syscon_radio.set_agc_update(
                oer_soc_espressif_esp32s31_ip_modem_syscon_block::AgcUpdate::Initialization,
            );
            ops::initialize_baseband_tail(&mut blocks.phy_baseband_config_oracle);
        },
    );
}

#[test]
fn the_mac_baseband_enable_sets_bit_28_then_takes_the_wifi_enable_low_then_high() {
    // SOURCE: S31_MODEM_SYSCON_STRUCT: the Wi-Fi enable's edge after the
    // MAC baseband's bit, each by a fresh read.
    use oer_soc_espressif_esp32s31_pac::modem_syscon::wifi_bb_cfg::{Bit28Opaque, WifiEnable};
    same(
        |hardware| {
            crate::radio::phy::frequency::enable_mac_baseband(hardware);
        },
        |hardware| {
            let syscon = &mut phy_blocks_mut(hardware).modem_syscon_radio;
            syscon.set_mac_side(Bit28Opaque::Enabled);
            syscon.set_wifi(WifiEnable::Disabled);
            syscon.set_wifi(WifiEnable::Enabled);
        },
    );
}
