//! The force test on the journal of register accesses: its endings, and
//! the old start-and-observe form's accesses against the whole transaction
//! over the same answers.

use oer_portable_mmio::journal::{JournalLog, compare_runs};
use oer_portable_settle::{Settle, SettleLimit, Unsettled};
use oer_portable_time::Duration;
use oer_portable_time_virtual::VirtualCounter;

use super::{Fault, ForceTest, PbusPath, PbusPoint, Selector, force_test};
use crate::radio::phy::registers::journal::{
    HostIdle, PbusAnswers, PbusEnd, RadioMemories, with_hardware,
};

/// The window of the tests: twenty attempts on a counter a microsecond a
/// sample.
const WINDOW: u32 = 20;

fn settle(counter: &VirtualCounter) -> Settle<'_, VirtualCounter> {
    const LIMIT: SettleLimit = match SettleLimit::new(Duration::from_micros(WINDOW as u64)) {
        Some(limit) => limit,
        None => panic!("the test window is within the settle bound"),
    };
    Settle::new(LIMIT, counter)
}

/// Every point the bus names, and a value wider than the value field, whose
/// high bits take the path.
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
            crate::radio::phy::registers::journal::JournalPlacement<'_, PbusAnswers>,
        >,
    ) -> R,
) -> R {
    let memories = RadioMemories::new(log, 0);
    with_hardware(log, memories, force).expect("each memory holds its block's window")
}

/// Today's form, as `force_pbus_direct` of the PHY crate runs it: the
/// start, then a settle of observations, the clear after the idle one.
fn old_form(
    hardware: &mut crate::radio::domain::PhyHardware<
        '_,
        impl crate::radio::phy::registers::RadioPlacement,
    >,
    command: ForceTest,
    counter: &VirtualCounter,
) -> bool {
    let selector = u8::try_from(command.point.selector.bits()).expect("a selector is four bits");
    let path = u8::try_from(command.point.path.bits()).expect("a path is two bits");
    super::start_force_test(hardware, selector, path, command.value);
    oer_portable_settle::settle(settle(counter), || {
        oer_chips_family_radio_phy::pbus::try_finish_force_test(&mut super::port(hardware)).ok()
    })
    .is_ok()
}

#[test]
fn a_force_test_ends_done_or_with_its_command_and_its_exhaustion() {
    for idle in HostIdle::every_for(WINDOW) {
        let command = ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::Second), 0x100);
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
                // The window passed after the command: the last observation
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
                        || matches!(idle, HostIdle::AfterEachCommand(reads) if reads >= WINDOW),
                    "{idle:?}"
                );
            }
        }
    }
}

#[test]
fn a_force_test_s_first_observation_is_its_window_s_first_attempt() {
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
    // A device never idle is observed once an attempt of the window: its
    // twenty, and the one after the limit was seen.
    assert_eq!(observations(HostIdle::Never), (false, WINDOW as usize));
    // Busy for all but the last attempt: done at the window's last sample.
    assert_eq!(
        observations(HostIdle::AfterEachCommand(WINDOW - 1)),
        (true, WINDOW as usize)
    );
    assert_eq!(
        observations(HostIdle::AfterEachCommand(WINDOW)),
        (false, WINDOW as usize)
    );
}

#[test]
fn the_whole_transaction_makes_the_old_form_s_accesses() {
    for idle in HostIdle::every_for(WINDOW) {
        for command in commands() {
            let old = core::cell::Cell::new(None);
            let new = core::cell::Cell::new(None);
            let difference = compare_runs(
                PbusAnswers::Idle(idle),
                |log| {
                    let counter = VirtualCounter::new(0, 1);
                    old.set(Some(on_journal(log, |hardware| {
                        old_form(hardware, command, &counter)
                    })));
                },
                |log| {
                    let counter = VirtualCounter::new(0, 1);
                    new.set(Some(on_journal(log, |hardware| {
                        force_test(hardware, command, settle(&counter)).is_ok()
                    })));
                },
            );
            assert_eq!(difference, None, "{idle:?} {command:?}");
            assert_eq!(old.get(), new.get(), "{idle:?} {command:?}");
        }
    }
}
