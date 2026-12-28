//! The modem's register operations on the journal: each against the stores that its source makes,
//! written out through the PAC's accessors on a second journal, over zeros and over ones.
//!
//! The expectations are read from ESP-IDF's functions, which a test names, and not from ours. A
//! number stands where the source has one: the PAC's names cannot be wrong in both places there
//! ([`the_words_that_the_source_gives_as_numbers`]).
//!
//! SOURCE: ESP-IDF b30ad8ba, `hal/esp32s31/include/hal/modem_syscon_ll.h`, `modem_lpcon_ll.h`,
//! `hal/esp32s31/modem_clock_hal.c` and `esp_hw_support/modem/`, but where a test names another.

use oer_portable_machine_model::{AsWritten, Direction, JournalLog};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{ClockGate, IcgState, IcgStateMap, Reset},
    hp_sys_clkrst::modem_ctrl0::RegModemClkEn,
    modem_syscon::{
        ModemSysconClocks,
        clk_conf::ClkI2cMstSel160m,
        wifi_bb_cfg::{Bit28Opaque, BssCbw40Digital, WifiEnable},
    },
    pmu::{hp_active_icg_modem::HpActiveDigIcgModemCode, rf_pwc::XpdRfCircuit},
};
use oer_soc_espressif_family_radio_power::clocks::WifiLowPowerClockSource;
use std::vec::Vec;

use super::{ModemClockDevice, WifiBasebandAgcUpdate, ops};
use crate::{
    phy_pac_mut,
    radio::phy::{
        RadioPhyRegisters,
        on_journal::{Placement, on_journal, same_accesses},
    },
};

type Registers<'a> = RadioPhyRegisters<Placement<'a, AsWritten>>;
type Clocks<'a> = ModemSysconClocks<
    <Placement<'a, AsWritten> as crate::radio::phy::registers::RadioPlacement>::ModemSyscon,
>;

/// `operation` makes the accesses of `expected`, over zeros and over ones.
fn same(operation: impl Fn(&mut Registers<'_>), expected: impl Fn(&mut Registers<'_>)) {
    for fill in [0, u32::MAX] {
        same_accesses(
            || AsWritten,
            fill,
            |hardware| operation(phy_pac_mut(hardware)),
            |hardware| expected(phy_pac_mut(hardware)),
        );
    }
}

/// The words that `operation` stores over zeros, in their order.
fn stores(operation: impl FnOnce(&mut Registers<'_>)) -> Vec<u32> {
    let mut log = JournalLog::new(AsWritten);
    on_journal(&mut log, 0, |hardware| operation(phy_pac_mut(hardware)));
    log.accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .map(|access| access.value)
        .collect()
}

/// The devices that are gates alone: `modem_clock_*_configure` of
/// `esp_hw_support/modem/port/esp32s31/modem_clock_impl.c`, each one's stores in its order.
///
/// The vendor closes neither front end; ours does, at its last holder, by the same fields. It makes
/// a store of each of the Bluetooth peripheral's five fields; ours sets the five in one.
fn gates(device: ModemClockDevice, clocks: &mut Clocks<'_>, gate: ClockGate) {
    match device {
        // `modem_clock_hal_enable_modem_common_fe_clock`.
        ModemClockDevice::ModemAdcCommonFe => {
            clocks.modify_clk_conf1(|w| {
                w.set_clk_fe_apb_en(gate);
            });
            clocks.modify_clk_conf1(|w| {
                w.set_clk_fe_80m_en(gate);
            });
        }
        // `modem_clock_hal_enable_modem_private_fe_clock`.
        ModemClockDevice::ModemPrivateFe => {
            clocks.modify_clk_conf1(|w| {
                w.set_clk_fe_160m_en(gate);
            });
            clocks.modify_clk_conf1(|w| {
                w.set_clk_fe_dac_en(gate);
            });
            clocks.modify_clk_conf1(|w| {
                w.set_clk_fe_pwdet_adc_en(gate);
            });
            clocks.modify_clk_conf1(|w| {
                w.set_clk_fe_adc_en(gate);
            });
        }
        ModemClockDevice::WifiApb => clocks.modify_clk_conf1(|w| {
            w.set_clk_wifi_apb_en(gate);
        }),
        ModemClockDevice::WifiBaseband44m => clocks.modify_clk_conf1(|w| {
            w.set_clk_wifibb_44m_en(gate);
        }),
        ModemClockDevice::WifiMac => clocks.modify_clk_conf1(|w| {
            w.set_clk_wifimac_en(gate);
        }),
        // `modem_syscon_ll_clk_wifibb_configure`: the seven it names, in one store.
        ModemClockDevice::WifiBaseband => clocks.modify_clk_conf1(|w| {
            w.set_clk_wifibb_22m_en(gate)
                .set_clk_wifibb_40m_en(gate)
                .set_clk_wifibb_80m_en(gate)
                .set_clk_wifibb_40x_en(gate)
                .set_clk_wifibb_80x_en(gate)
                .set_clk_wifibb_40x1_en(gate)
                .set_clk_wifibb_160x1_en(gate);
        }),
        ModemClockDevice::WifiBaseband80x1 => clocks.modify_clk_conf1(|w| {
            w.set_clk_wifibb_80x1_en(gate);
        }),
        ModemClockDevice::Etm => clocks.modify_clk_conf(|w| {
            w.set_clk_etm_en(gate);
        }),
        ModemClockDevice::BluetoothMac => clocks.modify_clk_conf1(|w| {
            w.set_clk_btmac_en(gate);
        }),
        // `modem_syscon_ll_enable_modem_sec_clock`, `modem_syscon_ll_enable_ble_timer_clock`.
        ModemClockDevice::BluetoothPeripheral => clocks.modify_clk_conf(|w| {
            w.set_clk_modem_sec_en(gate)
                .set_clk_modem_sec_ecb_en(gate)
                .set_clk_modem_sec_ccm_en(gate)
                .set_clk_modem_sec_bah_en(gate)
                .set_clk_ble_timer_en(gate);
        }),
        ModemClockDevice::BluetoothApb => {
            clocks.modify_clk_conf1(|w| {
                w.set_clk_bt_apb_en(gate);
            });
            clocks.modify_clk_conf(|w| {
                w.set_clk_modem_sec_apb_en(gate);
            });
        }
        ModemClockDevice::BluetoothIeee802154CommonBaseband => clocks.modify_clk_conf1(|w| {
            w.set_clk_btbb_en(gate);
        }),
        ModemClockDevice::Ieee802154Mac => {
            clocks.modify_clk_conf(|w| {
                w.set_clk_zb_apb_en(gate);
            });
            clocks.modify_clk_conf(|w| {
                w.set_clk_zbmac_en(gate);
            });
        }
        ModemClockDevice::PllSourceGate => panic!("the clock's source is no gate of this block"),
    }
}

#[test]
fn a_device_s_gates_are_the_vendor_s_and_open_and_close_alike() {
    for device in [
        ModemClockDevice::ModemAdcCommonFe,
        ModemClockDevice::ModemPrivateFe,
        ModemClockDevice::WifiApb,
        ModemClockDevice::WifiBaseband44m,
        ModemClockDevice::WifiMac,
        ModemClockDevice::WifiBaseband80x1,
        ModemClockDevice::Etm,
        ModemClockDevice::BluetoothMac,
        ModemClockDevice::BluetoothPeripheral,
        ModemClockDevice::BluetoothApb,
        ModemClockDevice::BluetoothIeee802154CommonBaseband,
        ModemClockDevice::Ieee802154Mac,
    ] {
        same(
            |r| r.enable_modem_clock_device(device),
            |r| {
                let clocks = &mut r.peripherals.modem_syscon_clocks;
                gates(device, clocks, ClockGate::Enabled);
            },
        );
        same(
            |r| r.disable_modem_clock_device(device),
            |r| {
                let clocks = &mut r.peripherals.modem_syscon_clocks;
                gates(device, clocks, ClockGate::Disabled);
            },
        );
    }
}

/// `modem_clock_wifi_bb_configure`: the reset pulsed before the gates open, and not at their close.
#[test]
fn the_wifi_baseband_is_reset_before_its_gates_open_and_not_when_they_close() {
    same(
        |r| r.enable_modem_clock_device(ModemClockDevice::WifiBaseband),
        |r| {
            for reset in [Reset::Asserted, Reset::Released] {
                r.peripherals
                    .modem_syscon_resets
                    .modify_modem_rst_conf(|w| {
                        w.set_rst_wifibb(reset);
                    });
            }
            let clocks = &mut r.peripherals.modem_syscon_clocks;
            gates(ModemClockDevice::WifiBaseband, clocks, ClockGate::Enabled);
        },
    );
    same(
        |r| r.disable_modem_clock_device(ModemClockDevice::WifiBaseband),
        |r| {
            let clocks = &mut r.peripherals.modem_syscon_clocks;
            gates(ModemClockDevice::WifiBaseband, clocks, ClockGate::Disabled);
        },
    );
}

/// `modem_syscon_ll_reset_wifimac`'s two stores, each by its own operation of the line.
#[test]
fn the_wifi_mac_s_line_is_its_reset_alone() {
    use oer_portable_machine_mmio::ResetLine;
    same(
        |r| {
            let line = r.wifi_mac_reset_line();
            ResetLine::assert(&line);
            ResetLine::release(&line);
        },
        |r| {
            for reset in [Reset::Asserted, Reset::Released] {
                r.peripherals
                    .modem_syscon_resets
                    .modify_modem_rst_conf(|w| {
                        w.set_rst_wifimac(reset);
                    });
            }
        },
    );
}

/// `modem_clock.c`, `icg_config_default`: every domain runs in the active state, and the front end,
/// Wi-Fi, the modem's APB and the four of the low-power block in the modem's state too. The vendor
/// makes a store of each domain; ours sets those of a word in one.
#[test]
fn the_domains_run_in_the_states_that_the_vendor_names() {
    fn with(map: IcgStateMap, states: &[IcgState]) -> IcgStateMap {
        states.iter().fold(map, |map, state| map.with(*state))
    }
    const ACTIVE: &[IcgState] = &[IcgState::NogatingActive];
    const BOTH: &[IcgState] = &[IcgState::NogatingActive, IcgState::NogatingModem];
    same(
        |r| r.prepare_modem_syscon_clock_map(),
        |r| {
            let clocks = &mut r.peripherals.modem_syscon_clocks;
            clocks.modify_clk_conf_power_st(|w| {
                w.set_clk_modem_apb_st_map(with(w.clk_modem_apb_st_map(), BOTH));
                w.set_clk_modem_peri_st_map(with(w.clk_modem_peri_st_map(), ACTIVE));
                w.set_clk_wifi_st_map(with(w.clk_wifi_st_map(), BOTH));
                w.set_clk_bt_st_map(with(w.clk_bt_st_map(), ACTIVE));
                w.set_clk_fe_st_map(with(w.clk_fe_st_map(), BOTH));
                w.set_clk_zb_st_map(with(w.clk_zb_st_map(), ACTIVE));
            });
        },
    );
    same(
        |r| r.prepare_shared_modem_clock_map(),
        |r| {
            let power = &mut r.peripherals.modem_lpcon_power;
            power.modify_clk_conf_power_st(|w| {
                w.set_clk_lp_apb_st_map(with(w.clk_lp_apb_st_map(), BOTH));
                w.set_clk_i2c_mst_st_map(with(w.clk_i2c_mst_st_map(), BOTH));
                w.set_clk_coex_st_map(with(w.clk_coex_st_map(), BOTH));
                w.set_clk_wifipwr_st_map(with(w.clk_wifipwr_st_map(), BOTH));
            });
        },
    );
}

/// `modem_clock_hal_deselect_all_wifi_lpclk_source`, `modem_clock_hal_select_wifi_lpclk_source` and
/// the divider, a store each: the four sources off in the vendor's order, the one on, the divider
/// zero. The 32 kHz crystal is chosen among the modem's 32 kHz sources too, by code 0.
#[test]
fn wifi_s_low_power_clock_leaves_every_source_before_it_takes_one() {
    for source in [
        WifiLowPowerClockSource::SlowOscillator,
        WifiLowPowerClockSource::Crystal32Khz,
    ] {
        same(
            |r| r.select_wifi_low_power_clock(source),
            |r| {
                let power = &mut r.peripherals.modem_lpcon_power;
                power.modify_wifi_lp_clk_conf(|w| {
                    w.clear_clk_wifipwr_lp_sel_osc_slow();
                });
                power.modify_wifi_lp_clk_conf(|w| {
                    w.clear_clk_wifipwr_lp_sel_osc_fast();
                });
                power.modify_wifi_lp_clk_conf(|w| {
                    w.clear_clk_wifipwr_lp_sel_xtal32k();
                });
                power.modify_wifi_lp_clk_conf(|w| {
                    w.clear_clk_wifipwr_lp_sel_xtal();
                });
                match source {
                    WifiLowPowerClockSource::SlowOscillator => {
                        power.modify_wifi_lp_clk_conf(|w| {
                            w.set_clk_wifipwr_lp_sel_osc_slow();
                        });
                    }
                    WifiLowPowerClockSource::Crystal32Khz => {
                        power.modify_wifi_lp_clk_conf(|w| {
                            w.set_clk_wifipwr_lp_sel_xtal32k();
                        });
                        power.modify_modem_32k_clk_conf(|w| {
                            w.set_clk_modem_32k_sel(U32::constant::<0>());
                        });
                    }
                }
                power.modify_wifi_lp_clk_conf(|w| {
                    w.set_clk_wifipwr_lp_div_num(U32::constant::<0>());
                });
            },
        );
    }
}

/// A divider other than zero goes into its field whole and nowhere else.
#[test]
fn a_low_power_divider_fills_its_field_alone() {
    let divider = super::values::ModemLowPowerClockDivider::new(0xa5a).expect("twelve bits");
    same(
        |r| ops::set_wifi_low_power_clock_divider(&mut r.peripherals.modem_lpcon_power, divider),
        |r| {
            r.peripherals
                .modem_lpcon_power
                .modify_wifi_lp_clk_conf(|w| {
                    w.set_clk_wifipwr_lp_div_num(U32::constant::<0xa5a>());
                });
        },
    );
}

/// `port/esp32s31/pmu_init.c`: the modem's code of the active state, then the update of the modem's
/// gates and that of the switch, each a trigger's store.
///
/// SOURCE: ESP_IDF_4D59230D_S31_PMU_ACTIVE_ICG.
#[test]
fn the_active_state_s_code_counts_by_two_updates() {
    same(
        |r| {
            r.select_hp_active_modem_icg();
            r.apply_modem_icg_selection();
            r.apply_sleep_icg_selection();
        },
        |r| {
            let pmu = &mut r.peripherals.pmu_radio;
            pmu.modify_hp_active_icg_modem(|w| {
                w.set_hp_active_dig_icg_modem_code(HpActiveDigIcgModemCode::Active.into());
            });
            pmu.trigger_imm_modem_icg_update_dig_icg_modem_en();
            pmu.trigger_imm_sleep_sysclk_update_dig_icg_switch();
        },
    );
}

/// The bus clock of the modem's registers, and the analog-I2C master's source
/// (`regi2c_ctrl_ll_master_configure_clock`), each by its one field.
#[test]
fn the_bus_clock_and_the_analog_master_s_source_are_a_field_each() {
    same(
        |r| r.enable_modem_register_bus_clock(),
        |r| {
            r.peripherals.hp_sys_clkrst_radio.modify_modem_ctrl0(|w| {
                w.set_reg_modem_clk_en(RegModemClkEn::Enabled);
            });
        },
    );
    same(
        |r| ops::disable_modem_register_bus_clock(&mut r.peripherals.hp_sys_clkrst_radio),
        |r| {
            r.peripherals.hp_sys_clkrst_radio.modify_modem_ctrl0(|w| {
                w.set_reg_modem_clk_en(RegModemClkEn::Disabled);
            });
        },
    );
    for source in [ClkI2cMstSel160m::Default, ClkI2cMstSel160m::I2cMst160m] {
        same(
            |r| r.set_phy_i2c_master_source(source),
            |r| {
                r.peripherals.modem_syscon_clocks.modify_clk_conf(|w| {
                    w.set_clk_i2c_mst_sel_160m(source);
                });
            },
        );
    }
}

/// The Wi-Fi baseband's control: each operation by its own bits of one word.
///
/// SOURCE: S31_MODEM_SYSCON_STRUCT; ROM_REV0_RADIO_ACCESSOR_FIELDS (the 40 MHz state, whose
/// neighbour both states clear).
#[test]
fn the_wifi_baseband_s_control_changes_what_each_operation_names() {
    same(
        |r| r.clear_cold_start_wifi_control(),
        |r| {
            r.peripherals.modem_syscon_radio.modify_wifi_bb_cfg(|w| {
                w.clear_bit_0_opaque().set_wifi_enable(WifiEnable::Disabled);
            });
        },
    );
    for state in [WifiEnable::Disabled, WifiEnable::Enabled] {
        same(
            |r| r.set_wifi_baseband_enabled(state),
            |r| {
                r.peripherals.modem_syscon_radio.modify_wifi_bb_cfg(|w| {
                    w.set_wifi_enable(state);
                });
            },
        );
    }
    for state in [Bit28Opaque::Disabled, Bit28Opaque::Enabled] {
        same(
            |r| r.set_mac_baseband_enabled(state),
            |r| {
                r.peripherals.modem_syscon_radio.modify_wifi_bb_cfg(|w| {
                    w.set_bit_28_opaque(state);
                });
            },
        );
    }
    for state in [BssCbw40Digital::Disabled, BssCbw40Digital::Enabled] {
        same(
            |r| ops::set_wifi_baseband_40mhz_state(&mut r.peripherals.modem_syscon_radio, state),
            |r| {
                r.peripherals.modem_syscon_radio.modify_wifi_bb_cfg(|w| {
                    w.set_bss_cbw_40_digital(state).clear_bit_3_opaque();
                });
            },
        );
    }
    // The MAC's bit, then the baseband's enable off and on, a store each.
    same(
        |r| r.enable_mac_baseband(),
        |r| {
            let radio = &mut r.peripherals.modem_syscon_radio;
            radio.modify_wifi_bb_cfg(|w| {
                w.set_bit_28_opaque(Bit28Opaque::Enabled);
            });
            for state in [WifiEnable::Disabled, WifiEnable::Enabled] {
                radio.modify_wifi_bb_cfg(|w| {
                    w.set_wifi_enable(state);
                });
            }
        },
    );
}

/// The RF circuits' power by its field, and the tie of the analog bus's by its trigger.
///
/// SOURCE: S31_PMU_HEADERS, BLOB_LIBPHY_PHY_OPEN_I2C_XPD_NEW.
#[test]
fn the_rf_circuits_power_is_a_field_and_the_analog_bus_s_tie_a_trigger() {
    same(
        |r| r.power_on_rf_circuits(),
        |r| {
            r.peripherals.pmu_radio.modify_rf_pwc(|w| {
                w.set_xpd_rf_circuit(XpdRfCircuit::PoweredOn);
            });
        },
    );
    same(
        |r| r.power_off_rf_circuits(),
        |r| {
            r.peripherals.pmu_radio.modify_rf_pwc(|w| {
                w.set_xpd_rf_circuit(XpdRfCircuit::PoweredOff);
            });
        },
    );
    same(
        |r| r.tie_baseband_i2c_power(),
        |r| {
            r.peripherals
                .pmu_radio
                .trigger_imm_hp_ck_power_0_tie_high_xpd_bb_i2c();
        },
    );
}

/// The words that a source gives as numbers, each over a memory of zeros.
#[test]
fn the_words_that_the_source_gives_as_numbers() {
    // `modem_syscon_ll_clk_wifibb_configure` hands its mask, 0x17b, behind the reset's pulse.
    let baseband = stores(|r| r.enable_modem_clock_device(ModemClockDevice::WifiBaseband));
    assert_eq!(baseband.last(), Some(&0x17b));
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION (`phy_bb_reg_init` ORs 0x800),
    // ROM_REV0_PHY_AGC (`phy_bb_agc_reg_update` ORs 0x3800).
    for (mode, word) in [
        (WifiBasebandAgcUpdate::Initialization, 0x800),
        (WifiBasebandAgcUpdate::RegisterUpdatesEnabled, 0x3800),
    ] {
        assert_eq!(stores(|r| r.set_bb_agc_update_mode(mode)), [word]);
        // What it does not set it keeps.
        same(
            |r| r.set_bb_agc_update_mode(mode),
            |r| {
                r.peripherals.modem_syscon_radio.modify_wifi_bb_cfg(|w| {
                    w.set_bit_11_opaque();
                    if word == 0x3800 {
                        w.set_bits_12_13_opaque(U32::constant::<3>());
                    }
                });
            },
        );
    }
    // SOURCE: BLOB_LIBPHY_PHY_XPD_RF_NEW_20260907 names the bits 31:16 of `RF_PWC`, and bit 28 of
    // `IMM_HP_CK_POWER_0`.
    assert_eq!(stores(|r| r.power_on_rf_circuits()), [0xffff_0000]);
    assert_eq!(stores(|r| r.tie_baseband_i2c_power()), [1 << 28]);
    // SOURCE: BLOB_LIBPHY_PHY_GET_XTAL_FREQ: the low six bits hold the crystal's megahertz less one.
    assert_eq!(stores(|r| r.configure_fixed_xtal_40mhz_tick()), [40 - 1]);
    same(
        |r| r.configure_fixed_xtal_40mhz_tick(),
        |r| {
            r.peripherals.modem_lpcon_phy_tick.modify_tick_conf(|w| {
                w.set_modem_pwr_tick_target(U32::constant::<39>());
            });
        },
    );
}
