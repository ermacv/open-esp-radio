use oer_hil_services_flash_reset::{Differs, LoadCycles};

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
        missing(Step::FlashAfter, &CallError::Rebooted { boot_id: Some(2) }),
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
        Step::ShutRecord,
        Step::Page,
    ];
    let names = steps.map(Step::stalled);
    let unique = names.iter().collect::<std::collections::BTreeSet<_>>();
    assert_eq!(unique.len(), steps.len());
}

#[test]
fn a_missing_answer_of_the_take_or_of_the_read_after_it_names_its_step() {
    let unanswered = CallError::Unconfirmed { request_id: 7 };
    let rebooted = CallError::Rebooted { boot_id: Some(2) };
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
    let two = |valid: &[(usize, u32)]| {
        let valid = valid
            .iter()
            .map(|(entry, page)| (Entry::new(*entry).unwrap(), Page::new(*page).unwrap()))
            .collect::<Vec<_>>();
        two_entries_of_one_page(&valid).map(|(before, after)| (before.get(), after.get()))
    };
    assert_eq!(
        two(&[(0, 1), (1, 2), (2, 3), (3, 4), (1023, 1)]),
        Some((1023, 0))
    );
    assert_eq!(two(&[(0, 1), (1, 2), (2, 2), (3, 1)]), Some((3, 0)));
    assert_eq!(two(&[(0, 1), (1, 2), (2, 3)]), None);
    assert_eq!(two(&[(4, 7)]), None);
    assert_eq!(two(&[]), None);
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
    let entries = [0, VALID | 5, 3, VALID | 0x7ff, 0];
    assert_eq!(
        valid_entries(&entries),
        (
            vec![
                (Entry::constant::<1>(), Page::constant::<5>()),
                (Entry::constant::<3>(), Page::constant::<0x7ff>()),
            ],
            3
        )
    );
}

/// The reads of a board whose loads reach the flash with the bus shut and
/// whose request came back.
fn reached() -> (ShutRecord, ShutPages) {
    let words = |from: u32| (from..from + 64).collect::<Vec<_>>();
    (
        ShutRecord {
            run: 7,
            step: ShutStep::Ended,
            while_loading: Some(Bus::Shut),
            after_opening: Some(Bus::Open),
            equal: [u32::MAX; 2],
            differs: None,
            cycles: LoadCycles {
                open: 1,
                kept: 1,
                shut: 1,
                reopened: 1,
            },
        },
        ShutPages {
            first: words(0x100),
            second: words(0x200),
            open: words(0x100),
            kept: words(0x100),
            shut: words(0x200),
            reopened: words(0x200),
        },
    )
}

/// The loads' verdict once `change` altered the record and its words.
fn loads_of(
    change: impl FnOnce(&mut ShutRecord, &mut ShutPages),
) -> Result<&'static str, &'static str> {
    let (mut record, mut pages) = reached();
    change(&mut record, &mut pages);
    loads_verdict(&record, &pages)
}

/// The opening's verdict of `ending` once `change` altered them.
fn opening_of(
    ending: Ending,
    change: impl FnOnce(&mut ShutRecord, &mut ShutPages),
) -> Result<&'static str, &'static str> {
    let (mut record, mut pages) = reached();
    change(&mut record, &mut pages);
    opening_verdict(ending, &record, &pages)
}

#[test]
fn loads_with_the_bus_shut_pass_only_with_every_word_of_the_command_port() {
    assert_eq!(loads_of(|_, _| {}), Ok("equal"));
    assert_eq!(
        loads_of(|_, pages| pages.shut[63] ^= 1),
        Err("another-word-with-the-bus-shut")
    );
    assert_eq!(
        loads_of(|_, pages| pages.shut.fill(0)),
        Err("another-word-with-the-bus-shut")
    );
    assert_eq!(
        loads_of(|_, pages| pages.shut = pages.first.clone()),
        Err("answered-from-the-cache")
    );
    // One line kept of the first page is another word, not a pass.
    assert_eq!(
        loads_of(|_, pages| pages.shut[16..32].copy_from_slice(&pages.first[16..32])),
        Err("another-word-with-the-bus-shut")
    );
}

#[test]
fn loads_are_judged_by_the_record_whatever_the_opening_did() {
    // The return faulted: the loads after it never ran.
    assert_eq!(
        loads_of(|record, pages| {
            record.step = ShutStep::Compared;
            record.after_opening = None;
            pages.reopened.fill(0);
        }),
        Ok("equal")
    );
    // The words are there, and the comparison did not end.
    assert_eq!(
        loads_of(|record, _| record.step = ShutStep::Loaded),
        Err("loads-not-ended")
    );
    assert_eq!(
        loads_of(|record, _| record.step = ShutStep::Refused),
        Err("suspension-refused")
    );
}

#[test]
fn loads_over_a_bus_not_read_back_shut_are_no_pass() {
    for bus in [Some(Bus::Open), None] {
        assert_eq!(
            loads_of(|record, _| record.while_loading = bus),
            Err("bus-not-shut")
        );
    }
}

#[test]
fn the_device_s_own_comparison_has_to_agree() {
    assert_eq!(
        loads_of(|record, _| record.equal[1] = u32::MAX >> 1),
        Err("record-disagrees-with-its-words")
    );
    assert_eq!(
        loads_of(|record, _| record.differs = Some(Differs {
            word: 3,
            loaded: 0,
            wanted: 1
        })),
        Err("record-disagrees-with-its-words")
    );
}

#[test]
fn loads_whose_controls_do_not_hold_are_no_pass() {
    assert_eq!(
        loads_of(|_, pages| {
            pages.second.fill(0);
            pages.shut.fill(0);
        }),
        Err("no-reference")
    );
    // One erased line of the reference.
    assert_eq!(
        loads_of(|_, pages| {
            for words in [&mut pages.second, &mut pages.shut] {
                words[48..].fill(u32::MAX);
            }
        }),
        Err("no-reference")
    );
    assert_eq!(
        loads_of(|_, pages| {
            for words in [&mut pages.first, &mut pages.open, &mut pages.kept] {
                words[..16].copy_from_slice(&(0x200..0x210).collect::<Vec<_>>());
            }
        }),
        Err("pages-alike")
    );
    assert_eq!(
        loads_of(|_, pages| pages.open[0] = 0),
        Err("open-loads-read-another-word")
    );
    assert_eq!(
        loads_of(|_, pages| pages.kept = pages.second.clone()),
        Err("kept-lines-not-shown")
    );
    assert_eq!(
        loads_of(|_, pages| {
            for words in [
                &mut pages.first,
                &mut pages.second,
                &mut pages.open,
                &mut pages.kept,
                &mut pages.shut,
            ] {
                words.clear();
            }
        }),
        Err("no-reference")
    );
}

#[test]
fn an_opening_passes_only_if_the_request_came_back_and_loads_read_on() {
    let done = Ending::Answered(ShutRead::Done);
    assert_eq!(opening_of(done, |_, _| {}), Ok("returned"));
    // What the loads read with the bus shut is not the opening's matter.
    assert_eq!(
        opening_of(done, |_, pages| pages.shut.fill(0)),
        Ok("returned")
    );
    assert_eq!(
        opening_of(done, |record, _| record.after_opening = Some(Bus::Shut)),
        Err("returned-with-the-bus-reading-shut")
    );
    assert_eq!(
        opening_of(done, |_, pages| pages.reopened[5] = 0),
        Err("returned-and-read-another-word")
    );
    assert_eq!(
        opening_of(Ending::Answered(ShutRead::NoFreeEntry), |_, _| {}),
        Err("not-asked")
    );
}

#[test]
fn a_request_that_did_not_come_back_names_where_the_record_ends() {
    for (ending, step, verdict) in [
        (
            Ending::Restarted,
            ShutStep::Suspended,
            "ended-before-the-opening",
        ),
        (
            Ending::Stalled,
            ShutStep::Loaded,
            "ended-before-the-opening",
        ),
        (
            Ending::Restarted,
            ShutStep::Compared,
            "faulted-at-the-return",
        ),
        (Ending::Stalled, ShutStep::Compared, "stalled-at-the-return"),
        (
            Ending::Restarted,
            ShutStep::Returned,
            "ended-after-the-return",
        ),
    ] {
        assert_eq!(
            opening_of(ending, |record, _| record.step = step),
            Err(verdict)
        );
    }
}

#[test]
fn the_reads_of_a_session_have_numbers_and_places_of_their_own() {
    let boot = 0x1122_3344_ffff_ffff;
    assert_eq!(run_number(boot, 0), 0xffff_ffff);
    assert_ne!(run_number(boot, 0), run_number(boot, 1));
    let [(_, _, first), (_, _, second)] = SHUT_READS;
    assert!(first.get().abs_diff(second.get()) >= 256);
}
