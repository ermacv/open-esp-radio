//! The receive counters: what each is read from, and their differences.

use oer_portable_machine_model::Read;

use super::{DecodeErrorStatistics, HangStatistics, PrimaryStatistics, ReceiveStatistics};
use crate::mac::tests::{Registers, read_answered, same_answered};

/// Another number in every word, each octet of it another: a counter read from the
/// next word or the other half shows.
fn numbered(read: &Read) -> u32 {
    read.offset.get().wrapping_mul(0x0101_0107) ^ 0x8421_0000
}

/// Every counter from its own register, in the decoder's order of the three groups.
fn counters(mac: &Registers<'_>) -> ReceiveStatistics {
    let mpdu = mac.words.read_mpdu_and_cfo();
    let abort = mac.words.read_abort();
    let hang = mac.words.read_hang();
    ReceiveStatistics {
        primary: PrimaryStatistics {
            mpdu_count: mpdu.mpdu_count(),
            cfo_accumulator: mpdu.cfo_accumulator().cast_signed(),
            fcs_error: mac.words.read_fcs_error().count(),
            abort: abort.count(),
            abort_fcs_pass: abort.fcs_pass_count(),
            he_sig_b_error: mac.words.read_nrx_he_sig_b_error().count(),
            same_bm_error: mac.words.read_same_bm_error().count(),
            signal_field: mac.words.read_signal_field().count(),
            end: mac.words.read_end().count(),
            data_success: mac.words.read_data_success().count(),
            other_unicast: mac.words.read_other_unicast().count(),
            buffer_full: mac.words.read_buffer_full().count(),
            fifo_overflow: mac.words.read_fifo_overflow().count(),
            tkip_error: mac.words.read_tkip_error().count(),
            bt_block_error: mac.words.read_bt_block_error().count(),
            frequency_hop_error: mac.words.read_frequency_hop_error().count(),
            last_unmatched_error: mac.words.read_last_unmatched_error().count(),
            ack_interrupt: mac.words.read_ack_interrupt().count(),
            rts_interrupt: mac.words.read_rts_interrupt().count(),
        },
        decode_errors: DecodeErrorStatistics {
            brx_agc: mac.words.read_brx_error_agc().count(),
            brx: mac.words.read_brx_error().count(),
            nrx: mac.words.read_nrx_error().count(),
            nrx_abort: mac.words.read_nrx_error_abort().count(),
            nrx_agc_exit: mac.words.read_nrx_error_agc_exit().count(),
            nrx_baseband_off: mac.words.read_nrx_error_baseband_off().count(),
            nrx_fdm_watchdog: mac.words.read_nrx_error_fdm_watchdog().count(),
            nrx_restart: mac.words.read_nrx_error_restart().count(),
            nrx_service: mac.words.read_nrx_error_service().count(),
            nrx_tx_over: mac.words.read_nrx_error_tx_over().count(),
            nrx_unsupported: mac.words.read_nrx_unsupported().count(),
            nrx_power_drop: mac.words.read_nrx_error_power_drop().count(),
            nrx_he_format: mac.words.read_nrx_he_format().count(),
            nrx_ht_sig: mac.words.read_nrx_ht_sig_error().count(),
            nrx_he_unsupported: mac.words.read_nrx_he_unsupported().count(),
            nrx_he_sig_a_crc: mac.words.read_nrx_he_sig_a_crc().count(),
        },
        hang: HangStatistics {
            rx: hang.rx_count(),
            tx: hang.tx_count(),
            rx_tx_hang: mac.words.read_rx_tx_hang().count(),
            rx_tx_panic: mac.words.read_rx_tx_panic().count(),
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
    let losses = read_answered(numbered, |mac| mac.receive_losses());
    assert_eq!(
        (losses.fcs_error, losses.buffer_full, losses.fifo_overflow),
        (
            whole.primary.fcs_error,
            whole.primary.buffer_full,
            whole.primary.fifo_overflow
        )
    );
}

/// The hang counters are three reads, what was received and not given three, and nothing is
/// written.
#[test]
fn the_short_readings_read_no_other_word() {
    same_answered(
        numbered,
        |mac| {
            let _ = mac.hang_statistics();
            let _ = mac.receive_losses();
        },
        |mac| {
            let _ = mac.words.read_hang();
            let _ = mac.words.read_rx_tx_hang();
            let _ = mac.words.read_rx_tx_panic();
            let _ = mac.words.read_fcs_error();
            let _ = mac.words.read_buffer_full();
            let _ = mac.words.read_fifo_overflow();
        },
    );
}
