//! The force test on the journal of register accesses: its endings and
//! its observations.

use oer_portable_settle::{Settle, SettleLimit, Unsettled};
use oer_portable_time::Duration;
use oer_portable_time_virtual::VirtualCounter;
use oer_tools_test_journal::JournalLog;

use super::{Fault, ForceTest, PbusPath, PbusPoint, Selector, force_test};
use crate::radio::phy::registers::journal::{
    HostIdle, PbusAnswers, PbusEnd, RadioMemories, with_hardware,
};
use crate::wait::tests::Jumping;

/// A wait's attempts in the tests: twenty on a counter a microsecond a
/// sample.
const ATTEMPTS: u32 = 20;

fn settle(counter: &VirtualCounter) -> Settle<'_, VirtualCounter> {
    const LIMIT: SettleLimit = match SettleLimit::new(Duration::from_micros(ATTEMPTS as u64)) {
        Some(limit) => limit,
        None => panic!("the test wait is within the settle bound"),
    };
    Settle::new(LIMIT, counter)
}

/// Every point the bus names, each with values up to one wider than the
/// value field, whose high bits take the path.
fn commands() -> impl Iterator<Item = ForceTest> {
    let selectors = [
        Selector::Rfrx,
        Selector::Bb,
        Selector::DcoA,
        Selector::DcoB,
        Selector::RftxA,
        Selector::RftxB,
    ];
    selectors.into_iter().flat_map(|selector| {
        [PbusPath::First, PbusPath::Second]
            .into_iter()
            .flat_map(move |path| {
                [0, 0x100, 0x1ff, 0xfe42]
                    .map(|value| ForceTest::new(PbusPoint::new(selector, path), value))
            })
    })
}

/// Run `force` on a PHY over `log`, and what it returned.
fn on_journal<R>(
    log: &mut JournalLog<PbusAnswers>,
    force: impl FnOnce(
        &mut crate::radio::domain::PhyHardware<
            '_,
            crate::radio::phy::registers::journal::JournalPlacement<
                '_,
                PbusAnswers,
                oer_tools_test_journal::Unmarked,
            >,
        >,
    ) -> R,
) -> R {
    let memories = RadioMemories::new(log, 0);
    with_hardware(log, memories, force).expect("each memory holds its block's window")
}

#[test]
fn a_force_test_ends_done_or_with_its_command_and_its_exhaustion() {
    for (idle, command) in HostIdle::every_for(ATTEMPTS)
        .flat_map(|idle| commands().map(move |command| (idle, command)))
    {
        let mut log = JournalLog::new(PbusAnswers::Idle(idle));
        let counter = VirtualCounter::new(0, 1);
        let forced = on_journal(&mut log, |hardware| {
            force_test(hardware, command, settle(&counter))
        });
        let end = PbusEnd::of(&log.accesses());
        assert_eq!(end.commands, 1, "{idle:?}");
        match forced {
            Ok(()) => {
                // Done: the last observation was idle and the transaction
                // is closed.
                assert_eq!(end.busy_at_last_read, Some(false), "{idle:?}");
                assert!(!end.open, "{idle:?}");
            }
            Err(fault) => {
                // The wait passed after the command: the last observation
                // was busy and the transaction stays open.
                assert_eq!(
                    fault,
                    Fault {
                        command,
                        exhausted: Unsettled
                    }
                );
                assert_eq!(end.busy_at_last_read, Some(true), "{idle:?}");
                assert!(end.open, "{idle:?}");
                assert!(
                    matches!(idle, HostIdle::Never | HostIdle::NeverAfterCommand)
                        || matches!(idle, HostIdle::AfterEachCommand(reads) if reads >= ATTEMPTS),
                    "{idle:?}"
                );
            }
        }
    }
}

#[test]
fn a_force_test_s_first_observation_is_its_wait_s_first_attempt() {
    let command = ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0);
    let observations = |idle| {
        let mut log = JournalLog::new(PbusAnswers::Idle(idle));
        let counter = VirtualCounter::new(0, 1);
        let forced = on_journal(&mut log, |hardware| {
            force_test(hardware, command, settle(&counter))
        });
        let reads = log
            .accesses()
            .iter()
            .filter(|access| {
                access.block == "fe"
                    && access.offset == oer_chips_esp32s31_pac::fe::status_clock_force::OFFSET
            })
            .count();
        (forced.is_ok(), reads)
    };
    // A device never idle is observed once an attempt of the wait: its
    // twenty, and the one after the limit was seen.
    assert_eq!(observations(HostIdle::Never), (false, ATTEMPTS as usize));
    // Busy for all but the last attempt: done at the wait's last sample.
    assert_eq!(
        observations(HostIdle::AfterEachCommand(ATTEMPTS - 1)),
        (true, ATTEMPTS as usize)
    );
    assert_eq!(
        observations(HostIdle::AfterEachCommand(ATTEMPTS)),
        (false, ATTEMPTS as usize)
    );
}

#[test]
fn each_point_reads_its_own_result_and_the_fifth_selector_one_for_both_paths() {
    use oer_tools_test_journal::Read;
    // Every word answers an image of its own: a field read from it names
    // the word and its place in it.
    let answers = |read: &Read<'_>| {
        u32::try_from(read.offset)
            .unwrap_or(u32::MAX)
            .wrapping_mul(0x9e37_79b1)
            .rotate_left(7)
    };
    let selectors = [
        Selector::Rfrx,
        Selector::Bb,
        Selector::DcoA,
        Selector::DcoB,
        Selector::RftxA,
        Selector::RftxB,
    ];
    let mut results = std::vec::Vec::new();
    for selector in selectors {
        for path in [PbusPath::First, PbusPath::Second] {
            let mut log = JournalLog::new(answers);
            let memories = RadioMemories::new(&mut log, 0);
            let result = with_hardware(&log, memories, |hardware| {
                super::read_result(hardware, PbusPoint::new(selector, path))
            })
            .expect("each memory holds its block's window");
            // One read of one word, a nine-bit result.
            let accesses = log.accesses();
            assert_eq!(accesses.len(), 1, "{selector:?} {path:?}");
            assert!(result < 1 << 9, "{selector:?} {path:?}");
            results.push(((selector, path), result));
        }
    }
    // The fifth selector answers both paths from one window.
    let fifth: std::vec::Vec<u16> = results
        .iter()
        .filter(|((selector, _), _)| *selector == Selector::RftxB)
        .map(|(_, result)| *result)
        .collect();
    assert_eq!(fifth.len(), 2);
    assert_eq!(fifth[0], fifth[1]);
    // The other points, and the fifth once, read eleven different results.
    let mut distinct: std::vec::Vec<u16> = results
        .iter()
        .filter(|((selector, path), _)| *selector != Selector::RftxB || *path == PbusPath::First)
        .map(|(_, result)| *result)
        .collect();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), 11, "{results:?}");
}

#[test]
fn a_jump_at_any_sample_leaves_a_force_test_done_with_the_same_accesses() {
    // At every sample in turn the counter jumps 100 µs, past the wait's
    // 20 µs, and the device answers at the next sample: the wait begins
    // after the publication, so it ends done.
    let command = ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0);
    let forced = |counter: &Jumping| {
        let mut log = JournalLog::new(PbusAnswers::Idle(HostIdle::AtFirstRead));
        let forced = on_journal(&mut log, |hardware| {
            force_test(hardware, command, counter.settle())
        });
        (forced, log.accesses())
    };
    let reference = Jumping::default();
    let (done, accesses) = forced(&reference);
    assert_eq!(done, Ok(()));
    for at in 1..=reference.samples() {
        assert_eq!(forced(&Jumping::at(at)), (done, accesses.clone()), "{at}");
    }
}
