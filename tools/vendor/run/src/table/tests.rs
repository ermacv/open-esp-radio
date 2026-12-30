use super::*;

fn judged(
    code: u8,
    access_blocks: usize,
    write_blocks: usize,
    state_parts: usize,
    time_partings: usize,
) -> Ran {
    Ran::Judged {
        code,
        counts: Counts {
            access_blocks,
            write_blocks,
            state_parts,
            time_partings,
        },
    }
}

fn row(name: &str, ran: Ran) -> Row {
    Row {
        name: name.to_owned(),
        ran,
    }
}

#[test]
fn the_rows_are_read_back_as_written() {
    let written = [
        row("registration", judged(1, 10, 0, 1, 101)),
        row("channel", judged(0, 0, 0, 0, 0)),
        row("close", Ran::Failed),
    ];
    let text = rows(&written);
    assert_eq!(
        text,
        "registration\t1\t10\t0\t1\t101\nchannel\t0\t0\t0\t0\t0\nclose\t2\t-\t-\t-\t-\n"
    );
    let Base::Rows(read) = Base::of(&text) else {
        panic!("the rows read");
    };
    assert_eq!(read.len(), 3);
    for one in &written {
        assert_eq!(read.get(&one.name), Some(&one.ran), "{}", one.name);
    }
}

#[test]
fn a_line_that_is_no_row_leaves_the_base_unread_and_says_which() {
    assert_eq!(
        Base::of("channel\t0\t0\t0\t0\t0\nchannel 0\n"),
        Base::Unreadable("line 2 is no row: \"channel 0\"".to_owned())
    );
    let table = markdown(
        &[row("channel", judged(0, 0, 0, 0, 0))],
        Some(&Base::of("x\t1\n")),
    );
    assert!(
        table.contains("| channel | 0 | 0 | 0 | 0 | 0 | base unread |\n"),
        "{table}"
    );
    assert!(
        table.contains("could not be read: line 1 is no row"),
        "{table}"
    );
}

#[test]
fn each_row_is_marked_by_what_changed_since_the_base() {
    let base = Base::of(
        "registration\t1\t10\t0\t1\t101\nchannel\t0\t0\t0\t0\t0\nclose\t1\t1\t1\t0\t7\nold\t0\t0\t0\t0\t0\n",
    );
    let table = markdown(
        &[
            row("registration", judged(1, 9, 0, 2, 101)),
            row("channel", judged(0, 0, 0, 0, 0)),
            row("close", Ran::Failed),
            row("fresh", judged(0, 0, 0, 0, 0)),
        ],
        Some(&base),
    );
    assert_eq!(
        table,
        "| comparison | exit | access blocks | write blocks | state parts | time partings | since the base |\n\
         |---|---:|---:|---:|---:|---:|---|\n\
         | registration | 1 | 9 | 0 | 2 | 101 | **access blocks 10 → 9, state parts 1 → 2** |\n\
         | channel | 0 | 0 | 0 | 0 | 0 |  |\n\
         | close | 2 | - | - | - | - | **exit 1 → 2, access blocks 1 → -, write blocks 1 → -, state parts 0 → -, time partings 7 → -** |\n\
         | fresh | 0 | 0 | 0 | 0 | 0 | new |\n\
         | old | | | | | | **gone** |\n"
    );
}

#[test]
fn without_a_base_nothing_is_marked() {
    let table = markdown(&[row("channel", judged(0, 0, 0, 0, 0))], None);
    assert!(
        table.ends_with("| channel | 0 | 0 | 0 | 0 | 0 | no base |\n"),
        "{table}"
    );
}

#[test]
fn a_pair_s_row_is_read_back_and_shown_in_the_pairs_table() {
    let pair = Row {
        name: format!("{PAIR}tsens-temp-read"),
        ran: Ran::Paired {
            code: 0,
            cases: 12,
            parted: 0,
            differences: 2,
        },
    };
    let written = [row("registration", judged(1, 8, 1, 1, 0)), pair.clone()];
    let text = rows(&written);
    assert!(
        text.ends_with("pair:tsens-temp-read\t0\t12\t0\t2\n"),
        "{text}"
    );
    let base = Base::of(&text.replace(
        "pair:tsens-temp-read\t0\t12\t0\t2",
        "pair:tsens-temp-read\t0\t12\t0\t1",
    ));
    let table = markdown(&written, Some(&base));
    assert!(
        table.contains(
            "\n| pair | exit | cases | parted | stated differences | since the base |\n\
             |---|---:|---:|---:|---:|---|\n\
             | tsens-temp-read | 0 | 12 | 0 | 2 | **stated differences 1 → 2** |\n"
        ),
        "{table}"
    );
    assert!(
        table.starts_with("| comparison |") && !table.contains("| pair:tsens"),
        "{table}"
    );
    // Without a pair, no pairs' table.
    assert!(!markdown(&[row("channel", judged(0, 0, 0, 0, 0))], None).contains("| pair |"));
}

/// A pair that does not begin from zeros and ones is told with its reason; without one there is no table.
#[test]
fn a_start_of_a_pair_s_own_is_told_with_its_reason() {
    assert_eq!(own_starts(core::iter::empty()), "");
    let told = own_starts([("mac-interrupt", "the causes would stand")].into_iter());
    assert!(
        told.ends_with("| mac-interrupt | the causes would stand |\n"),
        "{told}"
    );
}
