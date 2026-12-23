use super::*;
use oer_analysis_journal_run::planes::Word;
use oer_portable_machine_model::{Direction, Width};
use oer_soc_espressif_esp32s31_testing_models::regions;

fn access(
    region: oer_portable_machine_model::Region,
    offset: u32,
    direction: Direction,
    value: u32,
) -> Access {
    Access {
        region,
        offset: oer_portable_values_address_space::Offset::new(offset),
        width: Width::Word,
        direction,
        value,
    }
}

/// A host's control word's write is its command, the busy polls of that
/// word leave, every other access stays, and time stays where it is asked.
#[test]
fn a_side_s_steps_are_its_commands_its_other_accesses_and_its_time() {
    let bus = regions::i2c_ana_mst::REGION;
    let sensor = regions::lp_tsens::REGION;
    // A write command of register 0x69/6, byte 0x05: as the master's model
    // reads the word (the trial's recorded value).
    let entries = [
        Entry::Access(access(bus, 0x20, Direction::Read, 0)),
        Entry::Access(access(bus, 0, Direction::Write, 0x0505_0669)),
        Entry::Access(access(bus, 0, Direction::Read, 0x0100_0669)),
        Entry::Mark(Mark::Hold(Asked::from_micros(2))),
        Entry::Access(access(sensor, 0, Direction::Read, 7)),
    ];
    let steps = steps(&entries);
    assert_eq!(steps.len(), 4, "{steps:?}");
    assert!(
        matches!(steps.first(), Some(Step::Access(first)) if first.offset == oer_portable_values_address_space::Offset::new(0x20))
    );
    assert!(matches!(steps.get(1), Some(Step::Command(command)) if command.byte == 0x05));
    assert_eq!(
        steps.get(2),
        Some(&Step::Time(Time::Hold(Asked::from_micros(2))))
    );
    assert!(matches!(steps.get(3), Some(Step::Access(read)) if read.region == sensor));
}

#[test]
fn time_is_the_same_by_what_it_asks_and_other_steps_exactly() {
    let word = Word {
        region: regions::i2c_ana_mst::REGION,
        offset: oer_portable_values_address_space::Offset::new(0),
    };
    let wait = |bound| {
        Step::Time(Time::Wait {
            word,
            bound,
            ended: planes::Ended::Ready,
        })
    };
    // A hold and a timer's wait of one length ask the same.
    assert!(
        Step::Time(Time::Hold(Asked::from_micros(2)))
            .same(&Step::Time(Time::Timer(Asked::from_micros(2))))
    );
    assert!(
        !Step::Time(Time::Hold(Asked::from_micros(2)))
            .same(&Step::Time(Time::Hold(Asked::from_micros(3))))
    );
    // A wait's bound is compared only where both state one.
    assert!(wait(Some(Asked::from_micros(20))).same(&wait(None)));
    assert!(!wait(Some(Asked::from_micros(20))).same(&wait(Some(Asked::from_micros(10)))));
    let one = Step::Access(access(regions::lp_tsens::REGION, 0, Direction::Read, 1));
    let two = Step::Access(access(regions::lp_tsens::REGION, 0, Direction::Read, 2));
    assert!(one.same(&one) && !one.same(&two));
    assert!(holds(&[one], &[one]));
    assert!(!holds(&[one], &[one, one]));
}

#[test]
fn a_call_s_extent_runs_from_its_mark_to_its_return_s() {
    let entries = [
        Entry::Mark(Mark::Hold(Asked::from_micros(1))),
        Entry::Mark(Mark::PairedBegan(Address::new(0x40))),
        Entry::Mark(Mark::Hold(Asked::from_micros(1))),
        Entry::Mark(Mark::PairedEnded(Address::new(0x40))),
        Entry::Mark(Mark::PairedBegan(Address::new(0x40))),
        Entry::Mark(Mark::Hold(Asked::from_micros(1))),
    ];
    let extents = extents(&entries);
    assert_eq!(
        extents,
        [
            Extent {
                begins: oer_portable_machine_model::EntryIndex::new(1),
                ends: oer_portable_machine_model::EntryIndex::new(3),
                function: Address::new(0x40)
            },
            // A call the record does not see return runs to its end.
            Extent {
                begins: oer_portable_machine_model::EntryIndex::new(4),
                ends: oer_portable_machine_model::EntryIndex::new(6),
                function: Address::new(0x40)
            },
        ]
    );
    // A call's own marks are not inside it: its begin's entry and its end's.
    let mark = |at| {
        held(
            &extents,
            &[oer_portable_machine_model::EntryIndex::new(at)],
            (None, None),
        )
    };
    assert_eq!((mark(1), mark(3)), (None, None));
    // Inside: strictly between the marks.
    assert_eq!(
        held(
            &extents,
            &[oer_portable_machine_model::EntryIndex::new(2)],
            (None, None)
        ),
        extents.first().copied()
    );
    assert_eq!(
        held(
            &extents,
            &[
                oer_portable_machine_model::EntryIndex::new(2),
                oer_portable_machine_model::EntryIndex::new(3)
            ],
            (None, None)
        ),
        None
    );
    assert_eq!(
        held(
            &extents,
            &[
                oer_portable_machine_model::EntryIndex::new(2),
                oer_portable_machine_model::EntryIndex::new(5)
            ],
            (None, None)
        ),
        None,
        "two calls hold no one parting"
    );
    // Ours alone: the vendor's accesses around it, both inside one call.
    assert_eq!(
        held(
            &extents,
            &[],
            (
                Some(oer_portable_machine_model::EntryIndex::new(2)),
                Some(oer_portable_machine_model::EntryIndex::new(2))
            )
        ),
        extents.first().copied()
    );
    assert_eq!(
        held(
            &extents,
            &[],
            (
                Some(oer_portable_machine_model::EntryIndex::new(2)),
                Some(oer_portable_machine_model::EntryIndex::new(4))
            )
        ),
        None
    );
    assert_eq!(
        held(
            &extents,
            &[],
            (None, Some(oer_portable_machine_model::EntryIndex::new(2)))
        ),
        None
    );
}
