//! The source of Wi-Fi's low-power clock, and the low-power side's maps.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{IcgState, IcgStateMap},
    modem_lpcon::{ModemLpconPower, clk_conf_power_st, modem_32k_clk_conf, wifi_lp_clk_conf},
};

use crate::Placed;

/// What Wi-Fi's low-power clock is taken from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WifiSource {
    SlowOscillator,
    /// The 32 kHz crystal, which is then the modem's 32 kHz source too.
    Crystal32Khz,
}

/// The sources and the maps of the low-power side.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct LowPowerSources<P: Placement = Placed>(ModemLpconPower<P>);

impl<P: Placement> LowPowerSources<P> {
    /// Own the sources' words. No MMIO.
    pub const fn new(part: ModemLpconPower<P>) -> Self {
        Self(part)
    }

    /// Take Wi-Fi's low-power clock from `source`, undivided: every source off, that one on, the
    /// divider, each as a write of its field.
    ///
    /// SOURCE: S31_MODEM_LPCON_STRUCT, ESP_IDF_4D59230D_S31_WIFI_LOW_POWER_CLOCK
    /// (`modem_clock_select_lp_clock_source(PERIPH_WIFI_MODULE, src, 0)`).
    pub fn select_wifi(&mut self, source: WifiSource) {
        self.deselect_wifi_sources();
        match source {
            WifiSource::SlowOscillator => self.0.modify_wifi_lp_clk_conf(|w| {
                w.set_clk_wifipwr_lp_sel_osc_slow();
            }),
            WifiSource::Crystal32Khz => {
                self.0.modify_wifi_lp_clk_conf(|w| {
                    w.set_clk_wifipwr_lp_sel_xtal32k();
                });
                self.select_crystal_as_modem_32khz();
            }
        }
        self.clear_wifi_divider();
    }

    /// Put Wi-Fi's low-power clock at its words' reset values, read nowhere first.
    ///
    /// SOURCE: S31_MODEM_LPCON_STRUCT (`WIFI_LP_CLK_CONF` and `MODEM_32K_CLK_CONF` reset `0x0`;
    /// the 32 kHz select's 0 is the crystal's code); HW_S31_RADIO_POWER_ON_WORDS_20261128 (both
    /// read `0x0` at power-on).
    pub fn deselect_wifi(&mut self) {
        self.deselect_wifi_sources();
        self.clear_wifi_divider();
        self.select_crystal_as_modem_32khz();
    }

    /// The four sources off, in the vendor's order.
    fn deselect_wifi_sources(&mut self) {
        self.0.modify_wifi_lp_clk_conf(|w| {
            w.clear_clk_wifipwr_lp_sel_osc_slow();
        });
        self.0.modify_wifi_lp_clk_conf(|w| {
            w.clear_clk_wifipwr_lp_sel_osc_fast();
        });
        self.0.modify_wifi_lp_clk_conf(|w| {
            w.clear_clk_wifipwr_lp_sel_xtal32k();
        });
        self.0.modify_wifi_lp_clk_conf(|w| {
            w.clear_clk_wifipwr_lp_sel_xtal();
        });
    }

    fn select_crystal_as_modem_32khz(&mut self) {
        self.0.modify_modem_32k_clk_conf(|w| {
            w.set_clk_modem_32k_sel(U32::constant::<0>());
        });
    }

    fn clear_wifi_divider(&mut self) {
        self.0.modify_wifi_lp_clk_conf(|w| {
            w.set_clk_wifipwr_lp_div_num(U32::constant::<0>());
        });
    }

    /// Add to each clock's map the PMU's states in which it runs: the active one and the modem's.
    ///
    /// SOURCE: S31_MODEM_LPCON_STRUCT, ESP_HAL_63E97BE_S31_MODEM_CLOCK_MAP.
    pub fn publish_maps(&mut self) {
        let runs = |map: IcgStateMap| {
            map.with(IcgState::NogatingModem)
                .with(IcgState::NogatingActive)
        };
        self.0.modify_clk_conf_power_st(|w| {
            w.set_clk_wifipwr_st_map(runs(w.clk_wifipwr_st_map()));
            w.set_clk_coex_st_map(runs(w.clk_coex_st_map()));
            w.set_clk_i2c_mst_st_map(runs(w.clk_i2c_mst_st_map()));
            w.set_clk_lp_apb_st_map(runs(w.clk_lp_apb_st_map()));
        });
    }

    /// Empty every map: the word's reset value.
    ///
    /// SOURCE: S31_MODEM_LPCON_STRUCT; HW_S31_RADIO_POWER_ON_WORDS_20261128.
    pub fn empty_maps(&mut self) {
        let none = IcgStateMap::EMPTY;
        self.0.modify_clk_conf_power_st(|w| {
            w.set_clk_wifipwr_st_map(none)
                .set_clk_coex_st_map(none)
                .set_clk_i2c_mst_st_map(none)
                .set_clk_lp_apb_st_map(none);
        });
    }

    /// Wi-Fi's source and divider as they stand: an observation. No operation here reads them to
    /// decide.
    pub fn wifi(&self) -> wifi_lp_clk_conf::R {
        self.0.read_wifi_lp_clk_conf()
    }

    /// The modem's 32 kHz source as it stands, as [`wifi`](Self::wifi).
    pub fn modem_32khz(&self) -> modem_32k_clk_conf::R {
        self.0.read_modem_32k_clk_conf()
    }

    /// The maps as they stand, as [`wifi`](Self::wifi).
    pub fn maps(&self) -> clk_conf_power_st::R {
        self.0.read_clk_conf_power_st()
    }
}
