//! The PBUS procedures on the journal of register accesses: the endings
//! each reaches, read from the journal, its record, and its bound; the
//! table's publications and the wake's restore of its boundaries.

use oer_chips_esp32s31_hal::radio::phy::registers::journal::{
    HostIdle, PbusAnswers, PbusEnd, PbusTableEntry, RadioMemories, WifiBasebandEnabled,
    group_boundary_accesses, with_hardware,
};
use oer_portable_mmio::journal::{Access, Answers, Direction, JournalLog};
use oer_portable_time_virtual::VirtualCounter;
use std::vec::Vec;

use super::{
    CLEAR, FORCE_TEST_BOUND, FORCE_TXRX_BOUND, ForceTxRx, PBUS_CLEAR_BOUND, force, force_txrx,
    pbus_clear,
};
use crate::{
    RomShortDelay,
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
};

/// The observation settle's attempts on a counter a microsecond a sample.
const ATTEMPTS: u32 = 20;

/// What a run of the clear ended in: its result, its record, where it left
/// PBUS, the microseconds its counter moved, and its accesses.
struct Run {
    cleared: Result<(), PhyFault>,
    record: PhyRecord,
    end: PbusEnd,
    micros: u32,
    accesses: usize,
}

/// Each settle's last sample, past its limit, on a counter a microsecond a
/// sample.
const SAMPLE_PAST: u64 = 1;

/// The clear over `answers`, the Wi-Fi baseband read disabled or enabled.
fn clear(answers: PbusAnswers, baseband: bool) -> Run {
    if baseband {
        clear_over(WifiBasebandEnabled(answers))
    } else {
        clear_over(answers)
    }
}

fn clear_over<A: Answers>(answers: A) -> Run {
    let mut log = JournalLog::new(answers);
    let memories = RadioMemories::new(&mut log, 0);
    let counter = VirtualCounter::new(0, 1);
    let mut record = PhyRecord::Clean;
    let cleared = with_hardware(&log, memories, |hardware| {
        pbus_clear::<RomShortDelay, _>(&counter, hardware, &mut record, WaitSite::WakePbusClear)
    })
    .expect("each memory holds its block's window");
    let accesses = log.accesses();
    Run {
        cleared,
        record,
        end: PbusEnd::of(&accesses),
        micros: counter.now(),
        accesses: accesses.len(),
    }
}

#[test]
fn the_clear_ends_done_with_or_without_its_pulse_or_at_the_test_that_ran_out() {
    for baseband in [false, true] {
        for idle in HostIdle::every_for(ATTEMPTS) {
            let run = clear(PbusAnswers::Idle(idle), baseband);
            match run.cleared {
                Ok(()) => {
                    // Done: all twelve published and closed, the last idle,
                    // nothing recorded.
                    assert_eq!(run.end.commands, CLEAR.len(), "{idle:?}");
                    assert!(!run.end.open, "{idle:?}");
                    assert_eq!(run.end.busy_at_last_read, Some(false), "{idle:?}");
                    assert_eq!(run.record, PhyRecord::Clean, "{idle:?}");
                }
                Err(fault) => {
                    // The first force test ran out: one command, left open,
                    // its last observation busy, the command recorded.
                    assert_eq!(fault, PhyFault::Pbus);
                    assert_eq!(run.end.commands, 1, "{idle:?}");
                    assert!(run.end.open, "{idle:?}");
                    assert_eq!(run.end.busy_at_last_read, Some(true), "{idle:?}");
                    assert_eq!(run.record.count(), 1);
                    assert_eq!(
                        run.record.last().map(|last| last.transaction),
                        CLEAR.first().map(|&command| Transaction::Pbus(command))
                    );
                }
            }
        }
    }
    // The pulse: with the baseband enabled the done clear makes more
    // accesses than without, over the same PBUS.
    let without = clear(PbusAnswers::Idle(HostIdle::AtFirstRead), false);
    let with = clear(PbusAnswers::Idle(HostIdle::AtFirstRead), true);
    assert_eq!((without.cleared, with.cleared), (Ok(()), Ok(())));
    assert!(with.accesses > without.accesses);
}

#[test]
fn the_clear_stops_at_the_force_test_that_runs_out_and_records_it() {
    for (stuck, &command) in CLEAR.iter().enumerate() {
        let run = clear(PbusAnswers::StuckFrom(stuck), true);
        assert_eq!(run.cleared, Err(PhyFault::Pbus), "{stuck}");
        assert_eq!(run.end.commands, stuck + 1, "{stuck}");
        assert!(run.end.open, "{stuck}");
        assert_eq!(
            run.record.last().map(|last| (last.site, last.transaction)),
            Some((WaitSite::WakePbusClear, Transaction::Pbus(command))),
            "{stuck}"
        );
    }
}

#[test]
fn the_clear_waits_at_most_its_bound() {
    // The longest done clear: every force test idle at its wait's last
    // attempt, and the pulse's settles.
    let longest = clear(
        PbusAnswers::Idle(HostIdle::AfterEachCommand(ATTEMPTS - 1)),
        true,
    );
    assert_eq!(longest.cleared, Ok(()));
    // Twelve waits and two settles, each past its limit by its last sample.
    assert!(
        u64::from(longest.micros) <= PBUS_CLEAR_BOUND.as_micros() + 14 * SAMPLE_PAST,
        "{} µs",
        longest.micros
    );
    // One attempt more in each force test runs the first out.
    let out = clear(
        PbusAnswers::Idle(HostIdle::AfterEachCommand(ATTEMPTS)),
        true,
    );
    assert_eq!(out.cleared, Err(PhyFault::Pbus));
}

#[test]
fn a_force_test_waits_at_most_its_bound_and_records_its_command() {
    let command = CLEAR[0];
    let run = |idle| {
        let mut log = JournalLog::new(PbusAnswers::Idle(idle));
        let memories = RadioMemories::new(&mut log, 0);
        let counter = VirtualCounter::new(0, 1);
        let mut record = PhyRecord::Clean;
        let forced = with_hardware(&log, memories, |hardware| {
            force(&counter, hardware, command, &mut record, WaitSite::RxGain)
        })
        .expect("each memory holds its block's window");
        (forced, record, counter.now())
    };
    let (forced, record, micros) = run(HostIdle::AfterEachCommand(ATTEMPTS - 1));
    assert_eq!((forced, record), (Ok(()), PhyRecord::Clean));
    assert!(
        u64::from(micros) <= FORCE_TEST_BOUND.as_micros() + SAMPLE_PAST,
        "{micros} µs"
    );
    let (forced, record, micros) = run(HostIdle::Never);
    assert_eq!(forced, Err(PhyFault::Pbus));
    assert_eq!(
        record.last().map(|last| (last.site, last.transaction)),
        Some((WaitSite::RxGain, Transaction::Pbus(command)))
    );
    assert!(
        u64::from(micros) <= FORCE_TEST_BOUND.as_micros() + SAMPLE_PAST,
        "{micros} µs"
    );
}

#[test]
fn a_force_and_its_release_write_two_phases_each_within_their_bound() {
    let mut words = [None; 2];
    for (place, force) in words.iter_mut().zip([ForceTxRx::Hold, ForceTxRx::Release]) {
        let mut log = JournalLog::new(PbusAnswers::Idle(HostIdle::AtFirstRead));
        let memories = RadioMemories::new(&mut log, 0);
        let counter = VirtualCounter::new(0, 1);
        with_hardware(&log, memories, |hardware| {
            force_txrx::<RomShortDelay, _>(&counter, hardware, force);
        })
        .expect("each memory holds its block's window");
        let accesses = log.accesses();
        // Two fresh-read replacements of one word.
        assert_eq!(accesses.len(), 4, "{force:?}");
        assert!(
            accesses
                .iter()
                .all(|access| access.offset == accesses[0].offset),
            "{force:?}"
        );
        assert!(u64::from(counter.now()) <= FORCE_TXRX_BOUND.as_micros() + 2 * SAMPLE_PAST);
        *place = accesses.last().map(|access| access.value);
    }
    // The force and the release leave the word apart.
    assert_ne!(words[0], words[1]);
}

#[test]
fn the_table_lays_sixty_entries_in_twelve_contiguous_groups() {
    use super::memory::{BOUNDARIES, SLOTS};
    let mut next = 0;
    for boundary in BOUNDARIES {
        let (first, last) = boundary.entries();
        assert_eq!(first, next);
        next = last + 1;
    }
    assert_eq!(usize::from(next), SLOTS.len());
    assert_eq!(SLOTS.len(), 60);
    for (entry, slot) in SLOTS.iter().enumerate() {
        assert_eq!(slot.command.get(), 0x200 + u16::try_from(entry).unwrap());
        assert_eq!(slot.boundary.is_some(), slot.index == 0);
    }
}

#[test]
fn a_pair_runs_by_its_depth_the_force_and_release_or_the_force_again_or_nothing() {
    use super::PhyForceTxRxDepth as Depth;
    let outermost = Depth::OUTERMOST;
    assert_eq!(
        (outermost.enter(), outermost.leave()),
        (Some(ForceTxRx::Hold), Some(ForceTxRx::Release))
    );
    let nested = outermost.nested();
    assert_eq!(
        (nested.enter(), nested.leave()),
        (None, Some(ForceTxRx::Hold))
    );
    let deeper = nested.nested();
    assert_eq!((deeper.enter(), deeper.leave()), (None, None));
}

/// The table's programming with `parameters` over fresh memories: its
/// accesses.
fn table(parameters: super::memory::PhyPbusMemoryParameters) -> Vec<Access> {
    let mut log = JournalLog::new(PbusAnswers::Idle(HostIdle::AtFirstRead));
    let memories = RadioMemories::new(&mut log, 0);
    with_hardware(&log, memories, |hardware| {
        super::memory::pbus_memory(hardware, parameters);
    })
    .expect("each memory holds its block's window");
    log.accesses()
}

const NO_PARAMETERS: super::memory::PhyPbusMemoryParameters =
    super::memory::PhyPbusMemoryParameters {
        parameter_002: 0,
        parameter_014: 0,
    };

#[test]
fn the_table_publishes_sixty_entries_in_order_each_group_s_first_after_its_boundary() {
    let entries = PbusTableEntry::of(&table(NO_PARAMETERS));
    assert_eq!(entries.len(), 60);
    let mut groups = Vec::new();
    for (position, entry) in entries.iter().enumerate() {
        // The commands run from 0x200 on: the index is the entry's place,
        // bit 9 set, bit 8 clear, each after its data word.
        assert_eq!(usize::from(entry.index), position);
        assert_eq!(entry.command, (false, true), "{position}");
        assert!(entry.data.is_some(), "{position}");
        match entry.boundaries.as_slice() {
            [] => {}
            [boundary] => {
                let (first, last) = boundary.changed.expect("one half changed");
                // The boundary written before an entry names it as its
                // group's first.
                assert_eq!(usize::from(first), position);
                groups.push((first, last));
            }
            more => panic!("{position}: {} boundaries before one entry", more.len()),
        }
    }
    // Twelve groups laid one after another over the sixty entries.
    assert_eq!(groups.len(), 12);
    assert_eq!(groups.first().map(|group| group.0), Some(0));
    assert_eq!(groups.last().map(|group| group.1), Some(59));
    for pair in groups.windows(2) {
        assert_eq!(pair[1].0, pair[0].1 + 1, "{pair:?}");
    }
}

#[test]
fn each_parameter_changes_its_own_words_and_no_other() {
    let words = |parameters| -> Vec<Option<u32>> {
        PbusTableEntry::of(&table(parameters))
            .into_iter()
            .map(|entry| entry.data)
            .collect()
    };
    let base = words(NO_PARAMETERS);
    // Each group's first entry, from the boundaries the table wrote.
    let firsts: Vec<usize> = PbusTableEntry::of(&table(NO_PARAMETERS))
        .iter()
        .enumerate()
        .filter(|(_, entry)| !entry.boundaries.is_empty())
        .map(|(position, _)| position)
        .collect();
    // SOURCE: ROM_REV0_PHY_SET_PBUS_MEM: the first parameter is the first
    // word of groups 0 and 6, the second the third word of group 8.
    let first_parameter_words = [firsts[0], firsts[6]];
    let second_parameter_words = [firsts[8] + 2];
    let changed = |other: &[Option<u32>]| -> Vec<usize> {
        (0..base.len()).filter(|&n| base[n] != other[n]).collect()
    };
    for parameter in 1..=u8::MAX {
        let first = words(super::memory::PhyPbusMemoryParameters {
            parameter_002: parameter,
            ..NO_PARAMETERS
        });
        assert_eq!(changed(&first), first_parameter_words, "{parameter}");
        let second = words(super::memory::PhyPbusMemoryParameters {
            parameter_014: parameter,
            ..NO_PARAMETERS
        });
        assert_eq!(changed(&second), second_parameter_words, "{parameter}");
    }
    // Different values give different words.
    let mut seen: Vec<_> = (0..=u8::MAX)
        .map(|parameter| {
            words(super::memory::PhyPbusMemoryParameters {
                parameter_002: parameter,
                parameter_014: parameter,
            })
        })
        .collect();
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 256);
}

#[test]
fn the_restore_is_the_twelve_boundary_writes_of_the_table() {
    let expected = group_boundary_accesses(&table(NO_PARAMETERS));
    assert_eq!(
        expected
            .iter()
            .filter(|access| access.direction == Direction::Write)
            .count(),
        12
    );
    let mut log = JournalLog::new(PbusAnswers::Idle(HostIdle::AtFirstRead));
    let memories = RadioMemories::new(&mut log, 0);
    with_hardware(&log, memories, |hardware| {
        super::memory::pbus_boundary_restore(hardware);
    })
    .expect("each memory holds its block's window");
    assert_eq!(log.accesses(), expected);
}

/// A parent of the test: its inputs name the ending and the command.
struct Parent(oer_chips_esp32s31_hal::radio::phy::pbus::ForceTest);

impl super::ParentForceTest for Parent {
    type Completion = Result<
        oer_chips_esp32s31_hal::radio::phy::pbus::ForceTest,
        oer_chips_esp32s31_hal::radio::phy::pbus::ForceTest,
    >;

    fn command(&self) -> oer_chips_esp32s31_hal::radio::phy::pbus::ForceTest {
        self.0
    }

    fn completed(self) -> Self::Completion {
        Ok(self.0)
    }

    fn timed_out(self) -> Self::Completion {
        Err(self.0)
    }
}

#[test]
fn a_parent_s_force_test_runs_on_the_bus_and_gives_the_parent_its_ending() {
    let command = CLEAR[3];
    let run = |idle| {
        let mut log = JournalLog::new(PbusAnswers::Idle(idle));
        let memories = RadioMemories::new(&mut log, 0);
        let counter = VirtualCounter::new(0, 1);
        let mut record = PhyRecord::Clean;
        let completion = with_hardware(&log, memories, |hardware| {
            super::force_for_parent(
                &counter,
                hardware,
                Parent(command),
                &mut record,
                WaitSite::TxIq,
            )
        })
        .expect("each memory holds its block's window");
        (completion, record, PbusEnd::of(&log.accesses()))
    };
    // Idle: the command published and closed, the parent's completed input.
    let (completion, record, end) = run(HostIdle::AfterEachCommand(ATTEMPTS - 1));
    assert_eq!(completion, Ok(command));
    assert_eq!(record, PhyRecord::Clean);
    assert_eq!((end.commands, end.open), (1, false));
    // Never idle: the command left open, recorded at the parent's site, the
    // parent's timed-out input.
    let (completion, record, end) = run(HostIdle::Never);
    assert_eq!(completion, Err(command));
    assert_eq!(
        record.last().map(|last| (last.site, last.transaction)),
        Some((WaitSite::TxIq, Transaction::Pbus(command)))
    );
    assert_eq!((end.commands, end.open), (1, true));
}
