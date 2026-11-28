//! The registration's own fields: what the PHY's registration writes in the
//! power, baseband-control and tick words, read before its first write and
//! written back by the PHY's take-down, so that a stop leaves the words as
//! the registration found them.
//!
//! SOURCE: the writers are this HAL's `power_on_rf_circuits`,
//! `release_analog_i2c_reset`/`power_on_analog_i2c`, the Wi-Fi baseband
//! control (`clear_cold_start_wifi_control`, `set_wifi_baseband_enable`,
//! `set_wifi_baseband_40mhz_state`, `set_wifi_baseband_agc_update_mode`,
//! `set_mac_baseband_enable`) and `configure_fixed_xtal_40mhz_tick`
//! (`research/457-report-2026-11-28.md`, §2, the writers found by the
//! compiler). The vendor never takes them down.

#![forbid(unsafe_code)]

use oer_chips_esp32s31_pac::modem_syscon::wifi_bb_cfg::{
    Bit28Opaque, Bits11_13Opaque, BssCbw40Digital, WifiEnable,
};
use oer_chips_esp32s31_pac::pmu::rf_pwc::XpdRfCircuit;

use crate::system::owner::{SharedPhyAccess, phy_blocks, phy_blocks_mut};

/// The registration's own fields as it found them, each as its field's
/// read variant. A field written only with named values keeps its read
/// variant, absent where the image it read has no name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RegistrationFields {
    rf_circuit: Option<XpdRfCircuit>,
    perif_i2c_power: bool,
    perif_i2c_reset_released: bool,
    baseband_bit_0: bool,
    wifi_enable: WifiEnable,
    cbw_40: BssCbw40Digital,
    baseband_bit_3: bool,
    agc_update_mode: Option<Bits11_13Opaque>,
    mac_baseband: Bit28Opaque,
    tick_target: oer_chips_esp32s31_pac::Bits<6>,
}

/// Read the registration's own fields, before its first write. Writes
/// nothing.
pub fn capture(registers: &impl SharedPhyAccess) -> RegistrationFields {
    let blocks = phy_blocks(registers);
    let rf_pwc = blocks.pmu_radio.read_rf_pwc();
    let analog = blocks.pmu_radio.read_ana_peri_pwr_ctrl();
    let baseband = blocks.modem_syscon_radio.read_wifi_bb_cfg();
    RegistrationFields {
        rf_circuit: rf_pwc.xpd_rf_circuit_variant(),
        perif_i2c_power: analog.xpd_perif_i2c(),
        perif_i2c_reset_released: analog.rstb_perif_i2c(),
        baseband_bit_0: baseband.bit_0_opaque(),
        wifi_enable: baseband.wifi_enable(),
        cbw_40: baseband.bss_cbw_40_digital(),
        baseband_bit_3: baseband.bit_3_opaque(),
        agc_update_mode: baseband.bits_11_13_opaque_variant(),
        mac_baseband: baseband.bit_28_opaque(),
        tick_target: blocks
            .modem_lpcon_phy_tick
            .read_tick_conf()
            .modem_pwr_tick_target(),
    }
}

/// Write the registration's own fields back as it found them: the PHY's
/// take-down's last register writes, while the modem's bus is clocked.
///
/// A field written only with named values (`RF_PWC.XPD_RF_CIRCUIT`,
/// `WIFI_BB_CFG.BITS_11_13_OPAQUE`) whose found image has no name in the
/// register model is not written back: it keeps what the close left. The
/// cold images are named (`POWERED_ON`, `RESET`).
pub fn write_back(registers: &mut impl SharedPhyAccess, found: RegistrationFields) {
    let blocks = phy_blocks_mut(registers);
    if let Some(rf_circuit) = found.rf_circuit {
        blocks.pmu_radio.modify_rf_pwc(|w| {
            w.set_xpd_rf_circuit(rf_circuit);
        });
    }
    blocks.pmu_radio.modify_ana_peri_pwr_ctrl(|w| {
        w.set_xpd_perif_i2c(found.perif_i2c_power);
        w.set_rstb_perif_i2c(found.perif_i2c_reset_released);
    });
    blocks.modem_syscon_radio.modify_wifi_bb_cfg(|w| {
        w.set_bit_0_opaque(found.baseband_bit_0);
        w.set_wifi_enable(found.wifi_enable);
        w.set_bss_cbw_40_digital(found.cbw_40);
        w.set_bit_3_opaque(found.baseband_bit_3);
        if let Some(agc_update_mode) = found.agc_update_mode {
            w.set_bits_11_13_opaque(agc_update_mode);
        }
        w.set_bit_28_opaque(found.mac_baseband);
    });
    blocks.modem_lpcon_phy_tick.modify_tick_conf(|w| {
        w.set_modem_pwr_tick_target(found.tick_target);
    });
}
