use super::*;
use crate::pairs;
use oer_analysis_journal_run::planes::{self, Mark};
use oer_portable_machine_model::{Access, Asked, Direction, Entry, RunDuration, Width};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_testing_models::regions;

const FUNCTION: Address<Image> = Address::new(0x40);
const OTHER: Address<Image> = Address::new(0x80);

fn write(value: u32) -> Entry<Mark> {
    Entry::Access(Access {
        region: regions::lp_tsens::REGION,
        offset: Offset::new(0),
        width: Width::Word,
        direction: Direction::Write,
        value,
    })
}

const fn hold(micros: u64) -> Entry<Mark> {
    Entry::Asked(Asked::Hold(RunDuration::from_micros(micros)))
}

/// A call of `function` that makes `entries`.
fn call(function: Address<Image>, entries: &[Entry<Mark>]) -> Vec<Entry<Mark>> {
    let mut call = vec![Entry::Mark(Mark::PairedBegan(function))];
    call.extend_from_slice(entries);
    call.push(Entry::Mark(Mark::PairedEnded(function)));
    call
}

/// What a pair of these tests expects: every write of 9 dropped, every other
/// step the vendor's.
fn without_nine(vendor: &[Step]) -> Vec<Step> {
    vendor
        .iter()
        .filter(|step| !matches!(step, Step::Access(access) if access.value == 9))
        .copied()
        .collect()
}

const PAIRS: [(Address<Image>, pairs::Standing); 2] = [
    (
        FUNCTION,
        pairs::Standing {
            name: "without-nine",
            expected: without_nine,
        },
    ),
    (
        OTHER,
        pairs::Standing {
            name: "other",
            expected: without_nine,
        },
    ),
];

fn standing(ours: &[Entry<Mark>], vendor: &[Entry<Mark>]) -> Standing {
    Standing::of(
        (&planes::view(ours), &Bus::of(ours)),
        (&planes::view(vendor), &Bus::of(vendor)),
        &[],
        &pairs::extents(vendor, &PAIRS),
    )
}

/// The values of the writes `view` holds.
fn left(view: &[Viewed]) -> Vec<u32> {
    view.iter()
        .filter_map(|viewed| match viewed.entry {
            Planed::Access(access) => Some(access.value),
            Planed::Time(_) => None,
        })
        .collect()
}

#[test]
fn a_call_where_ours_is_the_expectation_leaves_both_views() {
    let vendor = [
        vec![write(1)],
        call(FUNCTION, &[write(2), write(9), hold(5), write(3)]),
        vec![write(4)],
    ]
    .concat();
    let ours = [write(1), write(2), hold(5), write(3), write(4)];
    let standing = standing(&ours, &vendor);
    assert_eq!(standing.departures(), 0, "{:?}", standing.stood);
    assert_eq!(standing.stood.len(), 1);
    assert_eq!(left(&standing.ours), [1, 4]);
    assert_eq!(left(&standing.vendor), [1, 4]);
    // The time asked inside left with it.
    assert_eq!(standing.ours.len(), 2);
}

/// What the pair does not state is not let through, wherever in the call it
/// lies: another value, an access of ours alone, another hold.
#[test]
fn what_the_pair_does_not_state_departs_and_stays_in_the_views() {
    let vendor = [
        vec![write(1)],
        call(FUNCTION, &[write(2), write(9), hold(5), write(3)]),
        vec![write(4)],
    ]
    .concat();
    let value = [write(1), write(7), hold(5), write(3), write(4)];
    let more = [write(1), write(2), hold(5), write(3), write(8), write(4)];
    let time = [write(1), write(2), hold(6), write(3), write(4)];
    let vendor_s = [write(1), write(2), write(9), hold(5), write(3), write(4)];
    for (ours, at) in [
        (&value[..], 0),
        (&more[..], 3),
        (&time[..], 1),
        // Ours is the vendor's and not what the pair states of it.
        (&vendor_s[..], 1),
    ] {
        let standing = standing(ours, &vendor);
        assert_eq!(standing.departures(), 1, "{ours:?}");
        let departs = standing.stood.first().and_then(|stood| stood.departs);
        assert_eq!(departs.map(|departs| departs.at), Some(at), "{ours:?}");
        assert_eq!(standing.ours, planes::view(ours));
        assert_eq!(standing.vendor, planes::view(&vendor));
    }
}

#[test]
fn two_calls_in_a_row_that_both_depart_are_compared_together() {
    let vendor = [
        vec![write(1)],
        call(FUNCTION, &[write(2), write(9)]),
        call(OTHER, &[write(9), write(3)]),
        vec![write(4)],
    ]
    .concat();
    let standing = standing(&[write(1), write(2), write(3), write(4)], &vendor);
    assert_eq!(standing.departures(), 0, "{:?}", standing.stood);
    let names: Vec<Vec<&str>> = standing
        .stood
        .iter()
        .map(|stood| stood.calls.iter().map(|call| call.pair.name).collect())
        .collect();
    assert_eq!(names, [["without-nine", "other"]]);
    assert_eq!(left(&standing.vendor), [1, 4]);
}

#[test]
fn a_parting_outside_the_calls_is_the_planes() {
    let vendor = [
        vec![write(1), write(2)],
        call(FUNCTION, &[write(3), write(9), write(5)]),
        vec![write(6), write(7)],
    ]
    .concat();
    let ours = [
        write(1),
        write(8),
        write(2),
        write(3),
        write(5),
        write(6),
        write(4),
    ];
    let standing = standing(&ours, &vendor);
    // One block runs from the first parting to the last, the call within it.
    assert_eq!(standing.departures(), 1);
    assert_eq!(left(&standing.ours), [1, 8, 2, 3, 5, 6, 4]);
    // A record with a call the sides agree on around it keeps the rest.
    let before = [write(1), write(3), write(5), write(6), write(7)];
    let vendor = [
        vec![write(1)],
        call(FUNCTION, &[write(3), write(5)]),
        vec![write(6), write(8)],
    ]
    .concat();
    let around = super::tests::standing(&before, &vendor);
    assert_eq!(around.departures(), 0);
    assert_eq!(left(&around.ours), [1, 6, 7]);
    assert_eq!(left(&around.vendor), [1, 6, 8]);
}
