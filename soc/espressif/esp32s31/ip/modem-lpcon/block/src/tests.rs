//! The block's operations on the journal: each against the stores that its source makes, written
//! out through the PAC's accessors on a second journal, over zeros and over ones.
//!
//! SOURCE: ESP-IDF b30ad8ba, `hal/esp32s31/include/hal/modem_lpcon_ll.h`,
//! `hal/esp32s31/modem_clock_hal.c` and `esp_hw_support/modem/`, but where a test names another.

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{AsWritten, Direction, JournalLog, compare_runs};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{ClockGate, IcgState, IcgStateMap},
    modem_lpcon::{ModemLpconChipClocks, ModemLpconPhyTick, ModemLpconPower},
};
use oer_soc_espressif_esp32s31_testing_models::regions::modem_lpcon::REGION;
use std::vec::Vec;

use crate::{LowPowerGates, LowPowerSources, PhyTick, WifiSource};

type Placed<'l> = Hooked<'l, JournalLog<AsWritten>>;

const HOLDS: &str = "the memory holds the block";

/// The block's parts, as an expectation writes them.
struct Parts<'l> {
    gates: ModemLpconChipClocks<Placed<'l>>,
    power: ModemLpconPower<Placed<'l>>,
    tick: ModemLpconPhyTick<Placed<'l>>,
}

fn parts(log: &mut JournalLog<AsWritten>, fill: u32) -> Parts<'_> {
    let memory = log.block(REGION, fill);
    let log = &*log;
    Parts {
        gates: ModemLpconChipClocks::new(Block::hooked(log, memory).expect(HOLDS)),
        power: ModemLpconPower::new(Block::hooked(log, memory).expect(HOLDS)),
        tick: ModemLpconPhyTick::new(Block::hooked(log, memory).expect(HOLDS)),
    }
}

/// `operation` makes the accesses of `expected`, over zeros and over ones.
fn same(operation: impl Fn(Parts<'_>), expected: impl Fn(Parts<'_>)) {
    for fill in [0, u32::MAX] {
        let difference = compare_runs(
            || AsWritten,
            |log| operation(parts(log, fill)),
            |log| expected(parts(log, fill)),
        );
        assert_eq!(difference, None);
    }
}

/// The words that `operation` stores over zeros, in their order.
fn stores(operation: impl FnOnce(Parts<'_>)) -> Vec<u32> {
    let mut log = JournalLog::new(AsWritten);
    operation(parts(&mut log, 0));
    log.accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .map(|access| access.value)
        .collect()
}

/// Each gate is a field of one word, opened and closed alike.
///
/// SOURCE: ESP_IDF_4D59230D_S31_MODEM_LPCON_LL_H_L170 and _L176; `regi2c_ctrl_ll.h`.
#[test]
fn a_gate_is_its_field_alone() {
    for state in [ClockGate::Enabled, ClockGate::Disabled] {
        same(
            |r| LowPowerGates::new(r.gates).set_analog_master(state),
            |mut r| {
                r.gates.modify_clk_conf(|w| {
                    w.set_clk_i2c_mst_en(state);
                });
            },
        );
        same(
            |r| LowPowerGates::new(r.gates).set_coexistence(state),
            |mut r| {
                r.gates.modify_clk_conf(|w| {
                    w.set_clk_coex_en(state);
                });
            },
        );
        same(
            |r| LowPowerGates::new(r.gates).set_wifi_power(state),
            |mut r| {
                r.gates.modify_clk_conf(|w| {
                    w.set_clk_wifipwr_en(state);
                });
            },
        );
    }
}

/// The four sources off in the vendor's order, a store each.
fn vendor_deselects(power: &mut ModemLpconPower<Placed<'_>>) {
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
}

/// `modem_clock_hal_deselect_all_wifi_lpclk_source`, `modem_clock_hal_select_wifi_lpclk_source` and
/// the divider, a store each: the four sources off, the one on, the divider zero. The 32 kHz crystal
/// is chosen among the modem's 32 kHz sources too, by code 0.
#[test]
fn wifi_s_low_power_clock_leaves_every_source_before_it_takes_one() {
    for source in [WifiSource::SlowOscillator, WifiSource::Crystal32Khz] {
        same(
            |r| LowPowerSources::new(r.power).select_wifi(source),
            |Parts { mut power, .. }| {
                vendor_deselects(&mut power);
                match source {
                    WifiSource::SlowOscillator => power.modify_wifi_lp_clk_conf(|w| {
                        w.set_clk_wifipwr_lp_sel_osc_slow();
                    }),
                    WifiSource::Crystal32Khz => {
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

/// The end: no source, no divider, and the modem's 32 kHz select at its reset value.
#[test]
fn the_end_leaves_wifi_s_low_power_clock_without_a_source() {
    same(
        |r| LowPowerSources::new(r.power).deselect_wifi(),
        |Parts { mut power, .. }| {
            vendor_deselects(&mut power);
            power.modify_wifi_lp_clk_conf(|w| {
                w.set_clk_wifipwr_lp_div_num(U32::constant::<0>());
            });
            power.modify_modem_32k_clk_conf(|w| {
                w.set_clk_modem_32k_sel(U32::constant::<0>());
            });
        },
    );
}

/// `modem_clock.c`, `icg_config_default`: the four of this block run in the active state and in the
/// modem's. The vendor makes a store of each; ours sets them in one.
#[test]
fn the_clocks_run_in_the_states_that_the_vendor_names() {
    let runs = |map: IcgStateMap| {
        map.with(IcgState::NogatingActive)
            .with(IcgState::NogatingModem)
    };
    same(
        |r| LowPowerSources::new(r.power).publish_maps(),
        |mut r| {
            r.power.modify_clk_conf_power_st(|w| {
                w.set_clk_lp_apb_st_map(runs(w.clk_lp_apb_st_map()));
                w.set_clk_i2c_mst_st_map(runs(w.clk_i2c_mst_st_map()));
                w.set_clk_coex_st_map(runs(w.clk_coex_st_map()));
                w.set_clk_wifipwr_st_map(runs(w.clk_wifipwr_st_map()));
            });
        },
    );
}

/// The withdrawal empties the four maps, whatever stood there.
#[test]
fn the_maps_are_emptied_whatever_stood_there() {
    for fill in [0, u32::MAX, 0x5a5a_a5a5] {
        let mut log = JournalLog::new(AsWritten);
        let mut sources = LowPowerSources::new(parts(&mut log, fill).power);
        sources.publish_maps();
        sources.empty_maps();
        let maps = sources.maps();
        assert_eq!(
            [
                maps.clk_wifipwr_st_map(),
                maps.clk_coex_st_map(),
                maps.clk_i2c_mst_st_map(),
                maps.clk_lp_apb_st_map(),
            ],
            [IcgStateMap::EMPTY; 4],
            "over {fill:#x}"
        );
    }
}

/// SOURCE: BLOB_LIBPHY_PHY_GET_XTAL_FREQ: the low six bits hold the crystal's megahertz less one.
#[test]
fn the_tick_s_target_is_the_crystal_s_and_keeps_the_rest() {
    assert_eq!(
        stores(|r| PhyTick::new(r.tick).count_40mhz_crystal()),
        [40 - 1]
    );
    same(
        |r| PhyTick::new(r.tick).count_40mhz_crystal(),
        |mut r| {
            r.tick.modify_tick_conf(|w| {
                w.set_modem_pwr_tick_target(U32::constant::<39>());
            });
        },
    );
}
