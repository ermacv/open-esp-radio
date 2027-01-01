use super::*;
use oer_analysis_journal_run::planes::Word;
use oer_portable_machine_model::{Asked, Direction, RunDuration, Width};
use oer_soc_espressif_esp32s31_testing_models::regions;

fn access(
    region: oer_portable_machine_model::Region,
    offset: u32,
    direction: Direction,
    value: u32,
) -> RawAccess {
    RawAccess {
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
    let selection = oer_soc_espressif_esp32s31_testing_models::words::ANALOG_SELECTION.offset;
    let sensor = regions::lp_tsens::REGION;
    // A write command of register 0x69/6, byte 0x05: as the master's model
    // reads the word (the trial's recorded value).
    let entries = [
        Entry::Access(access(bus, selection.get(), Direction::Read, 0).recorded()),
        Entry::Access(access(bus, 0, Direction::Write, 0x0505_0669).recorded()),
        Entry::Access(access(bus, 0, Direction::Read, 0x0100_0669).recorded()),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(2))),
        Entry::Access(access(sensor, 0, Direction::Read, 7).recorded()),
    ];
    let steps = steps(&entries);
    assert_eq!(steps.len(), 4, "{steps:?}");
    assert!(matches!(steps.first(), Some(Step::Access(first)) if first.offset == selection));
    assert!(matches!(steps.get(1), Some(Step::Command(command)) if command.byte == 0x05));
    assert_eq!(
        steps.get(2),
        Some(&Step::Time(Time::Hold(RunDuration::from_micros(2))))
    );
    assert!(matches!(steps.get(3), Some(Step::Access(read)) if read.region == sensor));
}

#[test]
fn time_is_the_same_by_what_it_asks_and_other_steps_exactly() {
    let word = Word {
        region: regions::i2c_ana_mst::REGION,
        offset: oer_soc_espressif_esp32s31_testing_models::words::ANALOG_SELECTION.offset,
    };
    let wait = |bound| {
        Step::Time(Time::Wait {
            word,
            bound,
            pace: None,
            ended: planes::Ended::Ready,
        })
    };
    // A hold and a timer's wait of one length ask the same.
    assert!(
        Step::Time(Time::Hold(RunDuration::from_micros(2)))
            .same(&Step::Time(Time::Timer(RunDuration::from_micros(2))))
    );
    assert!(
        !Step::Time(Time::Hold(RunDuration::from_micros(2)))
            .same(&Step::Time(Time::Hold(RunDuration::from_micros(3))))
    );
    // A wait's bound is compared only where both state one.
    assert!(wait(Some(RunDuration::from_micros(20))).same(&wait(None)));
    assert!(
        !wait(Some(RunDuration::from_micros(20))).same(&wait(Some(RunDuration::from_micros(10))))
    );
    let one = Step::Access(access(regions::lp_tsens::REGION, 0, Direction::Read, 1));
    let two = Step::Access(access(regions::lp_tsens::REGION, 0, Direction::Read, 2));
    assert!(one.same(&one) && !one.same(&two));
    assert!(holds(&[one], &[one]));
    assert!(!holds(&[one], &[one, one]));
}

/// A pair that expects the vendor's own steps.
const SAME: Standing = Standing {
    name: "same",
    expected: InRun::Call(<[Step]>::to_vec),
    before: None,
};

#[test]
fn a_call_s_extent_runs_from_its_mark_to_its_return_s() {
    let function = Address::new(0x40);
    let entries = [
        Entry::Asked(Asked::Hold(RunDuration::from_micros(1))),
        Entry::Mark(Mark::PairedBegan(function)),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(1))),
        Entry::Mark(Mark::PairedEnded(function)),
        Entry::Mark(Mark::PairedBegan(function)),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(1))),
    ];
    let extents = extents(&entries, &[(function, SAME)], "run");
    // A call the record does not see return runs to its end.
    let bounds: Vec<_> = extents
        .iter()
        .map(|extent| (extent.begins.get(), extent.ends.get()))
        .collect();
    assert_eq!(bounds, [(1, 3), (4, 6)]);
    // Inside: strictly between the marks.
    let first = extents.first().copied().unwrap();
    let inside: Vec<bool> = (0..5)
        .map(|at| first.holds(oer_portable_machine_model::EntryIndex::new(at)))
        .collect();
    assert_eq!(inside, [false, false, true, false, false]);
    // A function no pair of the run holds is no call of theirs.
    assert!(super::extents(&entries, &[], "run").is_empty());
}

#[test]
fn a_call_inside_another_s_has_its_own_extent() {
    let (outer, inner) = (Address::new(0x40), Address::new(0x80));
    let entries = [
        Entry::Mark(Mark::PairedBegan(outer)),
        Entry::Mark(Mark::PairedBegan(inner)),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(1))),
        Entry::Mark(Mark::PairedEnded(inner)),
        Entry::Mark(Mark::PairedEnded(outer)),
    ];
    let extents = extents(&entries, &[(outer, SAME), (inner, SAME)], "run");
    let bounds: Vec<_> = extents
        .iter()
        .map(|extent| (extent.begins.get(), extent.ends.get()))
        .collect();
    assert_eq!(bounds, [(0, 4), (1, 3)]);
    let [outer, inner] = extents.as_slice() else {
        panic!("two calls");
    };
    assert!(outer.encloses(inner) && !inner.encloses(outer) && !outer.encloses(outer));
}

/// Steps of ours's own stand between the expectation's steps, as many as they are, and are held
/// by what they leave: a word that they leave otherwise, one more and one less each part. A
/// place that the steps behind them write again is not theirs.
#[test]
fn a_stretch_of_own_steps_is_held_by_what_it_leaves() {
    let write = |offset: u32, value: u32| {
        Step::Access(access(regions::fe::REGION, offset, Direction::Write, value))
    };
    let word = |offset: u32, value: u32| {
        let step = write(offset, value);
        ends(&[step]).into_iter().map(Step::Ends).next().unwrap()
    };
    let bounds = |own: &[Range<usize>]| -> Vec<(usize, usize)> {
        own.iter().map(|own| (own.start, own.end)).collect()
    };
    let expected = [
        write(0, 1),
        Step::Own,
        word(4, 5),
        word(8, 6),
        write(0, 2),
        write(4, 7),
    ];
    // The word at 4 is written again behind the stretch.
    let held = |inside: &[Step]| {
        let ours = [&[write(0, 1)], inside, &[write(0, 2), write(4, 7)]].concat();
        matched(&ours, &expected).map(|own| bounds(&own))
    };

    let three = [write(8, 9), write(4, 3), write(8, 6)];
    assert_eq!(held(&three), Ok(vec![(1, 4)]));
    assert_eq!(held(&[write(8, 6)]), Ok(vec![(1, 2)]));
    // Left otherwise; not written; a place more.
    for (inside, ours, expected) in [
        (&[write(8, 9)][..], Some(word(8, 9)), Some(word(8, 6))),
        (&[write(4, 3)], None, Some(word(8, 6))),
        (&[write(8, 6), write(12, 1)], Some(word(12, 1)), None),
    ] {
        let departs = held(inside).expect_err("it leaves something else");
        assert_eq!((departs.ours, departs.expected), (ours, expected));
    }
    // Two stretches, the first ended by the step behind it.
    let two = [Step::Own, word(8, 6), write(0, 2), Step::Own, word(8, 7)];
    let ours = [write(8, 6), write(0, 2), write(8, 1), write(8, 7)];
    assert_eq!(
        matched(&ours, &two).map(|own| bounds(&own)),
        Ok(vec![(0, 1), (2, 4)])
    );
    // What stands behind a stretch is the expectation's exactly.
    let last = matched(
        &[write(0, 1), write(8, 6), write(0, 2), write(4, 8)],
        &expected,
    );
    assert!(last.is_err(), "{last:?}");
}

/// A word of the hardware's is held by the last read of the stretch: within the bounds with the other bits the
/// expectation's it holds; out of them, with another bit, or unread it parts.
#[test]
fn a_stretch_leaves_the_hardware_s_word_as_it_found_it() {
    let region = regions::fe::REGION;
    let offset = oer_portable_machine_model::offset!(
        oer_ip_espressif_fe_block::registers::power_detector_sar_result::OFFSET
    );
    let read = |value| Step::Access(access(region, offset.get(), Direction::Read, value));
    let expected = [
        Step::Own,
        Step::Ends(End::Found {
            region,
            offset,
            lanes: 0xff,
            least: 0x10,
            greatest: 0x20,
            rest: 0x100,
        }),
    ];
    for holding in [0x110, 0x118, 0x120] {
        assert!(holds(&[read(0), read(holding)], &expected), "{holding:#x}");
    }
    for parting in [0x10f, 0x121, 0x018] {
        let departs = matched(&[read(0x118), read(parting)], &expected).expect_err("another");
        assert_eq!(departs.ours, Some(read(parting)));
    }
    assert!(!holds(&[], &expected));
}

/// Every pair of the PHY's stands in a whole run; one whose expectation
/// needs its case does not.
#[test]
fn a_pair_stands_in_a_whole_run_where_its_expectation_needs_no_case() {
    for pair in Paired::ALL {
        let of_case = matches!(
            pair,
            Paired::RxGainHeard
                | Paired::AmpduDelimiters
                | Paired::HeAmpduLength
                | Paired::HeSmpduLength
                | Paired::HePacketPadding
                | Paired::TriggerQueue
                | Paired::SoundingReport
                | Paired::HeRtsThreshold
                | Paired::SystimerTarget
                | Paired::RateEvaluated
                | Paired::RateGood
                | Paired::RateHighest
                | Paired::ChainTakenBack
                | Paired::ChainOnAir
                | Paired::OpenI2cXpdResetReleased
                | Paired::ChainStarted
                | Paired::SingleEnded
                | Paired::AggregateEnded
                | Paired::MacTxProgram
                | Paired::MacTxProgramTrigger
                | Paired::MacInterrupt
                | Paired::TxError
                | Paired::RtsError
                | Paired::BeaconQueue
                | Paired::InterfaceEnd
                | Paired::StationRuleEnd
                | Paired::ScanRule
                | Paired::AccessPointRule
                | Paired::ForeignWords
                | Paired::InterfaceEdca
        );
        assert_eq!(pair.standing().is_none(), of_case, "{}", pair.name());
    }
}

fn ran(ours_end: Result<(), String>, vendor_end: run::Ended, ours: u32) -> Ran {
    let step = |value| {
        Step::Access(access(
            regions::lp_tsens::REGION,
            0,
            Direction::Write,
            value,
        ))
    };
    Ran {
        ours_end,
        ours: vec![step(ours)],
        vendor: vec![step(1)],
        expected: vec![step(1)],
        vendor_end,
        weak: Default::default(),
    }
}

/// A pair states a difference that some case of it shows: where the vendor's steps are the
/// expectation in all of them, the vendor does itself what ours was to do in his place.
#[test]
fn a_pair_parts_where_the_vendor_departs_from_its_expectation_in_no_case() {
    let returned = || run::Ended::Returned { steps: 3 };
    let same = ran(Ok(()), returned(), 1);
    let mut seen = ran(Ok(()), returned(), 1);
    seen.vendor.clear();
    let of = |ran: &Ran| (ran.outcome(), ran.departs());
    let stated = ["a write is left out"];
    assert!(none_is_left(&stated, &[of(&same), of(&same)]));
    // One case that shows it is enough.
    assert!(!none_is_left(&stated, &[of(&same), of(&seen)]));
    // A pair that states nothing says that ours is the vendor's.
    assert!(!none_is_left(&[], &[of(&same)]));
    // A case that parts or stopped is told as that.
    for other in [
        ran(Ok(()), returned(), 2),
        ran(Err("busy".to_owned()), returned(), 1),
    ] {
        assert!(!none_is_left(&stated, &[of(&same), of(&other)]));
    }
    assert!(!none_is_left(&stated, &[]));
}

/// The same steps are no agreement where a side did not end well.
#[test]
fn a_case_holds_only_where_both_sides_ended_well() {
    let returned = || run::Ended::Returned { steps: 3 };
    assert_eq!(ran(Ok(()), returned(), 1).outcome(), Outcome::Holds);
    assert_eq!(ran(Ok(()), returned(), 2).outcome(), Outcome::Parts);
    let failed = ran(Err("busy".to_owned()), returned(), 1);
    assert_eq!(failed.outcome(), Outcome::Stopped);
    let stopped = run::Ended::Stopped {
        pc: Address::new(0),
        stop: oer_analysis_riscv_execute::Stop::Budget,
        steps: 3,
    };
    let clobbered = run::Ended::Clobbered {
        steps: 3,
        registers: Vec::new(),
    };
    for end in [stopped, clobbered, run::Ended::Unmade] {
        assert_eq!(ran(Ok(()), end, 1).outcome(), Outcome::Stopped);
    }
}

#[test]
fn a_name_the_pair_answers_and_the_image_lacks_refuses_the_pair() {
    let function = |name: &str| (name == "kept").then_some(Address::new(0x40));
    let kept = answers(&[("kept", run::Answered::By(7))], function).unwrap();
    let [(at, run::Answered::By(7))] = kept[..] else {
        panic!("{kept:?}");
    };
    assert_eq!(at, Address::new(0x40));
    let error = answers(
        &[
            ("kept", run::Answered::By(7)),
            ("gone", run::Answered::By(0)),
        ],
        function,
    )
    .unwrap_err();
    assert!(error.contains("`gone`"), "{error}");
}

/// A structure holds what is stated of it, and nobody's octets are read as nothing; what is stated later
/// goes over what was.
#[test]
fn a_structure_holds_what_is_stated_and_no_more() {
    let base = Address::new(0x1000);
    let segment = structure(base, &[(1, &[7, 8]), (4, unused(2))]);
    let stated = |segment: &Segment| {
        let memory = Memory::new(vec![segment.clone()]).unwrap();
        [0, 1, 2, 3, 4, 5, 6].map(|at| {
            crate::within::read(&memory, Address::new(0x1000 + at), 1).map(|octets| octets[0])
        })
    };
    assert_eq!(
        stated(&segment),
        [None, Some(7), Some(8), None, Some(0xa5), Some(0xa5), None]
    );
    assert_eq!(
        stated(&restated(&segment, &[(2, &[9, 0])])),
        [
            None,
            Some(7),
            Some(9),
            Some(0),
            Some(0xa5),
            Some(0xa5),
            None
        ]
    );
}
