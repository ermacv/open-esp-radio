//! The front end's clocks and the forced gain beside them, each operation against the generated
//! accessors with literal values on a second journal, over memory of no bits and of every bit set.

use oer_ip_espressif_fe_block::{
    clocks::DigitalGain,
    registers::{
        Clocks, table_memory_index_source::ForceDigitalGainEnable, word_0800_opaque::Bits0_1Opaque,
    },
};
use oer_portable_values_bounded::Index;
use oer_portable_values_bounded::bits::U32;

use super::on_journal::{Devices, Placed, quiet, same_over_fills};

fn same_on_clocks(
    operation: impl for<'l> Fn(&mut Clocks<Placed<'l, Devices>>),
    expected: impl for<'l> Fn(&mut Clocks<Placed<'l, Devices>>),
) {
    same_over_fills(
        quiet,
        |hardware| operation(&mut hardware.clocks),
        |hardware| expected(&mut hardware.clocks),
    );
}

#[test]
fn the_calibration_clock_is_bit_2_set_then_cleared() {
    // SOURCE(esp32s31): ROM_REV0_PHY_CLOCK: one fresh read each.
    same_on_clocks(
        |clock| {
            clock.enable_calibration_clock();
            clock.disable_calibration_clock();
        },
        |clock| {
            clock.modify_word_0800_opaque(|w| {
                w.set_bit_2_opaque();
            });
            clock.modify_word_0800_opaque(|w| {
                w.clear_bit_2_opaque();
            });
        },
    );
}

#[test]
fn the_gates_open_and_close_with_a_whole_word_and_a_field() {
    // SOURCE(esp32s31): ROM_REV0_PHY_CLOCK (`phy_open_fe_bb_clk`), BLOB_LIBPHY_PHY_CLOSE_FE_BB_CLK:
    // the first word written whole, the gate pair by a fresh read.
    same_on_clocks(
        |clock| {
            clock.open();
            clock.close();
        },
        |clock| {
            clock.write_word_0400_opaque(|w| {
                w.set_bits_0_2_opaque(U32::constant::<0x7>())
                    .set_bits_5_8_opaque(U32::constant::<0xf>());
            });
            clock.modify_word_0800_opaque(|w| {
                w.set_bits_0_1_opaque(Bits0_1Opaque::Open);
            });
            clock.write_word_0400_opaque(|w| {
                w.set_bits_0_2_opaque(U32::constant::<0x0>())
                    .set_bits_5_8_opaque(U32::constant::<0x0>());
            });
            clock.modify_word_0800_opaque(|w| {
                w.set_bits_0_1_opaque(Bits0_1Opaque::Closed);
            });
        },
    );
}

#[test]
fn the_forced_digital_gain_writes_the_enable_then_both_bytes() {
    // SOURCE(esp32s31): BLOB_LIBPHY_PHY_BASEBAND_CONFIG: the byte as two's
    // complement, -2 as 0xfe.
    same_on_clocks(
        |clock| {
            clock.configure_forced_digital_gain(
                ForceDigitalGainEnable::Enabled,
                DigitalGain::new(-2),
            );
        },
        |clock| {
            clock.modify_table_memory_index_source(|w| {
                w.set_force_digital_gain_enable(ForceDigitalGainEnable::Enabled);
            });
            clock.modify_table_memory_index_source(|w| {
                w.set_forced_digital_gain_0(0xfe);
            });
            clock.modify_table_memory_index_source(|w| {
                w.set_forced_digital_gain_1(0xfe);
            });
        },
    );
}

#[test]
fn the_gain_parameters_are_121_then_120_with_its_offset() {
    // SOURCE(esp32s31): ROM_REV0_PHY_AGC (`phy_agc_reg_init`): parameter 120 0x12 gives 0x62.
    same_over_fills(
        quiet,
        |hardware| {
            hardware
                .agc
                .set_gain_parameters(Index::constant::<0x40>(), Index::constant::<0x12>())
        },
        |hardware| {
            hardware.agc.modify_agc_parameter_control(|w| {
                w.set_bits_4_11_opaque(0x40);
            });
            hardware.agc.modify_agc_parameter_control(|w| {
                w.set_bits_12_19_opaque(0x62);
            });
        },
    );
}
