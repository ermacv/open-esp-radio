use super::*;
use oer_portable_machine_model::{Asked, EntryIndex, RunDuration, Width};

/// The region of `bytes` bytes from `base`, named `name`: a test's region
/// ends inside the 32-bit space.
const fn region(name: &'static str, base: u32, bytes: u32) -> Region {
    match Region::new(
        name,
        Address::new(base),
        oer_portable_values_address_space::Offset::new(bytes),
    ) {
        Some(region) => region,
        None => panic!("a test's region ends inside the 32-bit space"),
    }
}

/// A length the run's code asks for.
const fn us(micros: u64) -> RunDuration {
    RunDuration::from_micros(micros)
}

const STATUS: Region = region("status", 0x1000, 0x100);

fn read(offset: u32, value: u32) -> Entry<Mark> {
    Entry::Access(
        RawAccess {
            region: STATUS,
            offset: Offset::new(offset),
            width: Width::Word,
            direction: Direction::Read,
            value,
        }
        .recorded(),
    )
}

fn write(offset: u32, value: u32) -> Entry<Mark> {
    Entry::Access(
        RawAccess {
            direction: Direction::Write,
            ..match read(offset, value) {
                Entry::Access(access) => access.with_numbers(),
                _ => unreachable!(),
            }
        }
        .recorded(),
    )
}

/// The machine's count of `repeats` samples, of a wait that began with the last read.
const fn samples(repeats: u32) -> Mark {
    Mark::Samples {
        repeats,
        begins: Begins::AtTheLast,
    }
}

fn entries(view: &[Viewed]) -> Vec<Planed> {
    view.iter().map(|viewed| viewed.entry).collect()
}

fn accessed(entry: Entry<Mark>) -> Planed {
    match entry {
        Entry::Access(access) => Planed::Access(access.with_numbers()),
        _ => unreachable!(),
    }
}

const WORD: Word = Word {
    region: STATUS,
    offset: Offset::new(8),
};

#[test]
fn a_poll_keeps_its_first_read_and_counts_the_rest_as_its_wait_s_samples() {
    let record = [
        write(4, 1),
        Entry::Asked(Asked::Poll(us(20))),
        read(8, 0x8000_0000),
        read(8, 0x8000_0000),
        read(8, 0),
        Entry::Mark(Mark::Polled {
            reads: 3,
            ready: true,
        }),
        write(4, 0),
    ];
    let view = view(&record);
    assert_eq!(
        entries(&view),
        [
            accessed(write(4, 1)),
            accessed(read(8, 0x8000_0000)),
            Planed::Time(Time::Wait {
                word: WORD,
                bound: Some(us(20)),
                pace: None,
                ended: Ended::Ready
            }),
            accessed(write(4, 0)),
        ]
    );
    // The wait stands at its first read, with every read of the poll.
    assert_eq!((view[2].at, view[2].samples), (EntryIndex::new(2), 3));
    assert_eq!(view[3].at, EntryIndex::new(6));
}

#[test]
fn a_poll_that_runs_out_ends_so_and_another_word_read_in_it_stays_an_access() {
    let record = [
        Entry::Asked(Asked::Poll(us(20))),
        read(8, 1),
        read(12, 7),
        read(8, 1),
        Entry::Mark(Mark::Polled {
            reads: 2,
            ready: false,
        }),
    ];
    assert_eq!(
        entries(&view(&record)),
        [
            accessed(read(8, 1)),
            Planed::Time(Time::Wait {
                word: WORD,
                bound: Some(us(20)),
                pace: None,
                ended: Ended::RanOut
            }),
            accessed(read(12, 7)),
        ]
    );
}

#[test]
fn a_settle_no_poll_ends_is_a_hold_and_so_is_a_taken_call() {
    let record = [
        Entry::Asked(Asked::Hold(us(1))),
        write(0, 1),
        Entry::Asked(Asked::Hold(us(2))),
        Entry::Asked(Asked::Hold(us(2))),
        Entry::Asked(Asked::Wait(us(50))),
    ];
    assert_eq!(
        entries(&view(&record)),
        [
            Planed::Time(Time::Hold(us(1))),
            accessed(write(0, 1)),
            Planed::Time(Time::Hold(us(2))),
            Planed::Time(Time::Hold(us(2))),
            Planed::Time(Time::Timer(us(50))),
        ]
    );
}

#[test]
fn the_machine_s_repeats_of_a_read_are_the_samples_of_a_wait_without_a_bound() {
    let record = [
        write(4, 1),
        read(8, 0x8000_0000),
        // Two repeats, answered and counted, the last of them recorded.
        Entry::Mark(samples(2)),
        read(8, 0),
        read(8, 0),
    ];
    let view = view(&record);
    assert_eq!(
        entries(&view),
        [
            accessed(write(4, 1)),
            accessed(read(8, 0x8000_0000)),
            Planed::Time(Time::Wait {
                word: WORD,
                bound: None,
                pace: None,
                ended: Ended::Ready
            }),
            // A read after the loop, not a repeat: an access.
            accessed(read(8, 0)),
        ]
    );
    assert_eq!((view[2].at, view[2].samples), (EntryIndex::new(1), 3));
    assert_eq!(view[3].at, EntryIndex::new(4));
}

/// A loop whose first turn left a register otherwise than it found it has two reads ahead of its count.
#[test]
fn a_wait_begins_with_the_read_that_its_count_says() {
    let count = |begins| Entry::Mark(Mark::Samples { repeats: 2, begins });
    let record = |begins| [read(8, 1), read(8, 1), count(begins), read(8, 0)];
    let wait = Planed::Time(Time::Wait {
        word: WORD,
        bound: None,
        pace: None,
        ended: Ended::Ready,
    });
    let of_both = view(&record(Begins::AtTheOneBefore));
    assert_eq!(entries(&of_both), [accessed(read(8, 1)), wait]);
    assert_eq!(of_both[1].samples, 4);
    let of_the_last = view(&record(Begins::AtTheLast));
    assert_eq!(
        entries(&of_the_last),
        [accessed(read(8, 1)), accessed(read(8, 1)), wait]
    );
    assert_eq!(of_the_last[2].samples, 3);
}

/// A poll bounded by its samples is a wait as the machine's is, and what it holds between them its pace; one
/// whose record is another keeps each of its entries.
#[test]
fn reads_of_one_word_with_one_hold_between_are_a_wait() {
    let hold = |micros| Entry::Asked(Asked::Hold(us(micros)));
    let ended = |reads, ready| Entry::Mark(Mark::Polled { reads, ready });
    let wait = |ended| {
        Planed::Time(Time::Wait {
            word: WORD,
            bound: None,
            pace: Some(us(1)),
            ended,
        })
    };
    let ready = view(&[
        read(8, 1),
        hold(1),
        read(8, 1),
        hold(1),
        read(8, 0),
        ended(3, true),
        write(4, 1),
    ]);
    assert_eq!(
        entries(&ready),
        [
            accessed(read(8, 1)),
            wait(Ended::Ready),
            accessed(write(4, 1))
        ]
    );
    assert_eq!(ready[1].samples, 3);
    // The pace is compared, a wait's that has none too.
    let at_once = Planed::Time(Time::Wait {
        word: WORD,
        bound: None,
        pace: None,
        ended: Ended::Ready,
    });
    assert!(same_ask(&ready[1].entry, &wait(Ended::Ready)));
    assert!(!same_ask(&ready[1].entry, &at_once));
    // One that ran out, a hold behind its last sample too.
    let ran_out = [read(8, 1), hold(1), read(8, 1), hold(1), ended(2, false)];
    assert_eq!(
        entries(&view(&ran_out)),
        [accessed(read(8, 1)), wait(Ended::RanOut)]
    );
    let held = |micros| Planed::Time(Time::Hold(us(micros)));
    let kept: [(&[Entry<Mark>], &[Planed]); 5] = [
        // Ready at its first read: no wait.
        (&[read(8, 0), ended(1, true)], &[accessed(read(8, 0))]),
        // The end counts other reads than these.
        (
            &[read(8, 1), hold(1), read(8, 0), ended(3, true)],
            &[accessed(read(8, 1)), held(1), accessed(read(8, 0))],
        ),
        // Another word between.
        (
            &[read(8, 1), hold(1), read(4, 0), ended(2, true)],
            &[accessed(read(8, 1)), held(1), accessed(read(4, 0))],
        ),
        // Holds of two lengths.
        (
            &[
                read(8, 1),
                hold(1),
                read(8, 1),
                hold(2),
                read(8, 0),
                ended(3, true),
            ],
            &[
                accessed(read(8, 1)),
                held(1),
                accessed(read(8, 1)),
                held(2),
                accessed(read(8, 0)),
            ],
        ),
        // Nothing says that it was a poll.
        (
            &[read(8, 1), hold(1), read(8, 0)],
            &[accessed(read(8, 1)), held(1), accessed(read(8, 0))],
        ),
    ];
    for (record, planes) in kept {
        assert_eq!(entries(&view(record)), planes);
    }
}

#[test]
fn samples_that_follow_no_read_are_kept_as_themselves() {
    let record = [
        write(8, 1),
        Entry::Mark(samples(3)),
        Entry::Mark(samples(1)),
    ];
    assert_eq!(
        entries(&view(&record)),
        [
            accessed(write(8, 1)),
            Planed::Time(Time::Unplaced(samples(3))),
            Planed::Time(Time::Unplaced(samples(1))),
        ]
    );
}

/// A clock read in a row is shown at its place as itself: nobody told what it waited for, so it is
/// not taken for a hold of its length. It ends a poll whose end nothing told.
#[test]
fn a_clock_read_in_a_row_is_itself_and_no_hold() {
    let spun = Planed::Time(Time::Spun(us(4)));
    let record = [
        write(8, 1),
        Entry::Spun(us(4)),
        Entry::Asked(Asked::Poll(us(20))),
        Entry::Spun(us(4)),
    ];
    assert_eq!(
        entries(&view(&record)),
        [
            accessed(write(8, 1)),
            spun,
            Planed::Time(Time::Unended(us(20))),
            spun,
        ]
    );
    assert!(same_ask(&spun, &spun));
    assert!(!same_ask(&spun, &Planed::Time(Time::Hold(us(4)))));
}

#[test]
fn places_of_different_lengths_are_not_the_same() {
    let hold = |micros| time(0, Time::Hold(us(micros)));
    let shorter = Place {
        after: 0,
        first: vec![hold(1)],
        second: vec![hold(1), hold(2)],
    };
    assert!(!shorter.same());
    let longer = Place {
        after: 0,
        first: vec![hold(1), hold(2)],
        second: vec![hold(1)],
    };
    assert!(!longer.same());
    let empty = Place {
        after: 0,
        first: Vec::new(),
        second: vec![hold(1)],
    };
    assert!(!empty.same());
}

#[test]
fn a_read_no_repeat_follows_is_an_access_alone() {
    let record = [read(8, 0), read(8, 0)];
    assert_eq!(
        entries(&view(&record)),
        [accessed(read(8, 0)), accessed(read(8, 0))]
    );
}

#[test]
fn a_mark_no_rule_places_is_kept_as_itself() {
    let polled = Mark::Polled {
        reads: 2,
        ready: false,
    };
    let record = [
        Entry::Mark(samples(1)),
        write(0, 0),
        Entry::Mark(polled),
        Entry::Asked(Asked::Poll(us(20))),
        write(0, 1),
        Entry::Mark(polled),
    ];
    assert_eq!(
        entries(&view(&record)),
        [
            Planed::Time(Time::Unplaced(samples(1))),
            accessed(write(0, 0)),
            // The end of a poll that began with no settle asks nothing.
            accessed(write(0, 1)),
            Planed::Time(Time::Unended(us(20))),
            Planed::Time(Time::Unplaced(polled)),
        ]
    );
}

#[test]
fn the_access_plane_parts_at_its_first_difference_and_ignores_time() {
    let first = view(&[
        write(4, 1),
        Entry::Asked(Asked::Poll(us(20))),
        read(8, 0),
        Entry::Mark(Mark::Polled {
            reads: 1,
            ready: true,
        }),
        write(4, 2),
    ]);
    let second = view(&[
        write(4, 1),
        read(8, 0),
        Entry::Mark(samples(1)),
        write(4, 3),
    ]);
    let parting = first_parting(&first, &second).expect("the last writes differ");
    assert_eq!(parting.index, 2);
    assert_eq!(
        parting.first.map(|viewed| viewed.entry),
        Some(accessed(write(4, 2)))
    );
    assert_eq!(
        parting.second.map(|viewed| viewed.entry),
        Some(accessed(write(4, 3)))
    );
    assert_eq!(first_parting(&first, &first), None);
    // A side whose accesses end early parts where they ended.
    let shorter = first_parting(&first, &first[..1]).expect("more accesses");
    assert_eq!((shorter.index, shorter.second), (1, None));
    assert!(shorter.first.is_some());
}

#[test]
fn the_time_plane_is_compared_at_each_place_and_a_wait_one_side_lacks_shifts_nothing() {
    // The first: a bounded wait after the command, then a hold of 1 and 2 µs.
    let first = view(&[
        write(4, 1),
        Entry::Asked(Asked::Poll(us(20))),
        read(8, 1),
        read(8, 0),
        Entry::Mark(Mark::Polled {
            reads: 2,
            ready: true,
        }),
        Entry::Asked(Asked::Hold(us(1))),
        write(0, 1),
        Entry::Asked(Asked::Hold(us(2))),
    ]);
    // The second: its read found ready at once (no wait seen), and the
    // holds the other way round.
    let second = view(&[
        write(4, 1),
        read(8, 0),
        Entry::Asked(Asked::Hold(us(2))),
        write(0, 1),
        Entry::Asked(Asked::Hold(us(1))),
    ]);
    let places = time_places(&first, &second);
    let wait = Planed::Time(Time::Wait {
        word: WORD,
        bound: Some(us(20)),
        pace: None,
        ended: Ended::Ready,
    });
    let entries = |viewed: &[Viewed]| viewed.iter().map(|viewed| viewed.entry).collect::<Vec<_>>();
    assert_eq!(places.len(), 2);
    assert_eq!(places[0].after, 2);
    assert_eq!(
        entries(&places[0].first),
        [wait, Planed::Time(Time::Hold(us(1)))]
    );
    assert_eq!(
        entries(&places[0].second),
        [Planed::Time(Time::Hold(us(2)))]
    );
    assert!(!places[0].same());
    assert_eq!(places[1].after, 3);
    assert_eq!(entries(&places[1].first), [Planed::Time(Time::Hold(us(2)))]);
    assert_eq!(
        entries(&places[1].second),
        [Planed::Time(Time::Hold(us(1)))]
    );
    assert!(!places[1].same());
    // The same run on both sides is the same at every place, samples aside.
    assert!(time_places(&first, &first).iter().all(Place::same));
    let mut sampled = first.clone();
    sampled[2].samples = 9;
    assert!(time_places(&first, &sampled).iter().all(Place::same));
}

#[test]
fn a_word_ready_at_its_first_read_shows_no_wait_on_either_side() {
    let polled = |reads| Mark::Polled { reads, ready: true };
    // Ours: a poll's settle, its one read, ready.
    let ours = view(&[
        Entry::Asked(Asked::Poll(us(20))),
        read(8, 0),
        Entry::Mark(polled(1)),
    ]);
    // Ours without the settle's mark (no sample began it).
    let unmarked = view(&[read(8, 0), Entry::Mark(polled(1))]);
    // The machine's: the read no repeat follows.
    let machine = view(&[read(8, 0)]);
    for side in [&ours, &unmarked, &machine] {
        assert_eq!(entries(side), [accessed(read(8, 0))]);
    }
    assert!(time_places(&ours, &machine).iter().all(Place::same));
}

#[test]
fn a_wait_is_compared_by_its_word_and_end_and_its_bound_only_where_both_state_one() {
    let wait = |bound, ended| {
        Planed::Time(Time::Wait {
            word: WORD,
            bound,
            pace: None,
            ended,
        })
    };
    // The machine's wait states no bound: its word and end decide.
    assert!(same_ask(
        &wait(Some(us(20)), Ended::Ready),
        &wait(None, Ended::Ready)
    ));
    assert!(same_ask(
        &wait(None, Ended::Ready),
        &wait(Some(us(20)), Ended::Ready)
    ));
    assert!(!same_ask(
        &wait(Some(us(20)), Ended::RanOut),
        &wait(None, Ended::Ready)
    ));
    // Two bounds are compared.
    assert!(!same_ask(
        &wait(Some(us(20)), Ended::Ready),
        &wait(Some(us(10)), Ended::Ready)
    ));
    let other = Planed::Time(Time::Wait {
        word: Word {
            region: STATUS,
            offset: Offset::new(12),
        },
        bound: None,
        pace: None,
        ended: Ended::Ready,
    });
    assert!(!same_ask(&wait(None, Ended::Ready), &other));
    // A hold and a timer's wait of one length ask the same.
    assert!(same_ask(
        &Planed::Time(Time::Hold(us(100))),
        &Planed::Time(Time::Timer(us(100)))
    ));
    assert!(!same_ask(
        &Planed::Time(Time::Hold(us(100))),
        &Planed::Time(Time::Timer(us(10)))
    ));
    assert!(!same_ask(
        &Planed::Time(Time::Hold(us(1))),
        &wait(None, Ended::Ready)
    ));
}

#[test]
fn a_settle_before_a_poll_s_start_is_a_hold_and_the_poll_its_own() {
    let ready = Mark::Polled {
        reads: 1,
        ready: true,
    };
    // A hold of 10 µs, then a poll found ready at its first read.
    let record = [
        Entry::Asked(Asked::Hold(us(10))),
        read(8, 0),
        Entry::Mark(ready),
    ];
    assert_eq!(
        entries(&view(&record)),
        [Planed::Time(Time::Hold(us(10))), accessed(read(8, 0))]
    );
    // A poll's own bound follows its start: still a wait.
    let record = [
        Entry::Asked(Asked::Poll(us(20))),
        read(8, 1),
        read(8, 0),
        Entry::Mark(Mark::Polled {
            reads: 2,
            ready: true,
        }),
    ];
    assert_eq!(
        entries(&view(&record)),
        [
            accessed(read(8, 1)),
            Planed::Time(Time::Wait {
                word: WORD,
                bound: Some(us(20)),
                pace: None,
                ended: Ended::Ready,
            }),
        ]
    );
}

#[test]
fn a_call_s_mark_asks_nothing_of_time_and_is_no_access() {
    let record = [
        read(8, 0),
        Entry::Mark(Mark::Called(
            oer_portable_values_address_space::Address::new(0x4000_4000),
        )),
        Entry::Asked(Asked::Hold(us(2))),
    ];
    assert_eq!(
        entries(&view(&record)),
        [accessed(read(8, 0)), Planed::Time(Time::Hold(us(2)))]
    );
}

/// The machine's own fences leave no entry, so ours part no plane; a poll
/// with one in it is the same poll.
#[test]
fn a_fence_is_in_no_plane() {
    use oer_portable_machine_mmio::Fence;
    let polled = Entry::Mark(Mark::Polled {
        reads: 2,
        ready: true,
    });
    let bare = [
        write(4, 1),
        Entry::Asked(Asked::Poll(us(20))),
        read(8, 1),
        read(8, 0),
        polled,
        write(4, 0),
    ];
    let fenced = [
        write(4, 1),
        Entry::Fence(Fence::All),
        Entry::Asked(Asked::Poll(us(20))),
        read(8, 1),
        Entry::Fence(Fence::All),
        read(8, 0),
        polled,
        write(4, 0),
        Entry::Fence(Fence::All),
    ];
    assert_eq!(entries(&view(&fenced)), entries(&view(&bare)));
}
