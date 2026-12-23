use super::*;
use oer_portable_machine_model::{Asked, RunDuration, Width};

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

const BLOCK: Region = region("fe", 0x2010_0000, 0x100);
const CHILD: Address<Image> = Address::new(0x2f00_4000);
const OTHER: Address<Image> = Address::new(0x2f00_5000);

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

fn read(offset: u32) -> Entry<Mark> {
    access(Direction::Read, offset, 0)
}

fn ready() -> Entry<Mark> {
    Entry::Mark(Mark::Polled {
        reads: 1,
        ready: true,
    })
}

/// The vendor's record: a write before the parent's first call; its child
/// reads, writes, holds 1 µs and reads the polled word; its other child
/// writes after a hold of 2 µs and reads the word once more.
fn vendor() -> Vec<Entry<Mark>> {
    vec![
        write(0x0, 1),
        Entry::Mark(Mark::Called(CHILD)),
        read(0x4),
        write(0x4, 2),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(1))),
        read(0x8),
        write(0x8, 3),
        Entry::Mark(Mark::Called(OTHER)),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(2))),
        write(0xc, 4),
        read(0x8),
    ]
}

/// Ours, the same writes: its poll of the word bounded by a settle of 20
/// µs, its holds settles.
fn ours() -> Vec<Entry<Mark>> {
    vec![
        write(0x0, 1),
        read(0x4),
        write(0x4, 2),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(1))),
        Entry::Asked(Asked::Poll(RunDuration::from_micros(20))),
        read(0x8),
        ready(),
        write(0x8, 3),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(2))),
        write(0xc, 4),
        read(0x8),
    ]
}

#[test]
fn each_entry_is_the_procedure_of_the_write_after_it() {
    let Procedures::Split(split) = split(&ours(), &vendor()) else {
        panic!("the writes are the same");
    };
    assert_eq!(
        split.iter().map(|p| p.called).collect::<Vec<_>>(),
        [None, Some(CHILD), Some(OTHER)]
    );
    let [before, child, other] = &split[..] else {
        panic!("three procedures");
    };
    assert_eq!((before.ours.writes, before.vendor.writes), (1, 1));
    // The child: two writes, its reads, our one poll and its read of the
    // polled word, the hold of 1 µs on each side.
    assert_eq!((child.ours.writes, child.vendor.writes), (2, 2));
    assert_eq!((child.ours.reads, child.vendor.reads), (2, 2));
    assert_eq!((child.ours.polls, child.vendor.polls), (1, 0));
    assert_eq!(
        (child.ours.polled_word_reads, child.vendor.polled_word_reads),
        (1, 1)
    );
    assert_eq!(
        child.ours.holds,
        BTreeMap::from([(RunDuration::from_micros(1), 1)])
    );
    assert_eq!(child.vendor.holds, child.ours.holds);
    // The other: the hold of 2 µs before its write, and the read after the
    // last write, which is the last procedure's.
    assert_eq!(
        other.ours.holds,
        BTreeMap::from([(RunDuration::from_micros(2), 1)])
    );
    assert_eq!(other.vendor.holds, other.ours.holds);
    assert_eq!(
        (other.ours.polled_word_reads, other.vendor.polled_word_reads),
        (1, 1)
    );
    assert_eq!(
        (other.ours.held(), other.vendor.held()),
        (RunDuration::from_micros(2), RunDuration::from_micros(2))
    );
}

#[test]
fn writes_that_part_before_a_procedure_s_start_leave_ours_unsplit() {
    let mut ours = ours();
    ours[2] = write(0x4, 9);
    // Write 1 parts: it falls in the child's procedure, and each side
    // prints its writes 0 to 4 (AROUND after it; none before the first).
    let Procedures::WritesPart(parted) = split(&ours, &vendor()) else {
        panic!("the writes part before the last start");
    };
    assert_eq!((parted.at, parted.called), (1, Some(CHILD)));
    let values =
        |writes: &[(oer_portable_machine_model::EntryIndex, Access)]| -> Vec<(usize, u32)> {
            writes
                .iter()
                .map(|(entry, access)| (entry.get(), access.value))
                .collect()
        };
    assert_eq!(values(&parted.ours), [(0, 1), (2, 9), (7, 3), (9, 4)]);
    assert_eq!(values(&parted.vendor), [(0, 1), (3, 2), (6, 3), (9, 4)]);
    // Writes that part after the last start do not.
    let mut ours = self::ours();
    ours[10] = write(0xc, 9);
    assert!(matches!(split(&ours, &vendor()), Procedures::Split(_)));
}

#[test]
fn writes_inside_a_span_are_not_compared_and_carry_no_start() {
    // Each side's child runs a span of its own writes, different in number
    // and value; the writes outside it are the same, so the entry splits,
    // and the other child starts at the same compared write on both sides.
    let spanned = |inside: &[u32]| {
        let mut entries = vec![write(0x0, 1)];
        entries.push(Entry::Mark(Mark::SpanBegan));
        entries.extend(inside.iter().map(|&value| write(0x10, value)));
        entries.push(Entry::Mark(Mark::SpanEnded));
        entries
    };
    let mut vendor = vec![Entry::Mark(Mark::Called(CHILD))];
    vendor.extend(spanned(&[5, 6, 7]));
    vendor.extend([Entry::Mark(Mark::Called(OTHER)), write(0xc, 4)]);
    let mut ours = spanned(&[9]);
    ours.push(write(0xc, 4));
    let Procedures::Split(procedures) = split(&ours, &vendor) else {
        panic!("the writes outside the span are the same");
    };
    assert_eq!(
        procedures.iter().map(|p| p.called).collect::<Vec<_>>(),
        [None, Some(CHILD), Some(OTHER)]
    );
    // The span's writes are tallied in the procedure of the first compared
    // write after it: the other child's.
    assert_eq!(
        (procedures[1].ours.writes, procedures[1].vendor.writes),
        (1, 1)
    );
    assert_eq!(
        (procedures[2].ours.writes, procedures[2].vendor.writes),
        (2, 4)
    );
    // A write outside the span that differs still parts, at its index
    // among the compared writes.
    let mut ours = spanned(&[9]);
    ours[0] = write(0x0, 2);
    ours.push(write(0xc, 4));
    let Procedures::WritesPart(parted) = split(&ours, &vendor) else {
        panic!("the first write differs");
    };
    assert_eq!((parted.at, parted.called), (0, Some(CHILD)));
}

#[test]
fn a_write_after_a_span_s_end_is_compared_again() {
    // Each side ends its span; the write after it, before the last start,
    // differs: the split parts there, at its index among the compared
    // writes, the span's writes not counted.
    let side = |after: u32| {
        vec![
            Entry::Mark(Mark::Called(CHILD)),
            write(0x0, 1),
            Entry::Mark(Mark::SpanBegan),
            write(0x10, 5),
            write(0x10, 6),
            Entry::Mark(Mark::SpanEnded),
            write(0x4, after),
            Entry::Mark(Mark::Called(OTHER)),
            write(0xc, 4),
        ]
    };
    let vendor = side(2);
    let ours: Vec<_> = side(9)
        .into_iter()
        .filter(|entry| !matches!(entry, Entry::Mark(Mark::Called(_))))
        .collect();
    let Procedures::WritesPart(parted) = split(&ours, &vendor) else {
        panic!("the write after the span differs");
    };
    assert_eq!((parted.at, parted.called), (1, Some(CHILD)));
    // The same write the same on both sides: the entry splits.
    let ours: Vec<_> = side(2)
        .into_iter()
        .filter(|entry| !matches!(entry, Entry::Mark(Mark::Called(_))))
        .collect();
    assert!(matches!(split(&ours, &vendor), Procedures::Split(_)));
}
