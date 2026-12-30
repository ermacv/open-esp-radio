use super::*;
use crate::pairs;
use oer_analysis_journal_run::planes::{self, Mark};
use oer_portable_machine_model::{Asked, Direction, Entry, RawAccess, RunDuration, Width};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_testing_models::regions;

const FUNCTION: Address<Image> = Address::new(0x40);
const OTHER: Address<Image> = Address::new(0x80);

fn write(value: u32) -> Entry<Mark> {
    Entry::Access(
        RawAccess {
            region: regions::lp_tsens::REGION,
            offset: Offset::new(0),
            width: Width::Word,
            direction: Direction::Write,
            value,
        }
        .recorded(),
    )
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
            expected: pairs::InRun::Call(without_nine),
            before: None,
        },
    ),
    (
        OTHER,
        pairs::Standing {
            name: "other",
            expected: pairs::InRun::Call(without_nine),
            before: None,
        },
    ),
];

fn standing(ours: &[Entry<Mark>], vendor: &[Entry<Mark>]) -> Standing {
    Standing::of(
        (&planes::view(ours), &Bus::of(ours)),
        (&planes::view(vendor), &Bus::of(vendor)),
        &[],
        &pairs::extents(vendor, &PAIRS, "run"),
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

/// A pair whose vendor's steps are ours's own up to the last one, which is the vendor's.
fn own_but_the_last(vendor: &[Step]) -> Vec<Step> {
    let (last, made) = vendor.split_last().expect("the call makes steps");
    let mut expected = vec![Step::Own];
    expected.extend(pairs::left(made, &[*last]).into_iter().map(Step::Ends));
    expected.push(*last);
    expected
}

/// A call inside another's is held by its own pair, and the other's by what that one expects: the
/// steps of ours's own stand inside the frame of the outer. Each side's entries that a pair leaves
/// to ours are told.
#[test]
fn a_pair_s_call_inside_another_s_is_held_by_its_own_expectation() {
    const INNER: Address<Image> = Address::new(0xc0);
    let pairs = [
        PAIRS[0],
        (
            INNER,
            pairs::Standing {
                name: "own",
                expected: pairs::InRun::Call(own_but_the_last),
                before: None,
            },
        ),
    ];
    let inner = call(INNER, &[write(5), hold(1), write(6), write(7)]);
    let outer = [vec![write(2), write(9)], inner, vec![write(3)]].concat();
    let vendor = [vec![write(1)], call(FUNCTION, &outer), vec![write(4)]].concat();
    let standing = |ours: &[Entry<Mark>]| {
        Standing::of(
            (&planes::view(ours), &Bus::of(ours)),
            (&planes::view(&vendor), &Bus::of(&vendor)),
            &[],
            &pairs::extents(&vendor, &pairs, "run"),
        )
    };
    let ours = [write(1), write(2), write(8), write(7), write(3), write(4)];
    let held = standing(&ours);
    assert_eq!(held.departures(), 0, "{:?}", held.stood);
    assert_eq!(left(&held.ours), [1, 4]);
    let entries = |from, to| vec![EntryIndex::new(from)..=EntryIndex::new(to)];
    assert_eq!(
        held.own,
        Own {
            ours: entries(2, 2),
            vendor: entries(5, 7),
        }
    );
    // The step behind the stretch is the vendor's exactly.
    let mut other = ours;
    other[3] = write(6);
    assert_eq!(standing(&other).departures(), 1);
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

/// The run whose calls of [`FUNCTION`] have their last one's operation before the part.
const AHEAD: pairs::Before = pairs::Before {
    run: "moved",
    place: "before the part",
};

/// The vendor's record of a run that calls [`FUNCTION`] twice, and the calls.
fn moved(run: &str) -> (Vec<Entry<Mark>>, Vec<Extent>) {
    let [(function, pair), _] = PAIRS;
    let vendor = [
        call(FUNCTION, &[write(2)]),
        vec![write(5)],
        call(FUNCTION, &[write(3), write(9)]),
    ]
    .concat();
    let pair = pairs::Standing {
        before: Some(&AHEAD),
        ..pair
    };
    let extents = pairs::extents(&vendor, &[(function, pair)], run);
    (vendor, extents)
}

/// The last call alone, and in that run alone.
#[test]
fn only_the_last_call_of_the_pair_s_run_stands_before_it() {
    let marked = |run| -> Vec<bool> {
        moved(run)
            .1
            .iter()
            .map(|call| call.before.is_some())
            .collect()
    };
    assert_eq!(marked("moved"), [false, true]);
    assert_eq!(marked("another"), [false, false]);
}

/// Ours makes nothing at the call, and before the part what the pair expects of it: another
/// value, a step more or nothing at all departs.
#[test]
fn an_operation_before_the_part_is_held_there_and_missed_at_the_call() {
    let (vendor, extents) = moved("moved");
    let at_the_call = |ours: &[Entry<Mark>]| {
        Standing::of(
            (&planes::view(ours), &Bus::of(ours)),
            (&planes::view(&vendor), &Bus::of(&vendor)),
            &[],
            &extents,
        )
        .departures()
    };
    assert_eq!(at_the_call(&[write(2), write(5)]), 0);
    assert_eq!(at_the_call(&[write(2), write(5), write(3)]), 1);
    let ahead = |ours: &[Entry<Mark>]| {
        let steps = pairs::numbered_steps(&vendor);
        Standing::made_before(&pairs::steps(ours), &extents, |call| {
            steps
                .iter()
                .filter(|(at, _)| call.holds(*at))
                .map(|(_, step)| *step)
                .collect()
        })
        .expect("a call stands before the part")
        .departs
        .map(|departs| departs.at)
    };
    assert_eq!(ahead(&[write(3)]), None);
    assert_eq!(ahead(&[write(7)]), Some(0));
    assert_eq!(ahead(&[write(3), write(9)]), Some(1));
    assert_eq!(ahead(&[]), Some(0));
}

/// A word that the moved call wrote ends as another step left it, but for the bits that it does not hold as
/// written; where the call alone wrote it, as the pair expects ours to leave it; and where the pair expects no write of
/// it, as it stood at the start.
#[test]
fn the_vendor_s_end_is_that_of_the_steps_in_our_order() {
    let (vendor, extents) = moved("moved");
    let at_end = |word| State {
        memories: vec![(regions::lp_tsens::REGION, vec![word, 0x44])],
        analog: Vec::new(),
    };
    let stood = at_end(0x20);
    let steps = pairs::numbered_steps(&vendor);
    let ends = |word, steps: &[_], extents: &[_]| reordered(at_end(word), &stood, steps, extents);
    // Written 9 last, held as 9: ends with the 5 between the calls.
    assert_eq!(ends(9, &steps, &extents), at_end(5));
    // Its bit 3 is not held: written 9, held 1.
    assert_eq!(ends(1, &steps, &extents), at_end(5));
    assert_eq!(ends(9, &[], &extents), at_end(9));
    // The call alone wrote it: the pair expects a 3 of ours, and no 9.
    let Some((last, _)) = extents.split_last() else {
        panic!("two calls");
    };
    let alone: Vec<_> = steps
        .iter()
        .filter(|(at, _)| last.holds(*at))
        .copied()
        .collect();
    assert_eq!(ends(9, &alone, &extents), at_end(3));
    // A pair that expects nothing of ours there.
    let mut nothing = extents.clone();
    for call in &mut nothing {
        call.pair.expected = pairs::InRun::Call(|_| Vec::new());
    }
    assert_eq!(ends(9, &alone, &nothing), stood);
}
