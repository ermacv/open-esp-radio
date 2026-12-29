//! The transmit counters.

use super::TransmitStatistics;
use crate::mac::tests::{read_answered, same};
use oer_portable_machine_model::Read;
use std::collections::BTreeSet;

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
    let answer = |read: &Read| read.offset.get();
    let words = read_answered(answer, |mac| {
        let words = &mac.words;
        TransmitStatistics {
            tx_rts: words.read_tx_rts().value(),
            tx_cts: words.read_tx_cts().value(),
            track: words.read_track().value(),
            trcts: words.read_trcts().value(),
        }
    });
    let distinct = BTreeSet::from([words.tx_rts, words.tx_cts, words.track, words.trcts]);
    assert_eq!(distinct.len(), 4);
    assert_eq!(
        read_answered(answer, |mac| mac.transmit_statistics()),
        words
    );
    // Each is read once, and that is all.
    same(
        |mac| {
            mac.transmit_statistics();
        },
        |mac| {
            let words = &mac.words;
            words.read_tx_rts();
            words.read_tx_cts();
            words.read_track();
            words.read_trcts();
        },
    );
}
