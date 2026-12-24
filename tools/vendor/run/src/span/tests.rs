//! Spans found, counted, paired and compared on records made by hand.

use super::*;
use oer_analysis_journal_run::planes::view;
use oer_portable_machine_model::{Access, Asked, RunDuration, Width};

/// The region of `bytes` bytes from `base`, named `name`: a test's region
/// ends inside the 32-bit space.
const fn region(name: &'static str, base: u32, bytes: usize) -> Region {
    match Region::new(
        name,
        oer_portable_values_address_space::Address::new(base),
        bytes,
    ) {
        Some(region) => region,
        None => panic!("a test's region ends inside the 32-bit space"),
    }
}

const BLOCK: Region = region("block", 0x6000_0000, 0x40);

fn access(direction: Direction, offset: u32, value: u32) -> Entry<Mark> {
    Entry::Access(Access {
        region: BLOCK,
        offset: oer_portable_values_address_space::Offset::new(offset),
        width: Width::Word,
        direction,
        value,
    })
}

fn write(offset: u32, value: u32) -> Entry<Mark> {
    access(Direction::Write, offset, value)
}

fn read(offset: u32, value: u32) -> Entry<Mark> {
    access(Direction::Read, offset, value)
}

const BEGAN: Entry<Mark> = Entry::Mark(Mark::SpanBegan);
const ENDED: Entry<Mark> = Entry::Mark(Mark::SpanEnded);

/// Two records whose models' analog registers are the same at every edge.
fn spans(ours: &[Entry<Mark>], vendor: &[Entry<Mark>]) -> Spans {
    let quiet = |entries: &[Entry<Mark>]| vec![Analog::new(); edges_in(entries)];
    spans_with((ours, &quiet(ours)), (vendor, &quiet(vendor)))
}

fn spans_with(
    (ours, ours_edges): (&[Entry<Mark>], &[Analog]),
    (vendor, vendor_edges): (&[Entry<Mark>], &[Analog]),
) -> Spans {
    Spans::of(
        Record {
            entries: ours,
            view: &view(ours),
            edges: ours_edges,
        },
        Record {
            entries: vendor,
            view: &view(vendor),
            edges: vendor_edges,
        },
    )
}

/// Two analog registers.
fn registers() -> (Address, Address) {
    use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::analog_i2c::rfpll;
    (
        rfpll::charge_pump_calibration_enable::ADDRESS,
        rfpll::charge_pump_lock_status::ADDRESS,
    )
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
    assert_eq!(
        ranges(&entries),
        [
            Found {
                entries: 1..4,
                began: 0,
                ended: Some(1)
            },
            Found {
                entries: 5..7,
                began: 2,
                ended: None
            },
        ]
    );
    // An end with no beginning before it marks no span, and is an edge.
    assert_eq!(
        ranges(&[ENDED, write(0, 1), BEGAN, ENDED]),
        [Found {
            entries: 2..4,
            began: 1,
            ended: Some(2)
        }]
    );
}

#[test]
fn inside_a_span_the_accesses_and_the_time_are_counted_and_each_word_keeps_its_last_value() {
    let entries = [
        write(0, 9),
        BEGAN,
        write(4, 1),
        read(8, 0),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(5))),
        // A wait on the machine: a read and its repeats.
        read(12, 1),
        Entry::Mark(Mark::Samples(3)),
        write(4, 2),
        write(16, 7),
        ENDED,
        write(4, 5),
    ];
    let edges = [Analog::new(), Analog::new()];
    let sides = sides(Record {
        entries: &entries,
        view: &view(&entries),
        edges: &edges,
    });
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
                offset: oer_portable_values_address_space::Offset::new(4),
                value: 2
            },
            Written {
                region: BLOCK,
                offset: oer_portable_values_address_space::Offset::new(16),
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
                offset: oer_portable_values_address_space::Offset::new(4),
                ours: Some(2),
                vendor: Some(3)
            },
            Parted {
                region: BLOCK,
                offset: oer_portable_values_address_space::Offset::new(8),
                ours: None,
                vendor: Some(1)
            },
            Parted {
                region: BLOCK,
                offset: oer_portable_values_address_space::Offset::new(12),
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
    let spans = spans(&ours, &vendor);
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

#[test]
fn the_analog_registers_changed_between_the_edges_are_compared_by_their_bytes_at_the_end() {
    let (one, other) = registers();
    let records = [BEGAN, ENDED];
    // Both sides change `one` to the same byte and leave `other` as it was.
    let ours = [vec![(one, 1), (other, 7)], vec![(one, 2), (other, 7)]];
    let vendor = [vec![(one, 1), (other, 7)], vec![(one, 2), (other, 7)]];
    let same = spans_with((&records, &ours), (&records, &vendor));
    assert!(same.same());
    let Spans::Paired(pairs) = &same else {
        panic!("one span a side pairs");
    };
    assert_eq!(
        pairs[0].analog,
        AnalogEnd::Compared {
            changed: 1,
            parted: vec![]
        }
    );
    // The vendor's models write `one` inside the span and ours do not;
    // both change `other`, to different bytes.
    let ours = [vec![], vec![(other, 3)]];
    let vendor = [vec![], vec![(one, 4), (other, 5)]];
    let parted = spans_with((&records, &ours), (&records, &vendor));
    assert!(!parted.same());
    let Spans::Paired(pairs) = &parted else {
        panic!("one span a side pairs");
    };
    let AnalogEnd::Compared { changed, parted } = &pairs[0].analog else {
        panic!("both edges taken");
    };
    assert_eq!(*changed, 2);
    assert_eq!(parted.len(), 2);
    assert!(parted.contains(&AnalogParted {
        address: one,
        ours: None,
        vendor: Some(4)
    }));
    assert!(parted.contains(&AnalogParted {
        address: other,
        ours: Some(3),
        vendor: Some(5)
    }));
}

#[test]
fn a_span_without_both_edges_taken_is_not_the_same() {
    let records = [BEGAN, write(4, 1), ENDED];
    // The vendor's run took no state at its end.
    let spans_one = spans_with(
        (&records, &[Analog::new(), Analog::new()]),
        (&records, &[Analog::new()]),
    );
    assert!(!spans_one.same());
    let Spans::Paired(pairs) = &spans_one else {
        panic!("one span a side pairs");
    };
    assert_eq!(pairs[0].analog, AnalogEnd::Missing);
    // A span the record ends inside has no end to take.
    let unended = spans(&[BEGAN, write(4, 1)], &[BEGAN, write(4, 1)]);
    assert!(!unended.same());
}

#[test]
fn the_edges_of_a_record_are_its_span_marks() {
    assert_eq!(edges_in(&[BEGAN, write(0, 1), ENDED, read(4, 0), BEGAN]), 3);
    assert_eq!(edges_in(&[write(0, 1)]), 0);
}
