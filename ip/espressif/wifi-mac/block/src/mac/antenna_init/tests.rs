//! The cold antenna transaction: its 34 edges, one after another.

use oer_portable_values_bounded::{Index, bits::U32};

use crate::mac::tests::same;

/// The banks in the vendor's order, the last first.
const BANKS: [Index<4>; 4] = [
    Index::constant::<3>(),
    Index::constant::<2>(),
    Index::constant::<1>(),
    Index::constant::<0>(),
];

#[test]
fn each_word_loses_the_reset_s_choice_then_takes_its_antenna_by_three_edges() {
    same(
        |mac| mac.init_antenna(),
        |mac| {
            let (vectors, init) = (&mut mac.tx_queue_vector, &mut mac.antenna_init);
            for bank in BANKS {
                vectors.modify_length_control(bank, |w| {
                    w.clear_txrx_queue_antenna_last()
                        .clear_txrx_queue_antenna_value()
                        .clear_txrx_queue_antenna_enable();
                });
            }
            // Bits 2 to 0.
            for bank in BANKS {
                init.modify_bank_control(bank, |w| {
                    w.set_bits_0_1_opaque(U32::constant::<0>())
                        .clear_bit_2_opaque();
                });
            }
            for bank in BANKS {
                vectors.modify_length_control(bank, |w| {
                    w.clear_tx_queue_antenna_last();
                });
                vectors.modify_length_control(bank, |w| {
                    w.set_tx_queue_antenna_enable();
                });
                vectors.modify_length_control(bank, |w| {
                    w.clear_tx_queue_antenna_value();
                });
            }
            for bank in BANKS {
                init.modify_bank_control(bank, |w| {
                    w.clear_bit_3_opaque();
                });
                init.modify_bank_control(bank, |w| {
                    w.set_bit_5_opaque();
                });
                init.modify_bank_control(bank, |w| {
                    w.clear_bit_4_opaque();
                });
            }
            init.modify_common_control(|w| {
                w.set_bits_0_1_opaque(U32::constant::<0>())
                    .clear_bit_2_opaque();
            });
            init.modify_common_control(|w| {
                w.set_bit_5_opaque();
            });
        },
    );
}
