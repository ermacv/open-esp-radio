//! The clock gates' operations on the journal of register accesses, each
//! against the PAC's accessors with literal values on a second journal,
//! over memory of no bits and of every bit set.

use oer_ip_espressif_fe_block::registers as fe;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::wifi_bb;

use crate::{
    phy_blocks_mut,
    radio::phy::{
        on_journal::{Placement, quiet, same_accesses},
        registers::ClockRegisters,
    },
};

/// `operation` and `expected` on the clock's block make the same accesses
/// over each fill.
fn same_on_clock(
    operation: impl for<'a> Fn(&mut ClockRegisters<Placement<'a>>),
    expected: impl for<'a> Fn(&mut ClockRegisters<Placement<'a>>),
) {
    for fill in [0, u32::MAX] {
        same_accesses(
            quiet,
            fill,
            |hardware| operation(&mut phy_blocks_mut(hardware).phy_clock_oracle),
            |hardware| expected(&mut phy_blocks_mut(hardware).phy_clock_oracle),
        );
    }
}

#[test]
fn the_calibration_clock_is_bit_2_set_then_cleared() {
    // SOURCE: ROM_REV0_PHY_CLOCK: one fresh read each.
    same_on_clock(
        |clock| {
            super::enable_calibration_clock(clock);
            super::disable_calibration_clock(clock);
        },
        |clock| {
            clock.fe.modify_word_0800_opaque(|w| {
                w.set_bit_2_opaque();
            });
            clock.fe.modify_word_0800_opaque(|w| {
                w.clear_bit_2_opaque();
            });
        },
    );
}

#[test]
fn the_internal_clocks_open_with_two_whole_words_and_one_field() {
    // SOURCE: ROM_REV0_PHY_CLOCK (`phy_open_fe_bb_clk`): the front end's
    // word written whole, its gate pair by a fresh read, the baseband's
    // word written whole.
    same_on_clock(
        |clock| {
            super::open_frontend_baseband_internal_clocks(clock);
        },
        |clock| {
            clock.fe.write_word_0400_opaque(|w| {
                w.set_bits_0_2_opaque(U32::constant::<0x7>())
                    .set_bits_5_8_opaque(U32::constant::<0xf>());
            });
            clock.fe.modify_word_0800_opaque(|w| {
                w.set_bits_0_1_opaque(fe::word_0800_opaque::Bits0_1Opaque::Open);
            });
            clock.wifi_bb.write_word_0c80_opaque(|w| {
                w.set_state(wifi_bb::word_0c80_opaque::State::Open);
            });
        },
    );
}
