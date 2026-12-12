//! Spans found, counted, paired and compared on records made by hand.

use super::*;
use oer_tools_analysis_journal_run::planes::view;
use oer_tools_test_journal::{Access, Width};

const BLOCK: Region = Region::new("block", 0x6000_0000, 0x40);

fn access(direction: Direction, offset: usize, value: u32) -> Entry<Mark> {
    Entry::Access(Access {
        region: BLOCK,
        offset,
        width: Width::Word,
        direction,
        value,
    })
}

fn write(offset: usize, value: u32) -> Entry<Mark> {
    access(Direction::Write, offset, value)
}

fn read(offset: usize, value: u32) -> Entry<Mark> {
    access(Direction::Read, offset, value)
}

const BEGAN: Entry<Mark> = Entry::Mark(Mark::SpanBegan);
const ENDED: Entry<Mark> = Entry::Mark(Mark::SpanEnded);

fn spans(ours: &[Entry<Mark>], vendor: &[Entry<Mark>]) -> Spans {
    Spans::of((ours, &view(ours)), (vendor, &view(vendor)))
}

#[test]
fn a_span_runs_from_its_beginning_to_its_end_or_to_the_record_s_end() {
    let entries = [
        write(0, 1),
        BEGAN,
        write(4, 2),
        ENDED,
        write(0, 3),
        BEGAN,
        read(8, 0),
    ];
    assert_eq!(ranges(&entries), [1..4, 5..7]);
    // An end with no beginning before it marks nothing.
    assert_eq!(ranges(&[ENDED, write(0, 1)]), []);
}

#[test]
fn inside_a_span_the_accesses_and_the_time_are_counted_and_each_word_keeps_its_last_value() {
    let entries = [
        write(0, 9),
        BEGAN,
        write(4, 1),
        read(8, 0),
        Entry::Mark(Mark::Hold(5)),
        // A wait on the machine: a read and its repeats.
        read(12, 1),
        Entry::Mark(Mark::Samples(3)),
        write(4, 2),
        write(16, 7),
        ENDED,
        write(4, 5),
    ];
    let sides = sides(&entries, &view(&entries));
    assert_eq!(sides.len(), 1);
    let side = &sides[0];
    assert_eq!(
        side.counts,
        Counts {
            writes: 3,
            reads: 2,
            waits: 1,
            samples: 4,
            holds: 1,
        }
    );
    // The write before the span and the one after it are not its.
    assert_eq!(
        side.written,
        [
            Written {
                region: BLOCK,
                offset: 4,
                value: 2
            },
            Written {
                region: BLOCK,
                offset: 16,
                value: 7
            },
        ]
    );
}

#[test]
fn a_pair_whose_last_values_agree_is_the_same_whatever_its_order_and_count() {
    let ours = [BEGAN, write(4, 3), write(4, 2), write(8, 1), ENDED];
    let vendor = [BEGAN, write(8, 1), write(4, 2), read(8, 1), ENDED];
    let spans = spans(&ours, &vendor);
    assert!(spans.same());
    let Spans::Paired(pairs) = &spans else {
        panic!("one span a side pairs");
    };
    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs[0].words, 2);
    assert_eq!(pairs[0].ours.counts.writes, 3);
    assert_eq!(pairs[0].vendor.counts.reads, 1);
}

#[test]
fn a_word_of_another_value_or_written_by_one_side_alone_parts_the_pair() {
    let ours = [BEGAN, write(4, 2), write(12, 6), ENDED];
    let vendor = [BEGAN, write(4, 3), write(8, 1), ENDED];
    let spans = spans(&ours, &vendor);
    assert!(!spans.same());
    let Spans::Paired(pairs) = &spans else {
        panic!("one span a side pairs");
    };
    assert_eq!(pairs[0].words, 3);
    assert_eq!(
        pairs[0].parted,
        [
            Parted {
                region: BLOCK,
                offset: 4,
                ours: Some(2),
                vendor: Some(3)
            },
            Parted {
                region: BLOCK,
                offset: 8,
                ours: None,
                vendor: Some(1)
            },
            Parted {
                region: BLOCK,
                offset: 12,
                ours: Some(6),
                vendor: None
            },
        ]
    );
}

#[test]
fn spans_pair_in_their_order_and_unequal_counts_pair_nothing() {
    let ours = [BEGAN, write(4, 1), ENDED, BEGAN, write(4, 2), ENDED];
    let vendor = [BEGAN, write(4, 2), ENDED, BEGAN, write(4, 1), ENDED];
    let crossed = spans(&ours, &vendor);
    assert!(!crossed.same(), "the first pairs with the first");
    let unequal = spans(&ours, &vendor[..3]);
    assert_eq!(unequal, Spans::Unpaired { ours: 2, vendor: 1 });
    assert!(!unequal.same());
}

#[test]
fn the_view_outside_the_spans_leaves_out_what_they_cover_or_nothing_where_unpaired() {
    let ours = [write(0, 1), BEGAN, write(4, 2), ENDED, write(0, 3)];
    let vendor = [
        write(0, 1),
        BEGAN,
        read(8, 0),
        write(4, 2),
        ENDED,
        write(0, 3),
    ];
    let (ours_view, vendor_view) = (view(&ours), view(&vendor));
    let spans = Spans::of((&ours, &ours_view), (&vendor, &vendor_view));
    let values = |view: Vec<Viewed>| -> Vec<u32> {
        view.iter()
            .filter_map(|viewed| match viewed.entry {
                Planed::Access(access) => Some(access.value),
                Planed::Time(_) => None,
            })
            .collect()
    };
    assert_eq!(values(spans.outside(&ours_view, |pair| &pair.ours)), [1, 3]);
    assert_eq!(
        values(spans.outside(&vendor_view, |pair| &pair.vendor)),
        [1, 3]
    );
    let unpaired = Spans::Unpaired { ours: 1, vendor: 0 };
    assert_eq!(unpaired.outside(&ours_view, |pair| &pair.ours), ours_view);
}
