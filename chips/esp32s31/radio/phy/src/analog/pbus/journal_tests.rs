//! The PBUS procedures on the journal of register accesses: the endings
//! each reaches, read from the journal, its record, and its bound.

use oer_chips_esp32s31_hal::radio::phy::registers::journal::{
    HostIdle, PbusAnswers, PbusEnd, RadioMemories, WifiBasebandEnabled, with_hardware,
};
use oer_portable_mmio::journal::{Answers, JournalLog};
use oer_portable_time_virtual::VirtualCounter;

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
const WINDOW: u32 = 20;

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
        for idle in HostIdle::every_for(WINDOW) {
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
    // The longest done clear: every force test idle at its window's last
    // attempt, and the pulse's settles.
    let longest = clear(
        PbusAnswers::Idle(HostIdle::AfterEachCommand(WINDOW - 1)),
        true,
    );
    assert_eq!(longest.cleared, Ok(()));
    // Twelve windows and two settles, each past its limit by its last sample.
    assert!(
        u64::from(longest.micros) <= PBUS_CLEAR_BOUND.as_micros() + 14 * SAMPLE_PAST,
        "{} µs",
        longest.micros
    );
    // One attempt more in each force test runs the first out.
    let out = clear(PbusAnswers::Idle(HostIdle::AfterEachCommand(WINDOW)), true);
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
    let (forced, record, micros) = run(HostIdle::AfterEachCommand(WINDOW - 1));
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
