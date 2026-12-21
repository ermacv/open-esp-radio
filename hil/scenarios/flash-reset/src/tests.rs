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
        Step::RecordBefore,
        Step::MmuBefore,
        Step::FlashBefore,
        Step::Pulse,
        Step::WordsAfter,
        Step::RecordAfter,
        Step::MmuAfter,
        Step::FlashAfter,
        Step::Take,
        Step::FlashTaken,
    ];
    let names = steps.map(Step::stalled);
    let unique = names.iter().collect::<std::collections::BTreeSet<_>>();
    assert_eq!(unique.len(), steps.len());
}

#[test]
fn a_missing_answer_of_the_take_or_of_the_read_after_it_names_its_step() {
    let unanswered = CallError::Unconfirmed { request_id: 7 };
    let rebooted = CallError::Rebooted { boot_id: 2 };
    assert_eq!(
        missing(Step::Take, &unanswered),
        Some("stalled-in-the-take")
    );
    assert_eq!(
        missing(Step::Take, &rebooted),
        Some("restarted-in-the-take")
    );
    assert_eq!(
        missing(Step::FlashTaken, &unanswered),
        Some("stalled-reading-the-flash-after-the-take")
    );
    assert_eq!(
        missing(Step::FlashTaken, &rebooted),
        Some("restarted-reading-the-flash-after-the-take")
    );
}

#[test]
fn the_word_is_read_through_two_entries_of_one_page_the_later_first() {
    // The board's MMU as the reset run read it: entries 0 to 3 map pages
    // 1 to 4 and the last entry page 1 again.
    let valid = [(0, 1), (1, 2), (2, 3), (3, 4), (1023, 1)];
    assert_eq!(two_entries_of_one_page(&valid), Some((1023, 0)));
    assert_eq!(
        two_entries_of_one_page(&[(0, 1), (1, 2), (2, 2), (3, 1)]),
        Some((3, 0))
    );
    assert_eq!(two_entries_of_one_page(&[(0, 1), (1, 2), (2, 3)]), None);
    assert_eq!(two_entries_of_one_page(&[(4, 7)]), None);
    assert_eq!(two_entries_of_one_page(&[]), None);
}

#[test]
fn the_read_after_the_take_passes_only_with_the_word_read_before() {
    assert_eq!(read_verdict(0x4f00_04e9, 0x4f00_04e9), Ok("read"));
    let differs = read_verdict(0x4f00_04e9, 0xffff_ffff).unwrap_err();
    assert!(differs.contains("0xffffffff") && differs.contains("0x4f0004e9"));
    assert!(read_verdict(0, 1).is_err());
}

#[test]
fn a_read_out_of_the_window_is_no_word() {
    assert_eq!(
        word(
            Step::FlashTaken,
            FlashRead::Read {
                address: 0x4000_8000,
                value: 5
            }
        )
        .ok(),
        Some(5)
    );
    assert!(word(Step::FlashTaken, FlashRead::OutOfWindow).is_err());
}

#[test]
fn a_record_names_each_value_by_its_place_and_drops_what_is_past_the_list() {
    let names = [
        WordName {
            reader: "read_spi_mem_ctrl",
            index: None,
        },
        WordName {
            reader: "read_w",
            index: Some(3),
        },
    ];
    assert_eq!(
        named(&names, &[0x10, 0x20, 0x30]),
        serde_json::json!({"SPI_MEM_CTRL": "0x00000010", "W[3]": "0x00000020"})
    );
}

#[test]
fn the_valid_entries_are_found_by_their_bit_and_keep_their_page() {
    let entries = [0, VALID | 5, 3, VALID | PAGE, 0];
    assert_eq!(valid_entries(&entries), (vec![(1, 5), (3, PAGE)], 3));
}
