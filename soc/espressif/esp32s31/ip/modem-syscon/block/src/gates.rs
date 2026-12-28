//! The clock gates of the modem's blocks, their maps and the analog-I2C master's source.

use oer_portable_machine_mmio::Placement;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{ClockGate, IcgState, IcgStateMap},
    modem_syscon::{
        ModemSysconClocks, clk_conf, clk_conf::ClkI2cMstSel160m, clk_conf_power_st, clk_conf1,
    },
};

use crate::{ModemResets, Placed};

/// The gates that the vendor switches together, each by one `modem_clock_*_configure`.
///
/// The Wi-Fi baseband's are not among them: its opening pulses its reset first
/// ([`ModemGates::open_wifi_baseband`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Gates {
    /// The front end's APB and 80 MHz clocks.
    FrontEndCommon,
    /// The front end's 160 MHz, DAC, power-detector and ADC clocks.
    FrontEndPrivate,
    WifiApb,
    WifiBaseband44m,
    WifiBaseband80x1,
    WifiMac,
    Etm,
    BluetoothMac,
    /// The modem's security block and the BLE timer.
    BluetoothPeripheral,
    /// Bluetooth's APB and the security block's.
    BluetoothApb,
    /// The baseband of Bluetooth and IEEE 802.15.4.
    BluetoothBaseband,
    /// IEEE 802.15.4's APB and MAC.
    Ieee802154Mac,
}

/// The clocks of the modem's blocks.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct ModemGates<P: Placement = Placed>(ModemSysconClocks<P>);

impl<P: Placement> ModemGates<P> {
    /// Own the clocks' words. No MMIO.
    pub const fn new(part: ModemSysconClocks<P>) -> Self {
        Self(part)
    }

    /// Write every gate of `gates` with `state`, in the vendor's order.
    ///
    /// The vendor closes neither of the front end's two groups; ours are closed at their last
    /// holder.
    ///
    /// SOURCE: ESP_IDF_7B9CC1AC_S31_MODEM_CLOCK, S31_MODEM_SYSCON_STRUCT.
    pub fn set(&mut self, gates: Gates, state: ClockGate) {
        let part = &mut self.0;
        match gates {
            Gates::FrontEndCommon => {
                part.modify_clk_conf1(|w| {
                    w.set_clk_fe_apb_en(state);
                });
                part.modify_clk_conf1(|w| {
                    w.set_clk_fe_80m_en(state);
                });
            }
            Gates::FrontEndPrivate => {
                part.modify_clk_conf1(|w| {
                    w.set_clk_fe_160m_en(state);
                });
                part.modify_clk_conf1(|w| {
                    w.set_clk_fe_dac_en(state);
                });
                part.modify_clk_conf1(|w| {
                    w.set_clk_fe_pwdet_adc_en(state);
                });
                part.modify_clk_conf1(|w| {
                    w.set_clk_fe_adc_en(state);
                });
            }
            Gates::WifiApb => part.modify_clk_conf1(|w| {
                w.set_clk_wifi_apb_en(state);
            }),
            Gates::WifiBaseband44m => part.modify_clk_conf1(|w| {
                w.set_clk_wifibb_44m_en(state);
            }),
            Gates::WifiBaseband80x1 => part.modify_clk_conf1(|w| {
                w.set_clk_wifibb_80x1_en(state);
            }),
            Gates::WifiMac => part.modify_clk_conf1(|w| {
                w.set_clk_wifimac_en(state);
            }),
            Gates::Etm => part.modify_clk_conf(|w| {
                w.set_clk_etm_en(state);
            }),
            Gates::BluetoothMac => part.modify_clk_conf1(|w| {
                w.set_clk_btmac_en(state);
            }),
            Gates::BluetoothPeripheral => part.modify_clk_conf(|w| {
                w.set_clk_modem_sec_ecb_en(state);
                w.set_clk_modem_sec_ccm_en(state);
                w.set_clk_modem_sec_bah_en(state);
                w.set_clk_modem_sec_en(state);
                w.set_clk_ble_timer_en(state);
            }),
            Gates::BluetoothApb => {
                part.modify_clk_conf1(|w| {
                    w.set_clk_bt_apb_en(state);
                });
                part.modify_clk_conf(|w| {
                    w.set_clk_modem_sec_apb_en(state);
                });
            }
            Gates::BluetoothBaseband => part.modify_clk_conf1(|w| {
                w.set_clk_btbb_en(state);
            }),
            Gates::Ieee802154Mac => {
                part.modify_clk_conf(|w| {
                    w.set_clk_zb_apb_en(state);
                });
                part.modify_clk_conf(|w| {
                    w.set_clk_zbmac_en(state);
                });
            }
        }
    }

    /// Open the Wi-Fi baseband's gates behind a pulse of its reset.
    ///
    /// The first hold is a registration's, before its writes, and each start of Wi-Fi's, under a
    /// registered PHY: the vendor starts Wi-Fi before it registers. Ours stays so by decision, and
    /// the PHY's words keep their values (HW_S31_BASEBAND_RESET_AFTER_REGISTRATION_20261218).
    ///
    /// SOURCE: ESP_IDF_7B9CC1AC_S31_MODEM_CLOCK, S31_MODEM_SYSCON_STRUCT.
    pub fn open_wifi_baseband(&mut self, resets: &mut ModemResets<P>) {
        resets.pulse_wifi_baseband();
        self.set_wifi_baseband(ClockGate::Enabled);
    }

    /// Close the Wi-Fi baseband's gates; its reset is not pulsed.
    ///
    /// SOURCE: ESP_IDF_7B9CC1AC_S31_MODEM_CLOCK.
    pub fn close_wifi_baseband(&mut self) {
        self.set_wifi_baseband(ClockGate::Disabled);
    }

    fn set_wifi_baseband(&mut self, state: ClockGate) {
        self.0.modify_clk_conf1(|w| {
            w.set_clk_wifibb_22m_en(state);
            w.set_clk_wifibb_40m_en(state);
            w.set_clk_wifibb_80m_en(state);
            w.set_clk_wifibb_40x_en(state);
            w.set_clk_wifibb_80x_en(state);
            w.set_clk_wifibb_40x1_en(state);
            w.set_clk_wifibb_160x1_en(state);
        });
    }

    /// Select the analog-I2C master's source.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `esp_hal_regi2c/esp32s31/include/hal/regi2c_ctrl_ll.h:66-69`
    /// (`regi2c_ctrl_ll_master_configure_clock`), S31_MODEM_SYSCON_STRUCT.
    pub fn select_analog_master_source(&mut self, source: ClkI2cMstSel160m) {
        self.0.modify_clk_conf(|w| {
            w.set_clk_i2c_mst_sel_160m(source);
        });
    }

    /// Add to each module's map the PMU's states in which its clock runs.
    ///
    /// SOURCE: ESP_IDF_7B9CC1AC_S31_MODEM_CLOCK, S31_MODEM_SYSCON_STRUCT.
    pub fn publish_maps(&mut self) {
        let active = |map: IcgStateMap| map.with(IcgState::NogatingActive);
        let modem = |map: IcgStateMap| active(map.with(IcgState::NogatingModem));
        self.0.modify_clk_conf_power_st(|w| {
            w.set_clk_zb_st_map(active(w.clk_zb_st_map()));
            w.set_clk_fe_st_map(modem(w.clk_fe_st_map()));
            w.set_clk_bt_st_map(active(w.clk_bt_st_map()));
            w.set_clk_wifi_st_map(modem(w.clk_wifi_st_map()));
            w.set_clk_modem_peri_st_map(active(w.clk_modem_peri_st_map()));
            w.set_clk_modem_apb_st_map(modem(w.clk_modem_apb_st_map()));
        });
    }

    /// Empty every map: the word's reset value.
    ///
    /// SOURCE: S31_MODEM_SYSCON_STRUCT; HW_S31_RADIO_POWER_ON_WORDS_20261128.
    pub fn empty_maps(&mut self) {
        let none = IcgStateMap::EMPTY;
        self.0.modify_clk_conf_power_st(|w| {
            w.set_clk_zb_st_map(none)
                .set_clk_fe_st_map(none)
                .set_clk_bt_st_map(none)
                .set_clk_wifi_st_map(none)
                .set_clk_modem_peri_st_map(none)
                .set_clk_modem_apb_st_map(none);
        });
    }

    /// `CLK_CONF` as it stands: an observation. No operation here reads it to decide.
    pub fn conf(&self) -> clk_conf::R {
        self.0.read_clk_conf()
    }

    /// `CLK_CONF1` as it stands, as [`conf`](Self::conf).
    pub fn conf1(&self) -> clk_conf1::R {
        self.0.read_clk_conf1()
    }

    /// The maps as they stand, as [`conf`](Self::conf).
    pub fn maps(&self) -> clk_conf_power_st::R {
        self.0.read_clk_conf_power_st()
    }
}
