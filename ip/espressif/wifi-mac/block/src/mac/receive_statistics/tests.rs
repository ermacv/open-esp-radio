//! The receive counters: what each is read from, and their differences.

use oer_portable_machine_model::Read;

use super::{
    DecodeErrorStatistics, DecodeErrorStatisticsDelta, HangStatistics, HangStatisticsDelta,
    PrimaryStatistics, PrimaryStatisticsDelta, ReceiveStatistics, cfo_scaled_40,
};
use crate::mac::tests::{Registers, read_answered, same_answered};

fn primary(mpdu_count: u16, buffer_full: u16) -> PrimaryStatistics {
    PrimaryStatistics {
        mpdu_count,
        cfo_scaled_40: -80,
        fcs_error: 2,
        abort: 3,
        abort_fcs_pass: 4,
        power_drop_error: 5,
        he_sig_b_error: 6,
        same_bm_error: 7,
        signal_field: 8,
        end: 9,
        data_success: 10,
        other_unicast: 11,
        buffer_full,
        fifo_overflow: 12,
        tkip_error: 13,
        bt_block_error: 14,
        frequency_hop_error: 15,
        last_unmatched_error: 16,
        ack_interrupt: 17,
        rts_interrupt: 18,
    }
}

/// The halfword as a signed number, by forty: the decoder's print.
#[test]
fn the_frequency_offset_is_a_signed_halfword_by_forty() {
    for (raw, scaled) in [
        (0, 0),
        (1, 40),
        (0xffff, -40),
        (0x8000, -1_310_720),
        (0x7fff, 1_310_680),
    ] {
        assert_eq!(cfo_scaled_40(raw), scaled);
    }
}

#[test]
fn primary_counter_delta_preserves_sixteen_bit_wrap() {
    let earlier = primary(0xfffe, 0xffff);
    let mut current = primary(3, 2);
    current.fcs_error = 9;

    let delta = current.wrapping_delta_since(earlier);
    assert_eq!(
        delta,
        PrimaryStatisticsDelta {
            mpdu_count: 5,
            fcs_error: 7,
            buffer_full: 3,
            ..PrimaryStatisticsDelta::default()
        }
    );
}

#[test]
fn decode_counter_delta_wraps_at_ten_bits() {
    let earlier = DecodeErrorStatistics {
        brx_agc: 0x03fe,
        brx: 4,
        nrx: 0,
        nrx_abort: 0,
        nrx_agc_exit: 0,
        nrx_baseband_off: 0,
        nrx_fdm_watchdog: 0,
        nrx_restart: 0,
        nrx_service: 0,
        nrx_tx_over: 0,
        nrx_unsupported: 0,
        nrx_he_format: 0,
        nrx_ht_sig: 0,
        nrx_he_unsupported: 0,
        nrx_he_sig_a_crc: 0,
    };
    let mut current = earlier;
    current.brx_agc = 3;
    current.brx = 9;

    assert_eq!(
        current.wrapping_delta_since(earlier),
        DecodeErrorStatisticsDelta {
            brx_agc: 5,
            brx: 5,
            ..DecodeErrorStatisticsDelta::default()
        }
    );
}

#[test]
fn hang_counter_delta_uses_each_hardware_storage_width() {
    let earlier = HangStatistics {
        rx: 0xff,
        tx: 2,
        rx_tx_hang: u32::MAX,
        rx_tx_panic: 5,
    };
    let current = HangStatistics {
        rx: 1,
        tx: 7,
        rx_tx_hang: 2,
        rx_tx_panic: 9,
    };

    assert_eq!(
        current.wrapping_delta_since(earlier),
        HangStatisticsDelta {
            rx: 2,
            tx: 5,
            rx_tx_hang: 3,
            rx_tx_panic: 4,
        }
    );
}

/// Another number in every word, each octet of it another: a counter read from the
/// next word or the other half shows.
fn numbered(read: &Read) -> u32 {
    read.offset.get().wrapping_mul(0x0101_0107) ^ 0x8421_0000
}

/// Every counter from its own register, in the decoder's order of the three groups.
fn counters(mac: &Registers<'_>) -> ReceiveStatistics {
    let words = &mac.rx_statistics;
    let mpdu = words.read_mpdu_and_cfo();
    let abort = words.read_abort();
    let hang = mac.rx_hang_statistics.read_hang();
    ReceiveStatistics {
        primary: PrimaryStatistics {
            mpdu_count: mpdu.mpdu_count(),
            cfo_scaled_40: i32::from(mpdu.cfo_accumulator().cast_signed()) * 40,
            fcs_error: words.read_fcs_error().count(),
            abort: abort.count(),
            abort_fcs_pass: abort.fcs_pass_count(),
            power_drop_error: words.read_nrx_error_power_drop().count().to_u16(),
            he_sig_b_error: words.read_nrx_he_sig_b_error().count(),
            same_bm_error: words.read_same_bm_error().count(),
            signal_field: words.read_signal_field().count(),
            end: words.read_end().count(),
            data_success: words.read_data_success().count(),
            other_unicast: words.read_other_unicast().count(),
            buffer_full: words.read_buffer_full().count(),
            fifo_overflow: words.read_fifo_overflow().count(),
            tkip_error: words.read_tkip_error().count(),
            bt_block_error: words.read_bt_block_error().count(),
            frequency_hop_error: words.read_frequency_hop_error().count(),
            last_unmatched_error: words.read_last_unmatched_error().count(),
            ack_interrupt: words.read_ack_interrupt().count(),
            rts_interrupt: words.read_rts_interrupt().count(),
        },
        decode_errors: DecodeErrorStatistics {
            brx_agc: words.read_brx_error_agc().count().to_u16(),
            brx: words.read_brx_error().count().to_u16(),
            nrx: words.read_nrx_error().count().to_u16(),
            nrx_abort: words.read_nrx_error_abort().count().to_u16(),
            nrx_agc_exit: words.read_nrx_error_agc_exit().count().to_u16(),
            nrx_baseband_off: words.read_nrx_error_baseband_off().count().to_u16(),
            nrx_fdm_watchdog: words.read_nrx_error_fdm_watchdog().count().to_u16(),
            nrx_restart: words.read_nrx_error_restart().count().to_u16(),
            nrx_service: words.read_nrx_error_service().count().to_u16(),
            nrx_tx_over: words.read_nrx_error_tx_over().count().to_u16(),
            nrx_unsupported: words.read_nrx_unsupported().count().to_u16(),
            nrx_he_format: words.read_nrx_he_format().count().to_u16(),
            nrx_ht_sig: words.read_nrx_ht_sig_error().count().to_u16(),
            nrx_he_unsupported: words.read_nrx_he_unsupported().count().to_u16(),
            nrx_he_sig_a_crc: words.read_nrx_he_sig_a_crc().count().to_u16(),
        },
        hang: HangStatistics {
            rx: hang.rx_count(),
            tx: hang.tx_count(),
            rx_tx_hang: mac.rx_hang_statistics.read_rx_tx_hang().count(),
            rx_tx_panic: mac.rx_hang_statistics.read_rx_tx_panic().count(),
        },
    }
}

#[test]
fn every_counter_is_its_own_register_s() {
    assert_eq!(
        read_answered(numbered, |mac| mac.receive_statistics()),
        read_answered(numbered, |mac| counters(mac)),
    );
}

#[test]
fn the_two_short_readings_are_the_whole_one_s() {
    let whole = read_answered(numbered, |mac| mac.receive_statistics());
    assert_eq!(
        read_answered(numbered, |mac| mac.hang_statistics()),
        whole.hang
    );
    assert_eq!(
        read_answered(numbered, |mac| mac.receive_buffer_full_count()),
        whole.primary.buffer_full
    );
}

/// The hang counters are three reads, the starvation counter one, and nothing is
/// written.
#[test]
fn the_short_readings_read_no_other_word() {
    same_answered(
        numbered,
        |mac| {
            let _ = mac.hang_statistics();
            let _ = mac.receive_buffer_full_count();
        },
        |mac| {
            let hangs = &mac.rx_hang_statistics;
            let _ = hangs.read_hang();
            let _ = hangs.read_rx_tx_hang();
            let _ = hangs.read_rx_tx_panic();
            let _ = mac.rx_statistics.read_buffer_full();
        },
    );
}
