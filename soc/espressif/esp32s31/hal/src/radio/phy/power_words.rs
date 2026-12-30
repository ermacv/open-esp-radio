//! The radio's power, clock and reset words as the hardware has them, for a
//! diagnostic record: the words the bring-up writes or relies on, each read
//! through its owner's typed accessor and kept whole. A snapshot writes
//! nothing and opens no clock, power or bus to read: a modem block's word is
//! read only behind its open register bus, which the snapshot reads first.

use core::marker::PhantomData;

use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn;

use super::registers::RadioPhyRegisters;
use crate::radio::clocks::ClockParts;
use crate::radio::places::RadioPlaces;

/// The power and clock words of the radio's PMU and HP_SYS_CLKRST parts,
/// which answer whatever the modem's state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RadioPowerWords {
    pub pmu_hp_active_icg_modem: u32,
    pub pmu_hp_active_hp_ck_power: u32,
    pub pmu_rf_pwc: u32,
    /// The modem register bus's clock gate.
    pub hp_sys_clkrst_modem_ctrl0: u32,
    /// The modem's APB clock, source clocks and reset.
    pub hp_sys_clkrst_modem_conf: u32,
}

/// The modem register bus as the gate words read it: closed, its words
/// not read; or open, with its words and the proof of it.
pub enum ModemBus<'a> {
    Closed,
    Open {
        words: ModemWords,
        proof: ModemBusOpen<'a>,
    },
}

/// The MODEM_SYSCON and MODEM_LPCON words the radio's parts hold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModemWords {
    pub syscon_clk_conf: u32,
    pub syscon_clk_conf1: u32,
    pub syscon_clk_conf_power_st: u32,
    pub syscon_modem_rst_conf: u32,
    pub syscon_wifi_bb_cfg: u32,
    pub lpcon_clk_conf: u32,
    pub lpcon_lp_timer_conf: u32,
    pub lpcon_coex_lp_clk_conf: u32,
    pub lpcon_wifi_lp_clk_conf: u32,
    pub lpcon_modem_32k_clk_conf: u32,
    pub lpcon_clk_conf_power_st: u32,
    pub lpcon_tick_conf: u32,
}

/// The modem register bus open as the radio's gate words read it: its
/// clock on, the modem's APB clock on and its reset released. It borrows
/// the radio's registers, so no gate changes while it is held; another
/// owner of a modem block's word reads that word with it.
///
/// SOURCE: ESP_IDF_7B9CC1AC_S31_MODEM_CLOCK, ESP_IDF_4D59230D_S31_MODEM_PLL_GATE.
pub struct ModemBusOpen<'a>(PhantomData<&'a ()>);

/// The Wi-Fi baseband's own gates open, as MODEM_SYSCON reads them behind
/// the open modem register bus: every `CLK_WIFIBB_*_EN` gate and the Wi-Fi
/// APB gate of `CLK_CONF1` on, and `RST_WIFIBB` released. A `WIFI_BB` word
/// is read only with it. It borrows the radio's registers, so no gate
/// changes while it is held.
///
/// SOURCE: ESP_IDF_4D59230D_S31_MODEM_SYSCON_LL_H_L283 (`RST_WIFIBB`),
/// ESP_IDF_4D59230D_S31_MODEM_SYSCON_LL_H_L429 to _L483 (the
/// `CLK_WIFIBB_*_EN` gates); ESP_IDF_7B9CC1AC_S31_MODEM_CLOCK: every module
/// that reaches the baseband's words holds the Wi-Fi APB gate with them.
/// HW_S31_BASEBAND_GATES_OFF_AT_BRING_UP_20261211: `CLK_CONF1` = 0x0 and
/// `MODEM_RST_CONF` = 0x0 at the bring-up's start, every gate off; an
/// image that read `AGC_ANTENNA_CONTROL` there with the modem register bus
/// open stopped at the read on every boot, no hart left examinable.
pub struct BasebandOpen<'a>(PhantomData<&'a ()>);

/// What keeps the Wi-Fi baseband's words unreadable: its gates, its
/// reset, or both. A gate's word is `CLK_CONF1` as read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BasebandClosed {
    /// A gate of `CLK_CONF1` is off; the reset is released.
    Gated { clk_conf1: u32 },
    /// `RST_WIFIBB` is asserted; every gate is on.
    InReset,
    /// A gate is off and the reset is asserted.
    GatedInReset { clk_conf1: u32 },
}

impl<P: RadioPlaces> ClockParts<P> {
    /// The Wi-Fi baseband open behind the open modem register bus `bus`:
    /// its proof, or what keeps it closed. Reads `CLK_CONF1` and
    /// `MODEM_RST_CONF`; writes nothing.
    pub(crate) fn observe_baseband<'a>(
        &'a self,
        bus: &ModemBusOpen<'a>,
    ) -> Result<BasebandOpen<'a>, BasebandClosed> {
        use oer_soc_espressif_esp32s31_pac::dictionaries::{ClockGate, Reset};
        let gates = self.modem_syscon_clocks.read(bus).read_clk_conf1();
        let reset = self.modem_syscon_resets.read(bus).read_modem_rst_conf();
        let reset = reset.rst_wifibb();
        let gated = [
            gates.clk_wifibb_22m_en(),
            gates.clk_wifibb_40m_en(),
            gates.clk_wifibb_44m_en(),
            gates.clk_wifibb_80m_en(),
            gates.clk_wifibb_40x_en(),
            gates.clk_wifibb_80x_en(),
            gates.clk_wifibb_40x1_en(),
            gates.clk_wifibb_80x1_en(),
            gates.clk_wifibb_160x1_en(),
            gates.clk_wifi_apb_en(),
        ]
        .contains(&ClockGate::Disabled);
        let clk_conf1 = gates.record_word();
        match (gated, reset) {
            (false, Reset::Released) => Ok(BasebandOpen(PhantomData)),
            (false, Reset::Asserted) => Err(BasebandClosed::InReset),
            (true, Reset::Released) => Err(BasebandClosed::Gated { clk_conf1 }),
            (true, Reset::Asserted) => Err(BasebandClosed::GatedInReset { clk_conf1 }),
        }
    }
}

impl<P: RadioPlaces> RadioPhyRegisters<P> {
    /// The AGC's antenna control word (`AGC_ANTENNA_CONTROL`, its disable
    /// gate bit 29 among its fields) as the hardware holds it, read behind
    /// the open Wi-Fi baseband `_baseband`. Writes nothing.
    pub fn observe_agc_antenna_control(
        &self,
        _baseband: &BasebandOpen<'_>,
    ) -> oer_ip_espressif_wifi_bb_block::registers::agc_antenna_control::R {
        self.peripherals
            .phy_agc_oracle_wifi_bb
            .read_agc_antenna_control()
    }
}

/// The radio's power words, and the modem register bus: its words and
/// its proof when its gate words read open. Writes nothing.
pub(crate) fn observe_power<'c, P: RadioPlaces>(
    parts: &'c ClockParts<P>,
    phy: &RadioPhyRegisters<P>,
) -> (RadioPowerWords, ModemBus<'c>) {
    let phy = &phy.peripherals;
    let ctrl0 = parts.modem_clocks.register_bus();
    let conf = parts.modem_clocks.source();
    let open = ctrl0.reg_modem_clk_en() == RegModemClkEn::Enabled
        && conf.modem_apb_clk_en()
        && !conf.modem_rst_en();
    let bus = if open {
        let proof = ModemBusOpen(PhantomData);
        let low_power = parts.modem_lpcon_power.read(&proof);
        let gates = parts.modem_syscon_clocks.read(&proof);
        let resets = parts.modem_syscon_resets.read(&proof);
        let baseband = phy.modem_syscon_radio.read(&proof);
        let words = ModemWords {
            syscon_clk_conf: gates.read_clk_conf().record_word(),
            syscon_clk_conf1: gates.read_clk_conf1().record_word(),
            syscon_clk_conf_power_st: gates.read_clk_conf_power_st().record_word(),
            syscon_modem_rst_conf: resets.read_modem_rst_conf().record_word(),
            syscon_wifi_bb_cfg: baseband.read_wifi_bb_cfg().record_word(),
            lpcon_clk_conf: parts
                .modem_lpcon_chip_clocks
                .read(&proof)
                .read_clk_conf()
                .record_word(),
            lpcon_lp_timer_conf: parts
                .bluetooth_lp_timer_clock
                .read(&proof)
                .read_lp_timer_conf()
                .record_word(),
            lpcon_coex_lp_clk_conf: parts
                .coex_lp_clock
                .read(&proof)
                .read_coex_lp_clk_conf()
                .record_word(),
            lpcon_wifi_lp_clk_conf: low_power.read_wifi_lp_clk_conf().record_word(),
            lpcon_modem_32k_clk_conf: low_power.read_modem_32k_clk_conf().record_word(),
            lpcon_clk_conf_power_st: low_power.read_clk_conf_power_st().record_word(),
            lpcon_tick_conf: phy
                .modem_lpcon_phy_tick
                .read(&proof)
                .read_tick_conf()
                .record_word(),
        };
        ModemBus::Open { words, proof }
    } else {
        ModemBus::Closed
    };
    let words = RadioPowerWords {
        pmu_hp_active_icg_modem: parts.gating.modem_code().record_word(),
        pmu_hp_active_hp_ck_power: phy.active_power.record_word(),
        pmu_rf_pwc: phy.radio_supply.rf_circuits().record_word(),
        hp_sys_clkrst_modem_ctrl0: ctrl0.record_word(),
        hp_sys_clkrst_modem_conf: conf.record_word(),
    };
    (words, bus)
}

#[cfg(test)]
mod tests;
