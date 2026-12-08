//! The baseband's entries the PHY calls, on the journal of register
//! accesses: each against the PAC's accessors with literal values on a
//! second journal, over memory of no bits and of every bit set.

use oer_chips_esp32s31_pac::{
    fe::adc_rate_and_front_end_control::{Bit0Opaque, Bit1Opaque},
    modem_syscon::wifi_bb_cfg::Bits11_13Opaque,
    wifi_bb::baseband_watchdog_enable::WatchdogResetEnable,
};
use oer_portable_bounded::bits::U32;

use super::ops;
use crate::{
    phy_blocks_mut,
    radio::phy::{
        on_journal::{Hardware, quiet, same_accesses},
        registers::{BasebandRegisters, PhyPlacement},
    },
};

/// `operation` and `expected` make the same accesses over each fill.
fn same(operation: impl Fn(&mut Hardware<'_, '_>), expected: impl Fn(&mut Hardware<'_, '_>)) {
    for fill in [0, u32::MAX] {
        same_accesses(quiet, fill, &operation, &expected);
    }
}

/// The transmit gain compensation's four bytes, each by a fresh read.
fn gain_compensation<P: PhyPlacement>(bb: &mut BasebandRegisters<P>) {
    bb.fe.modify_tx_gain_compensation(|w| {
        w.set_bits_0_7_opaque(0x0);
    });
    bb.fe.modify_tx_gain_compensation(|w| {
        w.set_bits_8_15_opaque(0xfb);
    });
    bb.fe.modify_tx_gain_compensation(|w| {
        w.set_bits_16_23_opaque(0x3);
    });
    bb.fe.modify_tx_gain_compensation(|w| {
        w.set_bits_24_31_opaque(0x0);
    });
}

#[test]
fn the_gain_compensation_restores_its_four_bytes_in_order() {
    // SOURCE: BLOB_LIBPHY_CALIBRATION_20260907.
    same(
        |hardware| {
            super::restore_tx_gain_compensation(hardware);
        },
        |hardware| {
            gain_compensation(&mut phy_blocks_mut(hardware).phy_baseband_config_oracle);
        },
    );
}

#[test]
fn the_i2c_transmit_rate_writes_its_two_fields_then_the_gain_compensation() {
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
            gain_compensation(bb);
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
                w.set_bits_0_15_opaque(0xaa).set_bit_30_opaque(true);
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
                w.set_bit_23_opaque(true);
            });
            bb.wifi_bb.modify_noise_floor_control(|w| {
                w.set_bit_28_opaque(true);
            });
            bb.wifi_bb.modify_noise_floor_enable_0(|w| {
                w.set_bit_0_opaque(true);
            });
            bb.wifi_bb.modify_noise_floor_enable_1(|w| {
                w.set_bit_0_opaque(true);
            });
        },
    );
}

#[test]
fn the_iq_correction_enables_both_modes_of_both_directions() {
    same(
        |hardware| {
            super::enable_iq_correction(hardware);
        },
        |hardware| {
            let bb = &mut phy_blocks_mut(hardware).phy_baseband_config_oracle;
            bb.fe.modify_iq_correction_control(|w| {
                w.set_rx_iq_correction_mode_low(true)
                    .set_rx_iq_correction_mode_high(true);
            });
            bb.fe.modify_iq_correction_aux(|w| {
                w.set_tx_iq_correction_mode_low(true)
                    .set_tx_iq_correction_mode_high(true);
            });
        },
    );
}

#[test]
fn the_front_end_update_sets_two_bits_then_both_rate_bits_high() {
    same(
        |hardware| {
            super::update_front_end(hardware);
        },
        |hardware| {
            let bb = &mut phy_blocks_mut(hardware).phy_baseband_config_oracle;
            bb.fe.modify_word_0c08_opaque(|w| {
                w.set_bit_25_opaque(true);
            });
            bb.fe.modify_word_0c08_opaque(|w| {
                w.set_bit_26_opaque(true);
            });
            bb.fe.modify_adc_rate_and_front_end_control(|w| {
                w.set_bit_0_opaque(Bit0Opaque::High)
                    .set_bit_1_opaque(Bit1Opaque::High);
            });
        },
    );
}

#[test]
fn the_root_correction_s_begin_and_end_alternate_the_modes_and_clear_the_status() {
    // SOURCE: BLOB_LIBPHY_PHY_RX_CAL: the low modes up, then the high ones
    // down; at the end the high ones up, the receive low down, then the
    // PBUS status bit.
    same(
        |hardware| {
            super::begin_rxiq_root_correction(hardware);
            super::end_rxiq_root_correction(hardware);
        },
        |hardware| {
            let blocks = phy_blocks_mut(hardware);
            let bb = &mut blocks.phy_baseband_config_oracle;
            bb.fe.modify_iq_correction_control(|w| {
                w.set_rx_iq_correction_mode_low(true);
            });
            bb.fe.modify_iq_correction_aux(|w| {
                w.set_tx_iq_correction_mode_low(true);
            });
            bb.fe.modify_iq_correction_control(|w| {
                w.set_rx_iq_correction_mode_high(false);
            });
            bb.fe.modify_iq_correction_aux(|w| {
                w.set_tx_iq_correction_mode_high(false);
            });
            bb.fe.modify_iq_correction_control(|w| {
                w.set_rx_iq_correction_mode_high(true);
            });
            bb.fe.modify_iq_correction_aux(|w| {
                w.set_tx_iq_correction_mode_high(true);
            });
            bb.fe.modify_iq_correction_control(|w| {
                w.set_rx_iq_correction_mode_low(false);
            });
            blocks.phy_pbus.modify_status_clock_force(|w| {
                w.set_bit_15_opaque(
                    oer_chips_esp32s31_pac::fe::status_clock_force::Bit15Opaque::Disabled,
                );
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
                w.set_bits_0_23_opaque(U32::constant::<0x433af>());
            });
            frequency.wifi_bb.modify_nrx_frequency_control(|w| {
                w.set_frequency_numerator_shift(U32::constant::<0x17>());
            });
            ops::initialize_baseband_middle(&mut blocks.phy_baseband_config_oracle);
            blocks.modem_syscon_radio.modify_wifi_bb_cfg(|w| {
                w.set_bits_11_13_opaque(Bits11_13Opaque::Initialization);
            });
            ops::initialize_baseband_tail(&mut blocks.phy_baseband_config_oracle);
        },
    );
}

#[test]
fn the_power_detector_s_fields_written_back_are_the_fields_captured() {
    // The capture reads the table's low byte and the calibration field;
    // the write-back writes them, then the SAR control's two bits.
    use oer_tools_test_journal::JournalLog;

    use crate::radio::phy::on_journal::on_journal;
    for fill in [0, u32::MAX] {
        let mut log = JournalLog::new(quiet());
        on_journal(&mut log, fill, |hardware| {
            let bb = &mut phy_blocks_mut(hardware).phy_baseband_config_oracle;
            bb.fe.modify_power_detector_table_1(|w| {
                w.set_bits_0_7_opaque(0x5a);
            });
            bb.fe.modify_power_detector_control(|w| {
                w.set_bits_4_11_opaque(0xc3);
            });
            let saved = ops::capture_txdc_power_detector(bb);
            bb.fe.modify_power_detector_table_1(|w| {
                w.set_bits_0_7_opaque(0x11);
            });
            bb.fe.modify_power_detector_control(|w| {
                w.set_bits_4_11_opaque(0x22);
            });
            super::write_back_txdc_power_detector(hardware, saved);
            let bb = &mut phy_blocks_mut(hardware).phy_baseband_config_oracle;
            assert_eq!(bb.fe.read_power_detector_table_1().bits_0_7_opaque(), 0x5a);
            assert_eq!(bb.fe.read_power_detector_control().bits_4_11_opaque(), 0xc3);
            assert_eq!(
                bb.fe
                    .read_power_detector_sar_control_status()
                    .bits_12_13_opaque()
                    .get(),
                0x3
            );
        });
    }
    let saved_fields = |hardware: &mut Hardware<'_, '_>| {
        let bb = &mut phy_blocks_mut(hardware).phy_baseband_config_oracle;
        bb.fe.modify_power_detector_table_1(|w| {
            w.set_bits_0_7_opaque(0x5a);
        });
        bb.fe.modify_power_detector_control(|w| {
            w.set_bits_4_11_opaque(0xc3);
        });
        ops::capture_txdc_power_detector(bb)
    };
    same(
        |hardware| {
            let saved = saved_fields(hardware);
            super::write_back_txdc_power_detector(hardware, saved);
        },
        |hardware| {
            let _saved = saved_fields(hardware);
            let bb = &mut phy_blocks_mut(hardware).phy_baseband_config_oracle;
            bb.fe.modify_power_detector_table_1(|w| {
                w.set_bits_0_7_opaque(0x5a);
            });
            bb.fe.modify_power_detector_control(|w| {
                w.set_bits_4_11_opaque(0xc3);
            });
            bb.fe.modify_power_detector_sar_control_status(|w| {
                w.set_bits_12_13_opaque(U32::constant::<0x3>());
            });
        },
    );
}

#[test]
fn the_front_end_initialization_writes_its_prefix_then_the_table_base_0xa0_then_its_suffix() {
    // SOURCE: ROM_REV0_PHY_FE_REG_INIT (`phy_fe_reg_init`): the PBus
    // result bit, both edges of word 0x0c08 and the clear of bit 8, the
    // table-memory base between the prefix and the suffix.
    same(
        |hardware| {
            super::initialize_front_end(hardware);
        },
        |hardware| {
            let blocks = phy_blocks_mut(hardware);
            blocks.phy_pbus.modify_read_result_0(|w| {
                w.set_bit_20_opaque(true);
            });
            let bb = &mut blocks.phy_baseband_config_oracle;
            bb.fe.modify_word_0c08_opaque(|w| {
                w.set_bit_25_opaque(true);
            });
            bb.fe.modify_word_0c08_opaque(|w| {
                w.set_bit_26_opaque(true);
            });
            bb.fe.modify_front_end_clear_control(|w| {
                w.set_bit_8_opaque(false);
            });
            blocks
                .phy_clock_oracle
                .fe
                .modify_table_memory_index_source(|w| {
                    w.set_base_index(0xa0);
                });
            ops::initialize_front_end_suffix(&mut blocks.phy_baseband_config_oracle);
        },
    );
}

#[test]
fn the_front_end_reset_lowers_both_bits_then_raises_both() {
    // SOURCE: ROM_REV0_PHY_BLOBRAY_GAPS (`phy_fe_txrx_reset`), each edge
    // by a fresh read.
    same(
        |hardware| {
            super::reset_frontend_txrx(hardware);
        },
        |hardware| {
            let fedata = &mut phy_blocks_mut(hardware).phy_fedata_recovered;
            fedata.modify_word_0440_opaque(|w| {
                w.set_tx_rx_reset_bit_25(false)
                    .set_tx_rx_reset_bit_26(false);
            });
            fedata.modify_word_0440_opaque(|w| {
                w.set_tx_rx_reset_bit_25(true).set_tx_rx_reset_bit_26(true);
            });
        },
    );
}

#[test]
fn the_mac_baseband_enable_sets_bit_28_then_takes_the_wifi_enable_low_then_high() {
    // SOURCE: S31_MODEM_SYSCON_STRUCT: the Wi-Fi enable's edge after the
    // MAC baseband's bit, each by a fresh read.
    use oer_chips_esp32s31_pac::modem_syscon::wifi_bb_cfg::{Bit28Opaque, WifiEnable};
    same(
        |hardware| {
            crate::radio::phy::frequency::enable_mac_baseband(hardware);
        },
        |hardware| {
            let syscon = &mut phy_blocks_mut(hardware).modem_syscon_radio;
            syscon.modify_wifi_bb_cfg(|w| {
                w.set_bit_28_opaque(Bit28Opaque::Enabled);
            });
            syscon.modify_wifi_bb_cfg(|w| {
                w.set_wifi_enable(WifiEnable::Disabled);
            });
            syscon.modify_wifi_bb_cfg(|w| {
                w.set_wifi_enable(WifiEnable::Enabled);
            });
        },
    );
}
