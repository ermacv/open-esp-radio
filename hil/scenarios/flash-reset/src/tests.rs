use super::*;

#[test]
fn a_missing_answer_names_its_step() {
    let unanswered = CallError::Unconfirmed { request_id: 7 };
    assert_eq!(
        missing(Step::Pulse, &unanswered),
        Some("stalled-after-the-reset")
    );
    assert_eq!(
        missing(Step::FlashAfter, &unanswered),
        Some("stalled-reading-the-flash")
    );
    assert_eq!(
        missing(Step::FlashAfter, &CallError::Rebooted { boot_id: 2 }),
        Some("restarted-reading-the-flash")
    );
}

#[test]
fn every_step_has_its_own_stall_verdict() {
    let steps = [
        Step::WordsBefore,
        Step::MmuBefore,
        Step::FlashBefore,
        Step::Pulse,
        Step::WordsAfter,
        Step::MmuAfter,
        Step::FlashAfter,
    ];
    let names = steps.map(Step::stalled);
    let unique = names.iter().collect::<std::collections::BTreeSet<_>>();
    assert_eq!(unique.len(), steps.len());
}

#[test]
fn the_valid_entries_are_found_by_their_bit_and_keep_their_page() {
    let entries = [0, VALID | 5, 3, VALID | PAGE, 0];
    assert_eq!(valid_entries(&entries), (vec![(1, 5), (3, PAGE)], 3));
}
