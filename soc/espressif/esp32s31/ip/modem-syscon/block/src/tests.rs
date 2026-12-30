//! The block's operations on the journal: each against the stores that its source makes, written
//! out through the PAC's accessors on a second journal, over zeros and over ones.
//!
//! The expectations are read from ESP-IDF's functions, which a test names, and not from ours. A
//! number stands where the source has one: the PAC's names cannot be wrong in both places there.
//!
//! SOURCE: ESP-IDF b30ad8ba, `hal/esp32s31/include/hal/modem_syscon_ll.h`,
//! `hal/esp32s31/modem_clock_hal.c` and `esp_hw_support/modem/`, but where a test names another.

use oer_portable_machine_mmio::{Block, RegisterOwner, ResetLine, hook::Hooked};
use oer_portable_machine_model::{JournalLog, Probe, compare_runs};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::instances;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{ClockGate, IcgState, IcgStateMap, Reset},
    modem_syscon::{
        ModemSysconClocks, ModemSysconRadio, ModemSysconResets,
        clk_conf::ClkI2cMstSel160m,
        wifi_bb_cfg::{Bit28Opaque, BssCbw40Digital, WifiEnable},
    },
};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

use crate::{AgcUpdate, BasebandConfig, Gates, ModemGates, ModemResets, wifi_mac_line};

type Placed<'l> = Hooked<'l, JournalLog<FromFacts>, instances::ModemSyscon>;

/// The block's parts, as an expectation writes them.
struct Parts<'l> {
    clocks: ModemSysconClocks<Placed<'l>>,
    resets: ModemSysconResets<Placed<'l>>,
    radio: ModemSysconRadio<Placed<'l>>,
}

fn parts(log: &mut JournalLog<FromFacts>, fill: u32) -> Parts<'_> {
    log.fill(fill);
    let log = &*log;
    Parts {
        clocks: ModemSysconClocks::new(Block::hooked_at(log, instances::ModemSyscon)),
        resets: ModemSysconResets::new(Block::hooked_at(log, instances::ModemSyscon)),
        radio: ModemSysconRadio::new(Block::hooked_at(log, instances::ModemSyscon)),
    }
}

/// `operation` makes the accesses of `expected`, over zeros and over ones.
fn same(operation: impl Fn(Parts<'_>), expected: impl Fn(Parts<'_>)) {
    for fill in [0, u32::MAX] {
        let difference = compare_runs(
            || FromFacts,
            |log| operation(parts(log, fill)),
            |log| expected(parts(log, fill)),
        );
        assert_eq!(difference, None);
    }
}

/// Over zeros `operation` stores last the vendor's `word`, whole, in the register that `read` reads.
fn stores_last<R: PartialEq + core::fmt::Debug>(
    operation: impl FnOnce(Parts<'_>),
    read: fn(&Probe) -> R,
    word: u32,
) {
    let last = |log: &JournalLog<FromFacts>| log.writes_of(read).pop().map(|(_, stored)| stored);
    let mut log = JournalLog::new(FromFacts);
    operation(parts(&mut log, 0));
    let vendor = JournalLog::new(FromFacts);
    vendor.store_whole(read, word);
    assert_eq!(last(&log), last(&vendor));
}

/// The devices that are gates alone: `modem_clock_*_configure` of
/// `esp_hw_support/modem/port/esp32s31/modem_clock_impl.c`, each one's stores in its order.
///
/// The vendor closes neither front end; ours does, at its last holder, by the same fields. It makes
/// a store of each of the Bluetooth peripheral's five fields; ours sets the five in one.
fn vendor(gates: Gates, clocks: &mut ModemSysconClocks<Placed<'_>>, gate: ClockGate) {
    match gates {
        // `modem_clock_hal_enable_modem_common_fe_clock`.
        Gates::FrontEndCommon => {
            clocks.modify_clk_conf1(|w| {
                w.set_clk_fe_apb_en(gate);
            });
            clocks.modify_clk_conf1(|w| {
                w.set_clk_fe_80m_en(gate);
            });
        }
        // `modem_clock_hal_enable_modem_private_fe_clock`.
        Gates::FrontEndPrivate => {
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
        Gates::WifiApb => clocks.modify_clk_conf1(|w| {
            w.set_clk_wifi_apb_en(gate);
        }),
        Gates::WifiBaseband44m => clocks.modify_clk_conf1(|w| {
            w.set_clk_wifibb_44m_en(gate);
        }),
        Gates::WifiMac => clocks.modify_clk_conf1(|w| {
            w.set_clk_wifimac_en(gate);
        }),
        Gates::WifiBaseband80x1 => clocks.modify_clk_conf1(|w| {
            w.set_clk_wifibb_80x1_en(gate);
        }),
        Gates::Etm => clocks.modify_clk_conf(|w| {
            w.set_clk_etm_en(gate);
        }),
        Gates::BluetoothMac => clocks.modify_clk_conf1(|w| {
            w.set_clk_btmac_en(gate);
        }),
        // `modem_syscon_ll_enable_modem_sec_clock`, `modem_syscon_ll_enable_ble_timer_clock`.
        Gates::BluetoothPeripheral => clocks.modify_clk_conf(|w| {
            w.set_clk_modem_sec_en(gate)
                .set_clk_modem_sec_ecb_en(gate)
                .set_clk_modem_sec_ccm_en(gate)
                .set_clk_modem_sec_bah_en(gate)
                .set_clk_ble_timer_en(gate);
        }),
        Gates::BluetoothApb => {
            clocks.modify_clk_conf1(|w| {
                w.set_clk_bt_apb_en(gate);
            });
            clocks.modify_clk_conf(|w| {
                w.set_clk_modem_sec_apb_en(gate);
            });
        }
        Gates::BluetoothBaseband => clocks.modify_clk_conf1(|w| {
            w.set_clk_btbb_en(gate);
        }),
        Gates::Ieee802154Mac => {
            clocks.modify_clk_conf(|w| {
                w.set_clk_zb_apb_en(gate);
            });
            clocks.modify_clk_conf(|w| {
                w.set_clk_zbmac_en(gate);
            });
        }
    }
}

/// `modem_syscon_ll_clk_wifibb_configure`: the seven that it names, in one store.
fn vendor_baseband(clocks: &mut ModemSysconClocks<Placed<'_>>, gate: ClockGate) {
    clocks.modify_clk_conf1(|w| {
        w.set_clk_wifibb_22m_en(gate)
            .set_clk_wifibb_40m_en(gate)
            .set_clk_wifibb_80m_en(gate)
            .set_clk_wifibb_40x_en(gate)
            .set_clk_wifibb_80x_en(gate)
            .set_clk_wifibb_40x1_en(gate)
            .set_clk_wifibb_160x1_en(gate);
    });
}

#[test]
fn the_gates_are_the_vendor_s_and_open_and_close_alike() {
    for gates in [
        Gates::FrontEndCommon,
        Gates::FrontEndPrivate,
        Gates::WifiApb,
        Gates::WifiBaseband44m,
        Gates::WifiBaseband80x1,
        Gates::WifiMac,
        Gates::Etm,
        Gates::BluetoothMac,
        Gates::BluetoothPeripheral,
        Gates::BluetoothApb,
        Gates::BluetoothBaseband,
        Gates::Ieee802154Mac,
    ] {
        for state in [ClockGate::Enabled, ClockGate::Disabled] {
            same(
                |r| ModemGates::new(r.clocks).set(gates, state),
                |mut r| vendor(gates, &mut r.clocks, state),
            );
        }
    }
}

/// `modem_clock_wifi_bb_configure`: the reset pulsed before the gates open, and not at their close.
#[test]
fn the_wifi_baseband_is_reset_before_its_gates_open_and_not_when_they_close() {
    let open = |r: Parts<'_>| {
        ModemGates::new(r.clocks).open_wifi_baseband(&mut ModemResets::new(r.resets));
    };
    same(open, |mut r| {
        for reset in [Reset::Asserted, Reset::Released] {
            r.resets.modify_modem_rst_conf(|w| {
                w.set_rst_wifibb(reset);
            });
        }
        vendor_baseband(&mut r.clocks, ClockGate::Enabled);
    });
    same(
        |r| ModemGates::new(r.clocks).close_wifi_baseband(),
        |mut r| vendor_baseband(&mut r.clocks, ClockGate::Disabled),
    );
    // The vendor hands its mask as a number, behind the reset's pulse.
    stores_last(
        open,
        |at| {
            ModemSysconClocks::<Hooked<'_, Probe, instances::ModemSyscon>>::new(Block::hooked(at))
                .read_clk_conf1()
        },
        0x17b,
    );
}

/// `modem_syscon_ll_reset_wifimac`'s two stores, each by its own operation of the line.
#[test]
fn the_wifi_mac_s_line_is_its_reset_alone() {
    same(
        |mut r| {
            let line = wifi_mac_line(&mut r.resets);
            ResetLine::assert(&line);
            ResetLine::release(&line);
        },
        |mut r| {
            for reset in [Reset::Asserted, Reset::Released] {
                r.resets.modify_modem_rst_conf(|w| {
                    w.set_rst_wifimac(reset);
                });
            }
        },
    );
}

/// `modem_clock.c`, `icg_config_default`: every domain runs in the active state, and the front end,
/// Wi-Fi and the modem's APB in the modem's state too. The vendor makes a store of each domain;
/// ours sets them in one.
#[test]
fn the_domains_run_in_the_states_that_the_vendor_names() {
    fn with(map: IcgStateMap, states: &[IcgState]) -> IcgStateMap {
        states.iter().fold(map, |map, state| map.with(*state))
    }
    const ACTIVE: &[IcgState] = &[IcgState::NogatingActive];
    const BOTH: &[IcgState] = &[IcgState::NogatingActive, IcgState::NogatingModem];
    same(
        |r| ModemGates::new(r.clocks).publish_maps(),
        |mut r| {
            r.clocks.modify_clk_conf_power_st(|w| {
                w.set_clk_modem_apb_st_map(with(w.clk_modem_apb_st_map(), BOTH));
                w.set_clk_modem_peri_st_map(with(w.clk_modem_peri_st_map(), ACTIVE));
                w.set_clk_wifi_st_map(with(w.clk_wifi_st_map(), BOTH));
                w.set_clk_bt_st_map(with(w.clk_bt_st_map(), ACTIVE));
                w.set_clk_fe_st_map(with(w.clk_fe_st_map(), BOTH));
                w.set_clk_zb_st_map(with(w.clk_zb_st_map(), ACTIVE));
            });
        },
    );
}

/// The withdrawal empties the six maps, whatever stood there, and keeps every other bit.
#[test]
fn the_maps_are_emptied_whatever_stood_there() {
    for fill in [0, u32::MAX, 0x5a5a_a5a5] {
        let mut log = JournalLog::new(FromFacts);
        let mut clocks = parts(&mut log, fill).clocks;
        let mut gates = ModemGates::new(clocks.lent());
        gates.publish_maps();
        gates.empty_maps();
        let maps = clocks.read_clk_conf_power_st();
        assert_eq!(
            [
                maps.clk_zb_st_map(),
                maps.clk_fe_st_map(),
                maps.clk_bt_st_map(),
                maps.clk_wifi_st_map(),
                maps.clk_modem_peri_st_map(),
                maps.clk_modem_apb_st_map(),
            ],
            [IcgStateMap::EMPTY; 6],
            "over {fill:#x}"
        );
    }
}

/// `regi2c_ctrl_ll_master_configure_clock`: one field.
#[test]
fn the_analog_master_s_source_is_a_field() {
    for source in [ClkI2cMstSel160m::Default, ClkI2cMstSel160m::I2cMst160m] {
        same(
            |r| ModemGates::new(r.clocks).select_analog_master_source(source),
            |mut r| {
                r.clocks.modify_clk_conf(|w| {
                    w.set_clk_i2c_mst_sel_160m(source);
                });
            },
        );
    }
}

/// The Wi-Fi baseband's settings: each operation by its own bits of one word.
///
/// SOURCE: S31_MODEM_SYSCON_STRUCT; ROM_REV0_RADIO_ACCESSOR_FIELDS (the 40 MHz state, whose
/// neighbour both states clear).
#[test]
fn the_wifi_baseband_s_settings_change_what_each_operation_names() {
    same(
        |r| BasebandConfig::new(r.radio).clear_cold_start(),
        |mut r| {
            r.radio.modify_wifi_bb_cfg(|w| {
                w.clear_bit_0_opaque().set_wifi_enable(WifiEnable::Disabled);
            });
        },
    );
    for state in [WifiEnable::Disabled, WifiEnable::Enabled] {
        same(
            |r| BasebandConfig::new(r.radio).set_wifi(state),
            |mut r| {
                r.radio.modify_wifi_bb_cfg(|w| {
                    w.set_wifi_enable(state);
                });
            },
        );
    }
    for state in [Bit28Opaque::Disabled, Bit28Opaque::Enabled] {
        same(
            |r| BasebandConfig::new(r.radio).set_mac_side(state),
            |mut r| {
                r.radio.modify_wifi_bb_cfg(|w| {
                    w.set_bit_28_opaque(state);
                });
            },
        );
    }
    for state in [BssCbw40Digital::Disabled, BssCbw40Digital::Enabled] {
        same(
            |r| BasebandConfig::new(r.radio).set_40mhz(state),
            |mut r| {
                r.radio.modify_wifi_bb_cfg(|w| {
                    w.set_bss_cbw_40_digital(state).clear_bit_3_opaque();
                });
            },
        );
    }
}

/// What the ROM ORs, as its numbers.
///
/// SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION (`phy_bb_reg_init` ORs 0x800), ROM_REV0_PHY_AGC
/// (`phy_bb_agc_reg_update` ORs 0x3800).
#[test]
fn the_gain_control_s_updates_are_the_rom_s_and_keep_the_rest() {
    for (update, word) in [
        (AgcUpdate::Initialization, 0x800),
        (AgcUpdate::RegisterUpdatesEnabled, 0x3800),
    ] {
        stores_last(
            |r| BasebandConfig::new(r.radio).set_agc_update(update),
            |at| {
                ModemSysconRadio::<Hooked<'_, Probe, instances::ModemSyscon>>::new(Block::hooked(
                    at,
                ))
                .read_wifi_bb_cfg()
            },
            word,
        );
        same(
            |r| BasebandConfig::new(r.radio).set_agc_update(update),
            |mut r| {
                r.radio.modify_wifi_bb_cfg(|w| {
                    w.set_bit_11_opaque();
                    if word == 0x3800 {
                        w.set_bits_12_13_opaque(U32::constant::<3>());
                    }
                });
            },
        );
    }
}

/// The baseband's settings, each operation against the word's accessors; the rest of the word is kept.
///
/// SOURCE: S31_MODEM_SYSCON_STRUCT, ROM_REV0_PHY_REGISTER_INITIALIZATION, ROM_REV0_PHY_AGC, and rev0
/// ROM `phy_mac_enable_bb` for the last.
#[test]
fn the_baseband_s_settings_are_written_field_by_field() {
    type Operation = fn(&mut BasebandConfig<Placed<'_>>);
    type Expected = fn(&mut ModemSysconRadio<Placed<'_>>);
    let settings: [(Operation, Expected); 6] = [
        (
            |config| config.clear_cold_start(),
            |radio| {
                radio.modify_wifi_bb_cfg(|w| {
                    w.clear_bit_0_opaque().set_wifi_enable(WifiEnable::Disabled);
                });
            },
        ),
        (
            |config| config.set_wifi(WifiEnable::Enabled),
            |radio| {
                radio.modify_wifi_bb_cfg(|w| {
                    w.set_wifi_enable(WifiEnable::Enabled);
                });
            },
        ),
        (
            |config| config.set_wifi(WifiEnable::Disabled),
            |radio| {
                radio.modify_wifi_bb_cfg(|w| {
                    w.set_wifi_enable(WifiEnable::Disabled);
                });
            },
        ),
        (
            |config| config.set_agc_update(AgcUpdate::Initialization),
            |radio| {
                radio.modify_wifi_bb_cfg(|w| {
                    w.set_bit_11_opaque();
                });
            },
        ),
        (
            |config| config.set_agc_update(AgcUpdate::RegisterUpdatesEnabled),
            |radio| {
                radio.modify_wifi_bb_cfg(|w| {
                    w.set_bit_11_opaque()
                        .set_bits_12_13_opaque(U32::constant::<3>());
                });
            },
        ),
        (
            |config| config.enable_mac_side(),
            |radio| {
                radio.modify_wifi_bb_cfg(|w| {
                    w.set_bit_28_opaque(Bit28Opaque::Enabled);
                });
                for enable in [WifiEnable::Disabled, WifiEnable::Enabled] {
                    radio.modify_wifi_bb_cfg(|w| {
                        w.set_wifi_enable(enable);
                    });
                }
            },
        ),
    ];
    for (operation, expected) in settings {
        same(
            |r| operation(&mut BasebandConfig::new(r.radio)),
            |mut r| expected(&mut r.radio),
        );
    }
}
