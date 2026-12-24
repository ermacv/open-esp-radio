//! The `mac_txrx_init` transactions: every edge, one after another.

use oer_portable_values_bounded::{Index, bits::U32};

use super::DelaySlot;
use crate::mac::tests::same;
use crate::registers::{ack_cck_rate_table, ack_rate_table, cts_cck_rate_table, cts_rate_table};

#[test]
fn a_delay_slot_is_the_vendor_s_remainder() {
    for (random, slot) in [(0, 0), (7, 7), (10, 10), (11, 0), (u32::MAX, 3)] {
        assert_eq!(DelaySlot::from_random(random).value(), slot);
    }
}

#[test]
fn the_prefix_makes_its_eighteen_edges_and_admits_bar_and_ps_poll_on_two_queues() {
    same(
        |mac| mac.init_txrx_prefix(),
        |mac| {
            let init = &mut mac.txrx_prefix;
            init.modify_txrx_prefix_feature_edges(|w| {
                w.set_bit_31_opaque()
                    .set_bit_23_opaque()
                    .set_bit_15_opaque()
                    .set_bit_13_opaque();
            });
            init.modify_txrx_prefix_feature_edges(|w| {
                w.set_bit_12_opaque();
            });
            init.modify_txrx_prefix_feature_edges(|w| {
                w.set_bit_28_opaque();
            });
            init.modify_mode_control(|w| {
                w.clear_bit_3_opaque();
            });
            let (zero, one) = (Index::constant::<0>(), Index::constant::<1>());
            for queue in [zero, one, Index::constant::<2>(), Index::constant::<3>()] {
                init.modify_rx_control_frame_dump(queue, |w| {
                    w.set_bits_16_22_opaque(U32::constant::<0>())
                        .clear_control_wrapper_enable()
                        .clear_block_ack_request_enable()
                        .clear_block_ack_enable()
                        .clear_ps_poll_enable()
                        .clear_rts_enable()
                        .clear_cts_enable()
                        .clear_ack_enable()
                        .clear_cf_end_enable()
                        .clear_cf_end_ack_enable();
                });
            }
            for queue in [zero, one] {
                init.modify_rx_control_frame_dump(queue, |w| {
                    w.set_block_ack_request_enable();
                });
            }
            for queue in [zero, one] {
                init.modify_rx_control_frame_dump(queue, |w| {
                    w.set_ps_poll_enable();
                });
            }
            init.modify_txrx_prefix_feature_edges(|w| {
                w.set_bit_9_opaque();
            });
            init.modify_control_edges(|w| {
                w.set_bit_0_opaque();
            });
            init.modify_control_edges(|w| {
                w.set_bit_4_opaque();
            });
            init.modify_timing_control(|w| {
                w.set_bit_31_opaque();
            });
            init.modify_timing_control(|w| {
                w.set_bits_20_27_opaque(0x1b);
            });
            init.modify_txrx_prefix_shared_enable_control(|w| {
                w.set_bits_0_1_opaque(U32::constant::<3>());
            });
        },
    );
}

/// The rate codes as numbers: a six-megabit answer to BPSK, twelve to QPSK,
/// twenty-four to 16-QAM; the DSSS rates to themselves.
#[test]
fn the_callbacks_write_the_delays_of_their_slot_the_rates_and_the_hang_time() {
    for slot in [0_u32, 7, 10] {
        same(
            |mac| mac.init_txrx_callbacks(DelaySlot::from_random(slot)),
            |mac| {
                let callbacks = &mut mac.txrx_callbacks;
                let of = |base: u32| U32::<10>::new(base + slot).expect("a delay of ten bits");
                callbacks.modify_delay_primary(|w| {
                    w.set_rx_cck_delay(U32::constant::<0x3b9>());
                });
                callbacks.modify_delay_primary(|w| {
                    w.set_rx_ofdm_delay(of(0xf5));
                });
                callbacks.modify_delay_primary(|w| {
                    w.set_tx_ofdm_delay(U32::constant::<0x5e>());
                });
                callbacks.modify_delay_secondary(|w| {
                    w.set_rx_11g_ofdm_delay(of(0xfa));
                });
                callbacks.modify_delay_secondary(|w| {
                    w.set_tx_cck_delay(U32::constant::<0x276>());
                });
                callbacks.store_ack_rate_table(ack_rate_table::Whole {
                    bpsk_rate: 0x0b,
                    qpsk_rate: 0x0a,
                    qam16_rate: 0x09,
                    bits_24_31_opaque: 0,
                });
                callbacks.store_cts_rate_table(cts_rate_table::Whole {
                    bpsk_rate: 0x0b,
                    qpsk_rate: 0x0a,
                    qam16_rate: 0x09,
                    bits_24_31_opaque: 0,
                });
                callbacks.store_ack_cck_rate_table(ack_cck_rate_table::Whole {
                    rate_1m: 0x00,
                    rate_2m: 0x01,
                    rate_2m_short_preamble: 0x05,
                    bits_24_27_opaque: U32::ZERO,
                    bits_28_29_opaque: U32::ZERO,
                    bit_30_opaque: U32::ZERO,
                    bit_31_opaque: U32::ZERO,
                });
                callbacks.store_cts_cck_rate_table(cts_cck_rate_table::Whole {
                    rate_1m: 0x00,
                    rate_2m: 0x01,
                    rate_2m_short_preamble: 0x05,
                    bits_24_31_opaque: 0,
                });
                callbacks.modify_bb_rx_hang_control(|w| {
                    w.set_hang_time(U32::constant::<0x00f>());
                });
            },
        );
    }
}

#[test]
fn the_hang_time_alone_is_one_edge() {
    same(
        |mac| mac.set_bb_rx_hang_time(),
        |mac| {
            mac.txrx_callbacks.modify_bb_rx_hang_control(|w| {
                w.set_hang_time(U32::constant::<0x00f>());
            });
        },
    );
}

#[test]
fn the_suffix_makes_its_eight_edges() {
    same(
        |mac| mac.init_txrx_suffix(),
        |mac| {
            let callbacks = &mut mac.txrx_callbacks;
            callbacks.modify_bb_rx_hang_control(|w| {
                w.set_bit_31_opaque();
            });
            callbacks.modify_bb_rx_hang_control(|w| {
                w.set_bit_30_opaque();
            });
            let init = &mut mac.txrx_suffix;
            init.modify_default_image_a(|w| {
                w.set_bits_0_11_opaque(U32::constant::<0x0f0>());
            });
            init.modify_field_control(|w| {
                w.set_bits_4_7_opaque(U32::constant::<4>());
            });
            init.modify_gate_control(|w| {
                w.set_bits_16_30_opaque(U32::constant::<0x7fff>());
            });
            init.modify_gate_control(|w| {
                w.set_bit_31_opaque();
            });
            init.modify_aux_enable(|w| {
                w.set_bit_1_opaque();
            });
        },
    );
}
