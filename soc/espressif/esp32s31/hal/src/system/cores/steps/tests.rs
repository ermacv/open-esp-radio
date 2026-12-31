//! Each step against the atoms it is made of, in their order: both over the journal of the words
//! and over one script of what the hardware reports. No test names an address.

use std::cell::RefCell;
use std::collections::VecDeque;

use oer_portable_machine_mmio::hook::Hooked;
use oer_portable_machine_model::{
    Answers, BlockFacts, BlockWords, JournalLog, Read, Region, Write,
};
use oer_soc_espressif_esp32s31_pac::{hp_system::hp_cpu_corestalled_st, instances};
use oer_soc_espressif_esp32s31_testing_models::{facts, regions};

use super::{
    BOOT_HART, CoreControlRegisters, CoreState, Hart, Polls, STALL_POLLS, SecondaryHart, Stopped,
    Unconfirmed,
};
use crate::system::cores::tests::launch::entry;

const SECOND: SecondaryHart = {
    let [hart] = Hart::SECONDARIES;
    hart
};

/// What the status reads, one after the other, of whichever hart is asked. A read behind the last
/// fails the test.
struct Script(RefCell<VecDeque<bool>>);

impl Answers for Script {
    fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
        facts::of(region)
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        let at = usize::try_from(read.offset.get()).expect("an offset fits");
        if read.region == regions::hp_sys::REGION && at == hp_cpu_corestalled_st::OFFSET {
            let is_stalled = self
                .0
                .borrow_mut()
                .pop_front()
                .expect("a read of the script");
            block.set(read.offset, if is_stalled { u32::MAX } else { 0 });
        }
    }

    fn written(&self, _: &mut BlockWords<'_>, _: &Write) {}
}

type Log = JournalLog<Script>;
type Words<'a> = CoreControlRegisters<
    Hooked<'a, Log, instances::Pmu>,
    Hooked<'a, Log, instances::HpSys>,
    Hooked<'a, Log, instances::HpSysClkrst>,
    Hooked<'a, Log, instances::LpAonClkrst>,
    Hooked<'a, Log, instances::LpSys>,
>;

/// What `step` answers over words of zeros, with `reports` as the status, and all that it did; what
/// it left unread of them is none of it.
fn done<T>(reports: &[bool], step: impl FnOnce(&mut Words<'_>) -> T) -> (T, Log) {
    let log = Log::new(Script(RefCell::new(reports.iter().copied().collect())));
    log.fill(0);
    let answer = step(&mut CoreControlRegisters::hooked(&log));
    (answer, log)
}

/// `step` answers `answer` and does what `atoms` do, in their order.
#[track_caller]
fn is_made_of<T: PartialEq + core::fmt::Debug>(
    reports: &[bool],
    answer: T,
    step: impl FnOnce(&mut Words<'_>) -> T,
    atoms: impl FnOnce(&mut Words<'_>),
) {
    let (answered, ours) = done(reports, step);
    let ((), expected) = done(reports, atoms);
    assert_eq!(answered, answer);
    assert!(!expected.entries().is_empty());
    assert_eq!(ours.entries(), expected.entries());
}

#[test]
fn the_boot_stalls_and_holds_the_second_hart_before_it_clears_its_entry() {
    is_made_of(
        &[],
        (),
        |words| words.contain_secondaries(),
        |words| {
            words.request_stall(SECOND.hart());
            words.hold(SECOND);
            words.clear_boot_address(SECOND);
        },
    );
}

#[test]
fn a_release_confirms_the_run_and_writes_the_boot_word_last() {
    // What is asked behind the reset, which took it down: here a stall request of the other hart.
    let ours = Log::new(Script(RefCell::new(VecDeque::from([true, false]))));
    ours.fill(0);
    let answer = Words::hooked(&ours).release_into(SECOND, entry(), Polls::new(3), || {
        Words::hooked(&ours).request_stall(BOOT_HART);
    });
    assert_eq!(answer, Ok(()));
    let ((), expected) = done(&[true, false], |words| {
        words.request_run(SECOND.hart());
        words.order_accesses();
        assert!(words.is_stalled(SECOND.hart()));
        assert!(!words.is_stalled(SECOND.hart()));
        words.order_accesses();
        words.enable_cpu_clock(SECOND);
        words.enable_clic_clock(SECOND);
        words.release_reset(SECOND);
        words.request_stall(BOOT_HART);
        words.order_accesses();
        words.set_boot_address(SECOND, entry());
        words.order_accesses();
    });
    assert_eq!(ours.entries(), expected.entries());
}

#[test]
fn an_unconfirmed_run_writes_no_clock_reset_or_boot_word() {
    is_made_of(
        &[true; 3],
        Err(Unconfirmed),
        |words| {
            words.release_into(SECOND, entry(), Polls::new(3), || {
                panic!("the hart has no clock")
            })
        },
        |words| {
            words.request_run(SECOND.hart());
            words.order_accesses();
            for _ in 0..3 {
                assert!(words.is_stalled(SECOND.hart()));
            }
        },
    );
}

#[test]
fn a_retired_boot_word_is_zero_behind_a_fence() {
    is_made_of(
        &[],
        (),
        |words| words.retire_boot_address(SECOND),
        |words| {
            words.clear_boot_address(SECOND);
            words.order_accesses();
        },
    );
}

#[test]
fn a_stall_is_confirmed_by_the_last_allowed_read_and_only_that_is_fenced() {
    let stalled = |reads: usize, is_confirmed: bool| {
        move |words: &mut Words<'_>| {
            words.request_stall(SECOND.hart());
            words.order_accesses();
            for _ in 0..reads {
                words.is_stalled(SECOND.hart());
            }
            if is_confirmed {
                words.order_accesses();
            }
        }
    };
    let stall = |polls| move |words: &mut Words<'_>| words.stall(SECOND.hart(), Polls::new(polls));
    is_made_of(&[false, false, true], Ok(()), stall(3), stalled(3, true));
    // No fourth read, though it would have confirmed.
    is_made_of(
        &[false, false, false, true],
        Err(Unconfirmed),
        stall(3),
        stalled(3, false),
    );
    is_made_of(&[], Err(Unconfirmed), stall(0), stalled(0, false));
    let polls = usize::try_from(STALL_POLLS.0).expect("it fits");
    is_made_of(
        &std::vec![false; polls],
        Err(Unconfirmed),
        stall(STALL_POLLS.0),
        stalled(polls, false),
    );
}

#[test]
fn a_run_waits_for_the_status_to_fall() {
    is_made_of(
        &[true, false],
        Ok(()),
        |words| words.run(SECOND.hart(), Polls::new(2)),
        |words| {
            words.request_run(SECOND.hart());
            words.order_accesses();
            words.is_stalled(SECOND.hart());
            words.is_stalled(SECOND.hart());
            words.order_accesses();
        },
    );
}

/// A hart that is held is not asked whether it stands stalled: the script has no report for it.
#[test]
fn a_hart_s_state_is_held_first_and_stalled_only_then() {
    let held = |words: &mut Words<'_>| {
        words.hold(SECOND);
        words.state(SECOND)
    };
    assert_eq!(done(&[], held).0, CoreState::Held);
    for (is_stalled, state) in [(true, CoreState::Stalled), (false, CoreState::Released)] {
        assert_eq!(done(&[is_stalled], |words| words.state(SECOND)).0, state);
    }
}

#[test]
fn a_parked_hart_is_asked_to_stall_and_held_with_no_confirmation() {
    is_made_of(
        &[],
        (),
        |words| words.park(SECOND),
        |words| {
            words.request_stall(SECOND.hart());
            words.hold(SECOND);
        },
    );
}

#[test]
fn a_stop_leaves_its_own_hart_alone_and_does_not_stall_one_that_is_held() {
    let stop = |this| move |words: &mut Words<'_>| words.stop_others(this, Polls::new(2));
    is_made_of(
        &[false, true],
        Ok([Some(Stopped::Stalled), None]),
        stop(SECOND.hart()),
        |words| {
            words.held(BOOT_HART);
            words.request_stall(BOOT_HART);
            words.order_accesses();
            words.is_stalled(BOOT_HART);
            words.is_stalled(BOOT_HART);
            words.order_accesses();
        },
    );
    let held = |words: &mut Words<'_>| {
        words.hold(SECOND);
        words.stop_others(BOOT_HART, Polls::new(2))
    };
    is_made_of(&[], Ok([None, Some(Stopped::Held)]), held, |words| {
        words.hold(SECOND);
        words.held(SECOND.hart());
    });
    is_made_of(&[false; 2], Err(Unconfirmed), stop(BOOT_HART), |words| {
        words.held(SECOND.hart());
        words.request_stall(SECOND.hart());
        words.order_accesses();
        words.is_stalled(SECOND.hart());
        words.is_stalled(SECOND.hart());
    });
}

/// The boot hart runs again behind its pulse: its stall would outlive the system's reset.
#[test]
fn a_reset_clears_the_entry_before_the_other_hart_s_pulse_from_either_hart() {
    is_made_of(
        &[],
        (),
        |words| words.prepare_reset(BOOT_HART),
        |words| {
            words.clear_boot_address(SECOND);
            words.reset_core(SECOND.hart());
            words.request_stall(SECOND.hart());
        },
    );
    is_made_of(
        &[],
        (),
        |words| words.prepare_reset(SECOND.hart()),
        |words| {
            words.clear_boot_address(SECOND);
            words.reset_core(BOOT_HART);
            words.request_run(BOOT_HART);
        },
    );
    // A path without a hart selects no peer.
    is_made_of(
        &[],
        (),
        |words| words.clear_boot_addresses(),
        |words| words.clear_boot_address(SECOND),
    );
}
