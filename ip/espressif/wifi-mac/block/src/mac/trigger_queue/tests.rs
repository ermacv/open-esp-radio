//! A queue's chain as the answer to a Trigger.

use oer_portable_values_bounded::{Index, bits::U32};

use super::{
    MacHeMpduLength, MacHeTbProgram, MacHeTbProgramError, MacHeTbQueue, MacHeTbTidLimit, NextLink,
    lies_in_the_table, links_of,
};
use crate::mac::tests::{Registers, same};
use crate::mac::{MacHeTid, MacTxQueueIndex};
use crate::registers::{he_scratch, queue_control};

const LIMITS: [MacHeTbTidLimit; 4] = [
    MacHeTbTidLimit::One,
    MacHeTbTidLimit::Two,
    MacHeTbTidLimit::Three,
    MacHeTbTidLimit::Four,
];

fn length(octets: U32<14>) -> MacHeMpduLength {
    MacHeMpduLength::new(octets).expect("not zero")
}

fn program<'l>(
    limit: MacHeTbTidLimit,
    queue: MacHeTbQueue,
    tid: MacHeTid,
    lengths: &'l [MacHeMpduLength],
) -> Result<MacHeTbProgram<'l>, MacHeTbProgramError> {
    let [first, further @ ..] = lengths else {
        panic!("a chain has a frame");
    };
    MacHeTbProgram::new(
        limit,
        queue,
        tid,
        (*first, further),
        U32::constant::<0xa_bcde>(),
    )
}

#[test]
fn a_limit_takes_its_traffic_identifiers_alone() {
    let one = [length(U32::constant::<1>())];
    for (limit, bitmap) in LIMITS.into_iter().zip([0x01_u8, 0x81, 0xa1, 0xa3]) {
        for tid in MacHeTid::every() {
            let taken = program(limit, MacHeTbQueue::Zero, tid, &one).is_ok();
            assert_eq!(taken, bitmap >> tid.get() & 1 == 1, "{limit:?} {tid:?}");
        }
    }
    assert_eq!(MacHeTbTidLimit::default(), MacHeTbTidLimit::Three);
}

/// The queues' parts lie side by side and hold as many entries as the vendor's
/// tables say, one more frame being too many.
#[test]
fn a_queue_s_part_of_the_table_is_the_vendor_s_and_no_other_s() {
    let lengths = [length(U32::constant::<1>()); 65];
    let several = [(32, 32), (64, 32), (0, 32), (96, 24)];
    for (limit, parts) in LIMITS.into_iter().zip([
        [(64, 18), (82, 18), (0, 64), (100, 18)],
        several,
        several,
        several,
    ]) {
        let mut taken = [false; he_scratch::COUNT];
        for (queue, (first, entries)) in MacHeTbQueue::ALL.into_iter().zip(parts) {
            assert_eq!(
                links_of(limit, queue),
                (Index::new(first).unwrap(), entries)
            );
            let tid = Index::constant::<0>();
            let whole = program(limit, queue, tid, &lengths[..entries]).expect("it fits");
            let mut expected = first;
            for (link, next, _) in whole.entries() {
                assert_eq!(link.get(), expected);
                assert!(!core::mem::replace(&mut taken[link.get()], true));
                expected += 1;
                let end = expected == first + entries;
                match next {
                    NextLink::Link(next) => assert_eq!((next.get(), end), (expected, false)),
                    NextLink::End => assert!(end),
                }
            }
            assert_eq!(expected, first + entries);
            assert_eq!(
                program(limit, queue, tid, &lengths[..entries + 1]),
                Err(MacHeTbProgramError::MoreFramesThanLinks)
            );
        }
    }
}

#[test]
fn a_part_that_ends_with_the_table_lies_in_it_and_one_entry_more_does_not() {
    assert!(lies_in_the_table((Index::constant::<96>(), 24)));
    assert!(!lies_in_the_table((Index::constant::<96>(), 25)));
}

#[test]
fn a_length_is_never_zero() {
    assert_eq!(MacHeMpduLength::new(U32::ZERO), None);
}

/// An entry of the table, stored whole.
fn entry(mac: &mut Registers<'_>, at: usize, octets: U32<14>, next: U32<7>) {
    mac.words.store_he_scratch(
        Index::new(at).expect("an entry"),
        he_scratch::Whole {
            mpdu_length: octets,
            next_link: next,
            bits_21_31_opaque: U32::ZERO,
        },
    );
}

/// The four queues with their elements: the control words lie in reverse and
/// the tails too, the timers and the buffer status in the queue's own number.
#[test]
fn a_chain_is_linked_about_its_queue_s_word_and_made_valid_last() {
    let octets = [
        U32::constant::<100>(),
        U32::constant::<200>(),
        U32::constant::<300>(),
    ];
    let lengths = octets.map(length);
    for (queue, control, bank, timer, first) in [
        (MacHeTbQueue::Zero, 7, 7, 0, 32),
        (MacHeTbQueue::One, 6, 6, 1, 64),
        (MacHeTbQueue::Two, 5, 5, 2, 0),
        (MacHeTbQueue::Three, 4, 4, 3, 96),
    ] {
        let link = |at: usize| U32::from(Index::<{ he_scratch::COUNT }>::new(at).unwrap());
        same(
            |mac| {
                mac.prepare_he_trigger_based_queue(
                    program(
                        MacHeTbTidLimit::Three,
                        queue,
                        Index::constant::<5>(),
                        &lengths,
                    )
                    .expect("an answer"),
                );
            },
            |mac| {
                let control = Index::new(control).unwrap();
                let kept = mac
                    .words
                    .read_queue_control(control)
                    .qos_null_to_translated_bss();
                mac.words.modify_timer(Index::new(timer).unwrap(), |w| {
                    w.set_enable();
                });
                entry(mac, first, octets[0], link(first + 1));
                mac.words.store_queue_control(
                    control,
                    queue_control::Whole {
                        low_cleared_by_tb_setup: U32::ZERO,
                        qos_null_to_translated_bss: U32::<1>::field::<0>(kept.into()),
                        trigger_based_enable: U32::constant::<1>(),
                        mu_edca_timer_select: U32::from(Index::<4>::new(timer).unwrap()),
                        mpdu_length_link_address: link(first),
                        tid: U32::constant::<5>(),
                        minimum_tx_power: U32::ZERO,
                        high_cleared_by_tb_setup: U32::ZERO,
                    },
                );
                entry(mac, first + 1, octets[1], link(first + 2));
                // The last one: the queue's tail before its entry.
                mac.words
                    .modify_he_mpdu_length_tail(Index::new(bank).unwrap(), |w| {
                        w.set_link_index(link(first + 2));
                    });
                entry(mac, first + 2, octets[2], he_scratch::NextLink::End.into());
                mac.words
                    .modify_software_bsr(Index::new(timer).unwrap(), |w| {
                        w.set_value(U32::constant::<0xa_bcde>());
                    });
                mac.words.modify_he_buffer_status_control(|w| {
                    match timer {
                        0 => w.set_valid_0(),
                        1 => w.set_valid_1(),
                        2 => w.set_valid_2(),
                        _ => w.set_valid_3(),
                    };
                });
            },
        );
    }
}

/// One frame is the first and the last: its tail, its entry, then the queue's
/// word.
#[test]
fn a_chain_of_one_frame_ends_with_its_first_entry() {
    let lengths = [length(U32::constant::<0x3fff>())];
    let link = U32::from(Index::<{ he_scratch::COUNT }>::constant::<0>());
    let (control, timer) = (Index::constant::<5>(), Index::constant::<2>());
    same(
        |mac| {
            mac.prepare_he_trigger_based_queue(
                program(
                    MacHeTbTidLimit::One,
                    MacHeTbQueue::Two,
                    Index::constant::<0>(),
                    &lengths,
                )
                .expect("an answer"),
            );
        },
        |mac| {
            let kept = mac
                .words
                .read_queue_control(control)
                .qos_null_to_translated_bss();
            mac.words.modify_timer(timer, |w| {
                w.set_enable();
            });
            mac.words
                .modify_he_mpdu_length_tail(Index::constant::<5>(), |w| {
                    w.set_link_index(link);
                });
            entry(
                mac,
                0,
                U32::constant::<0x3fff>(),
                he_scratch::NextLink::End.into(),
            );
            mac.words.store_queue_control(
                control,
                queue_control::Whole {
                    low_cleared_by_tb_setup: U32::ZERO,
                    qos_null_to_translated_bss: U32::<1>::field::<0>(kept.into()),
                    trigger_based_enable: U32::constant::<1>(),
                    mu_edca_timer_select: U32::constant::<2>(),
                    mpdu_length_link_address: link,
                    tid: U32::ZERO,
                    minimum_tx_power: U32::ZERO,
                    high_cleared_by_tb_setup: U32::ZERO,
                },
            );
            mac.words.modify_software_bsr(Index::constant::<2>(), |w| {
                w.set_value(U32::constant::<0xa_bcde>());
            });
            mac.words.modify_he_buffer_status_control(|w| {
                w.set_valid_2();
            });
        },
    );
}

#[test]
fn a_queue_that_returned_is_no_answer() {
    for (queue, control) in MacTxQueueIndex::ALL.into_iter().zip([7, 6, 5, 4, 3]) {
        same(
            |mac| mac.clear_he_trigger_based_queue(queue),
            |mac| {
                mac.words
                    .modify_queue_control(Index::new(control).unwrap(), |w| {
                        w.clear_trigger_based_enable();
                    });
            },
        );
    }
}
