//! The baseband's operations on the journal of register accesses, each
//! against the PAC's accessors with literal values on a second journal,
//! over memory of no bits and of every bit set.

use oer_portable_values_bounded::bits::U32;

use super as ops;
use crate::{
    phy_blocks_mut,
    radio::phy::{
        on_journal::{Placement, quiet, same_accesses},
        registers::BasebandRegisters,
    },
    types::PhyTxPowerTracking,
};

/// `operation` and `expected` on the baseband's block make the same
/// accesses over each fill.
fn same_on_baseband(
    operation: impl for<'a> Fn(&mut BasebandRegisters<Placement<'a>>),
    expected: impl for<'a> Fn(&mut BasebandRegisters<Placement<'a>>),
) {
    for fill in [0, u32::MAX] {
        same_accesses(
            quiet,
            fill,
            |hardware| operation(&mut phy_blocks_mut(hardware).phy_baseband_config_oracle),
            |hardware| expected(&mut phy_blocks_mut(hardware).phy_baseband_config_oracle),
        );
    }
}

#[test]
fn the_power_tracking_writes_its_fourteen_fields_in_the_blob_s_order() {
    // SOURCE: BLOB_LIBPHY_PHY_BASEBAND_CONFIG: the enable, then each
    // field by a fresh read, the adjacent bits of word 1 apart.
    same_on_baseband(
        |bb| ops::configure_tx_power_tracking(bb, PhyTxPowerTracking::Enabled),
        |bb| {
            let w = &mut bb.wifi_bb;
            w.modify_tx_power_track_control_0(|w| {
                w.set_track_enable(PhyTxPowerTracking::Enabled);
            });
            w.modify_tx_power_track_control_0(|w| {
                w.set_bits_1_4_opaque(U32::constant::<0x0>());
            });
            w.modify_tx_power_track_control_0(|w| {
                w.set_bits_5_9_opaque(U32::constant::<0x1f>());
            });
            w.modify_tx_power_track_control_1(|w| {
                w.clear_bit_0_opaque();
            });
            w.modify_tx_power_track_control_1(|w| {
                w.clear_bit_1_opaque();
            });
            w.modify_tx_power_track_control_3(|w| {
                w.set_bits_8_15_opaque(0x79);
            });
            w.modify_tx_power_track_control_3(|w| {
                w.set_bits_0_7_opaque(0x83);
            });
            w.modify_tx_power_track_control_2(|w| {
                w.set_bits_24_31_opaque(0x8d);
            });
            w.modify_tx_power_track_control_2(|w| {
                w.set_bits_16_23_opaque(0x96);
            });
            w.modify_tx_power_track_control_2(|w| {
                w.set_bits_8_15_opaque(0xa0);
            });
            w.modify_tx_power_track_control_2(|w| {
                w.set_bits_0_7_opaque(0xb1);
            });
            w.modify_tx_power_track_control_1(|w| {
                w.set_bits_23_30_opaque(0xbe);
            });
            w.modify_tx_power_track_control_1(|w| {
                w.set_bits_15_22_opaque(0xd2);
            });
            w.modify_tx_power_track_control_1(|w| {
                w.set_bits_7_14_opaque(0xe6);
            });
        },
    );
}

#[test]
fn channel_14_s_field_is_one_on_channel_14_and_three_elsewhere() {
    // SOURCE: pinned `libphy.a`, `phy_chan14_mic_cfg_new`: bits 14:13 of
    // the word are 1 for channel 14 and 3 for any other channel.
    use crate::radio::phy::baseband::PhyChannel14Field;
    for (field, image) in [
        (PhyChannel14Field::Channel14, U32::constant::<0x1>()),
        (PhyChannel14Field::OtherChannel, U32::constant::<0x3>()),
    ] {
        same_on_baseband(
            |bb| ops::configure_channel_14_field(bb, field),
            |bb| {
                bb.wifi_bb.modify_word_0400_opaque(|w| {
                    w.set_tx_11b_filter_select(image);
                });
            },
        );
    }
}

#[test]
fn the_baseband_initialization_writes_its_prefix_middle_and_tail() {
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION (`phy_bb_reg_init`):
    // the three local parts in their order.
    same_on_baseband(
        |bb| {
            ops::initialize_baseband_prefix(bb);
            ops::initialize_baseband_middle(bb);
            ops::initialize_baseband_tail(bb);
        },
        |bb| {
            let w = &mut bb.wifi_bb;
            w.modify_word_0400_opaque(|w| {
                w.set_tx_11b_filter_select(U32::constant::<0x3>());
            });
            w.modify_word_0808_opaque(|w| {
                w.set_bits_7_13_opaque(U32::constant::<0x60>());
            });
            w.modify_word_08dc_opaque(|w| {
                w.set_bits_7_13_opaque(U32::constant::<0x2>());
            });
            w.modify_word_08e4_opaque(|w| {
                w.clear_bit_22_opaque();
            });
            w.modify_baseband_tx_pa_timing(|w| {
                w.set_bits_12_19_opaque(0x0);
            });
            w.modify_word_090c_opaque(|w| {
                w.clear_bit_11_opaque();
            });
            w.modify_word_0ca8_opaque(|w| {
                w.set_bit_20_opaque();
            });
            w.modify_word_0980_opaque(|w| {
                w.clear_bit_25_opaque();
            });
            w.modify_word_0890_opaque(|w| {
                w.clear_he_ru26_good_response_disable();
            });
            w.modify_word_0890_opaque(|w| {
                w.set_he_ru26_good_response_enable();
            });
            w.modify_word_0a28_opaque(|w| {
                w.clear_bit_22_opaque();
            });
            w.modify_word_0cd0_opaque(|w| {
                w.set_bit_0_opaque()
                    .set_bit_1_opaque()
                    .set_bit_2_opaque()
                    .set_bit_3_opaque()
                    .set_bits_16_19_opaque(U32::constant::<0xf>());
            });
            w.modify_baseband_tx_pa_control(|w| {
                w.set_bit_9_opaque();
            });
            w.modify_word_043c_opaque(|w| {
                w.set_bits_6_7_opaque(U32::constant::<0x0>());
            });
            w.modify_word_043c_opaque(|w| {
                w.clear_bit_8_opaque();
            });
            w.modify_word_0428_opaque(|w| {
                w.set_bit_14_opaque();
            });
            w.modify_word_0428_opaque(|w| {
                w.set_bits_8_13_opaque(U32::constant::<0x15>());
            });
            w.modify_word_0cd0_opaque(|w| {
                w.set_bit_0_opaque()
                    .set_bit_1_opaque()
                    .set_bit_2_opaque()
                    .set_bit_3_opaque()
                    .set_bits_16_19_opaque(U32::constant::<0xf>());
            });
        },
    );
}

#[test]
fn the_pa_on_configuration_s_two_parts_write_their_words() {
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION.
    same_on_baseband(
        |bb| {
            ops::configure_tx_pa_on_control(bb);
        },
        |bb| {
            bb.wifi_bb.modify_baseband_tx_pa_control(|w| {
                w.set_bits_11_20_opaque(U32::constant::<0x14>());
            });
        },
    );
    same_on_baseband(
        |bb| {
            ops::configure_tx_pa_on_table(bb);
        },
        |bb| {
            bb.wifi_bb.write_word_0c6c_opaque(|w| {
                w.set_bits_0_31_opaque(0x0661_a45f);
            });
            bb.wifi_bb.modify_baseband_tx_pa_timing(|w| {
                w.set_bits_0_9_opaque(U32::constant::<0x1e>());
            });
        },
    );
}
