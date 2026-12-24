//! The transmit counters.

use super::TransmitStatistics;
use crate::mac::tests::{read_answered, stored};

#[test]
fn a_difference_goes_over_the_wrap() {
    let of = |tx_rts, tx_cts, track, trcts| TransmitStatistics {
        tx_rts,
        tx_cts,
        track,
        trcts,
    };
    assert_eq!(
        of(2, 12, 25, 37).wrapping_delta_since(of(u32::MAX, 9, 20, 30)),
        of(3, 3, 5, 7)
    );
}

#[test]
fn each_counter_is_its_own_word_and_nothing_is_written() {
    // Each word answers its own offset.
    let read = read_answered(|read| read.offset.get(), |mac| mac.transmit_statistics());
    assert_eq!(
        read,
        TransmitStatistics {
            tx_rts: 0xe08,
            tx_cts: 0xe0c,
            track: 0xe10,
            trcts: 0xe14,
        }
    );
    assert!(
        stored(0, |mac| {
            mac.transmit_statistics();
        })
        .is_empty()
    );
}
