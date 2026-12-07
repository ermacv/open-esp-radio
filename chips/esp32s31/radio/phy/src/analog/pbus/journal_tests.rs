//! The PBUS procedures on the journal of register accesses, over the PBUS,
//! modem and table models: each order against the vendor's, written out as
//! HAL operations on a second journal; the endings each reaches, its record
//! and its bound, read from the models; the table's entries and groups as
//! its memory holds them.

use oer_chips_esp32s31_hal::radio::{
    domain::PhyHardware,
    phy::{
        agc,
        devices::{PbusScript, PhyDevices, WifiBaseband},
        memory::{PbusMemoryGroupBoundary, configure_pbus_memory_group_boundary},
        pbus::{configure_force_txrx, force_test, port},
        registers::journal::{HostIdle, JournalPlacement, RadioMemories, with_hardware},
    },
};
use oer_chips_esp32s31_hal::types::PhyForceTxRxPhase;
use oer_chips_family_radio_phy::pbus::{PbusAccess, PbusContext};
use oer_portable_time_virtual::VirtualCounter;
use oer_tools_test_journal::{AsWritten, JournalLog, compare_runs};
use std::vec::Vec;

use super::{
    CLEAR, FORCE_TEST_BOUND, FORCE_TXRX_BOUND, ForceTest, ForceTxRx, PBUS_CLEAR_BOUND, PbusPath,
    PbusPoint, Selector, force, force_txrx, pbus_clear,
};
use crate::{
    RomShortDelay,
    fault::PhyFault,
    journal_runs::{Mark, Marking, poll, settle},
    record::{PhyRecord, Transaction, WaitSite},
};

/// The observation settle's bound, on a counter a microsecond a sample.
const OBSERVATION_BOUND: oer_portable_time::Duration = oer_portable_time::Duration::from_micros(20);

/// The settle's last read after its command: a microsecond past its bound
/// (the command's write and the first sample take no time, the first read
/// follows the second sample, the read after the sample that sees the
/// bound is the last).
const LAST_READ: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(OBSERVATION_BOUND.as_micros() + 1);

/// A host busy a microsecond past the last read: the wait runs out.
const PAST_LAST_READ: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(LAST_READ.as_micros() + 1);

/// Each settle's last sample, past its limit, on a counter a microsecond a
/// sample.
const SAMPLE_PAST: u64 = 1;

type Devices = PhyDevices<AsWritten>;
type Hardware<'h, 'a, M> = PhyHardware<'h, JournalPlacement<'a, Devices, M>>;

/// The models: PBUS as `script` says, the Wi-Fi baseband as `baseband`.
fn devices(script: PbusScript, baseband: WifiBaseband) -> Devices {
    PhyDevices::new(script, baseband, AsWritten)
}

/// `body` over the chip's blocks on `log`, a counter a microsecond a
/// sample: what it returned and the microseconds the counter moved.
fn timed<T>(
    log: &mut JournalLog<Devices>,
    body: impl FnOnce(&VirtualCounter, &mut Hardware<'_, '_, oer_tools_test_journal::Unmarked>) -> T,
) -> (T, u32) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let counter = log.time();
    let result = with_hardware(log, memories, |hardware| body(counter, hardware))
        .expect("each memory holds its block's window");
    (result, counter.now())
}

/// `body` over the chip's blocks on `log`, its settles marked.
fn marked<T>(
    log: &mut JournalLog<Devices, Mark>,
    body: impl FnOnce(
        &Marking<'_, Devices>,
        &JournalLog<Devices, Mark>,
        &mut Hardware<'_, '_, Mark>,
    ) -> T,
) -> T {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let counter = Marking::new(log);
    with_hardware(log, memories, |hardware| body(&counter, log, hardware))
        .expect("each memory holds its block's window")
}

/// What a run of the clear ended in: its result, its record, its journal
/// with the models after it, and the microseconds its counter moved.
struct Run {
    cleared: Result<(), PhyFault>,
    record: PhyRecord,
    log: JournalLog<Devices>,
    micros: u32,
}

/// The clear over PBUS as `script` says, the Wi-Fi baseband as `baseband`.
fn clear(script: PbusScript, baseband: WifiBaseband) -> Run {
    let mut log = JournalLog::new(devices(script, baseband));
    let mut record = PhyRecord::Clean;
    let (cleared, micros) = timed(&mut log, |counter, hardware| {
        pbus_clear::<RomShortDelay, _>(counter, hardware, &mut record, WaitSite::WakePbusClear)
    });
    Run {
        cleared,
        record,
        log,
        micros,
    }
}

#[test]
fn the_clear_ends_done_with_or_without_its_pulse_or_at_the_test_that_ran_out() {
    for baseband in [WifiBaseband::Disabled, WifiBaseband::Enabled] {
        for idle in HostIdle::every_for(OBSERVATION_BOUND) {
            let run = clear(PbusScript::Idle(idle), baseband);
            let pbus = &run.log.answers().fe.pbus;
            match run.cleared {
                Ok(()) => {
                    // Done: all twelve published and closed, the last idle,
                    // nothing recorded.
                    assert_eq!(pbus.commands(), CLEAR.len(), "{idle:?}");
                    assert!(!pbus.open(), "{idle:?}");
                    assert_eq!(pbus.busy_at_last_read(), Some(false), "{idle:?}");
                    assert_eq!(run.record, PhyRecord::Clean, "{idle:?}");
                }
                Err(fault) => {
                    // The first force test ran out: one command, left open,
                    // its last observation busy, the command recorded.
                    assert_eq!(fault, PhyFault::Pbus);
                    assert_eq!(pbus.commands(), 1, "{idle:?}");
                    assert!(pbus.open(), "{idle:?}");
                    assert_eq!(pbus.busy_at_last_read(), Some(true), "{idle:?}");
                    assert_eq!(run.record.count(), 1);
                    assert_eq!(
                        run.record.last().map(|last| last.transaction),
                        CLEAR.first().map(|&command| Transaction::Pbus(command))
                    );
                }
            }
        }
    }
}

/// The clear as complete rev0 ROM `phy_pbus_clear_reg` (0x2f824572, size
/// 0x90) runs it, as HAL operations: the debug mode, the twelve force
/// tests each in its 20 µs observation, the work mode, and with the Wi-Fi
/// baseband enabled the pulse between its 1 µs and 2 µs delays.
fn the_rom_s_clear(
    counter: &Marking<'_, Devices>,
    log: &JournalLog<Devices, Mark>,
    hardware: &mut Hardware<'_, '_, Mark>,
    baseband: WifiBaseband,
) {
    use PbusPath::{First, Second};
    use Selector::{Bb, DcoA, DcoB, Rfrx, RftxA, RftxB};
    log.label("phy_pbus_clear_reg: debug mode");
    let mut bus = port(hardware);
    bus.set_work_mode(false);
    bus.set_debug_mode(true);
    for (label, selector, path, value) in [
        ("force test 1 of 12: RFTX A, first path, 0", RftxA, First, 0),
        (
            "force test 2 of 12: RFTX A, second path, 0",
            RftxA,
            Second,
            0,
        ),
        ("force test 3 of 12: RFTX B, first path, 0", RftxB, First, 0),
        (
            "force test 4 of 12: RFTX B, second path, 0",
            RftxB,
            Second,
            0,
        ),
        ("force test 5 of 12: RFRX, first path, 0", Rfrx, First, 0),
        ("force test 6 of 12: RFRX, second path, 0", Rfrx, Second, 0),
        ("force test 7 of 12: BB, first path, 0", Bb, First, 0),
        ("force test 8 of 12: BB, second path, 0", Bb, Second, 0),
        (
            "force test 9 of 12: DCO A, first path, 0x100",
            DcoA,
            First,
            0x100,
        ),
        (
            "force test 10 of 12: DCO B, first path, 0x100",
            DcoB,
            First,
            0x100,
        ),
        (
            "force test 11 of 12: DCO A, second path, 0x100",
            DcoA,
            Second,
            0x100,
        ),
        (
            "force test 12 of 12: DCO B, second path, 0x100",
            DcoB,
            Second,
            0x100,
        ),
    ] {
        log.label(label);
        force_test(
            hardware,
            ForceTest::new(PbusPoint::new(selector, path), value),
            poll(counter, 20),
        )
        .expect("the force test ends idle");
    }
    log.label("phy_pbus_clear_reg: work mode");
    let mut bus = port(hardware);
    bus.set_debug_mode(false);
    bus.set_work_mode(true);
    let _ = bus.wifi_baseband_enabled();
    if baseband == WifiBaseband::Enabled {
        log.label("phy_pbus_clear_reg: the work mode's pulse");
        settle(counter, 1);
        agc::configure_pbus_work_mode_pulse(hardware);
        settle(counter, 2);
        agc::clear_pbus_work_mode_pulse(hardware);
    }
}

#[test]
fn the_clear_runs_the_rom_s_debug_mode_twelve_force_tests_and_work_mode() {
    for baseband in [WifiBaseband::Disabled, WifiBaseband::Enabled] {
        for idle in [
            HostIdle::AtFirstRead,
            HostIdle::AfterEachCommand(oer_portable_time::Duration::from_micros(5)),
        ] {
            let difference = compare_runs(
                || devices(PbusScript::Idle(idle), baseband),
                |log| {
                    marked(log, |counter, _, hardware| {
                        let mut record = PhyRecord::Clean;
                        pbus_clear::<RomShortDelay, _>(
                            counter,
                            hardware,
                            &mut record,
                            WaitSite::WakePbusClear,
                        )
                    })
                    .expect("the clear ends done");
                },
                |log| {
                    marked(log, |counter, log, hardware| {
                        the_rom_s_clear(counter, log, hardware, baseband);
                    });
                },
            );
            assert_eq!(difference, None, "{baseband:?} {idle:?}");
        }
    }
}

#[test]
fn the_clear_stops_at_the_force_test_that_runs_out_and_records_it() {
    for (stuck, &command) in CLEAR.iter().enumerate() {
        let run = clear(PbusScript::StuckFrom(stuck), WifiBaseband::Enabled);
        assert_eq!(run.cleared, Err(PhyFault::Pbus), "{stuck}");
        assert_eq!(run.log.answers().fe.pbus.commands(), stuck + 1, "{stuck}");
        assert!(run.log.answers().fe.pbus.open(), "{stuck}");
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
    // read, 21 µs after its command, and the pulse's settles.
    let longest = clear(
        PbusScript::Idle(HostIdle::AfterEachCommand(LAST_READ)),
        WifiBaseband::Enabled,
    );
    assert_eq!(longest.cleared, Ok(()));
    // Twelve waits and two settles, each past its limit by its last sample.
    assert!(
        u64::from(longest.micros) <= PBUS_CLEAR_BOUND.as_micros() + 14 * SAMPLE_PAST,
        "{} µs",
        longest.micros
    );
    // A microsecond more in each force test runs the first out.
    let out = clear(
        PbusScript::Idle(HostIdle::AfterEachCommand(PAST_LAST_READ)),
        WifiBaseband::Enabled,
    );
    assert_eq!(out.cleared, Err(PhyFault::Pbus));
}

#[test]
fn a_force_test_waits_at_most_its_bound_and_records_its_command() {
    let command = CLEAR[0];
    let run = |idle| {
        let mut log = JournalLog::new(devices(PbusScript::Idle(idle), WifiBaseband::Enabled));
        let mut record = PhyRecord::Clean;
        let (forced, micros) = timed(&mut log, |counter, hardware| {
            force(counter, hardware, command, &mut record, WaitSite::RxGain)
        });
        (forced, record, micros)
    };
    let (forced, record, micros) = run(HostIdle::AfterEachCommand(LAST_READ));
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
    // Complete rev0 ROM `phy_force_txrx_off` (0x2f827bb0, size 0x66): two
    // replacements of bits 11:8, each followed by a 1 µs delay; the force
    // writes the enable's phases, the release the disable's.
    for (force, phases) in [
        (
            ForceTxRx::Hold,
            [
                PhyForceTxRxPhase::EnableInitialPhase,
                PhyForceTxRxPhase::EnableFinalPhase,
            ],
        ),
        (
            ForceTxRx::Release,
            [
                PhyForceTxRxPhase::DisableInitialPhase,
                PhyForceTxRxPhase::DisableFinalPhase,
            ],
        ),
    ] {
        let script = PbusScript::Idle(HostIdle::AtFirstRead);
        let difference = compare_runs(
            || devices(script, WifiBaseband::Enabled),
            |log| {
                marked(log, |counter, _, hardware| {
                    force_txrx::<RomShortDelay, _>(counter, hardware, force);
                });
            },
            |log| {
                marked(log, |counter, _, hardware| {
                    for phase in phases {
                        configure_force_txrx(hardware, phase);
                        settle(counter, 1);
                    }
                });
            },
        );
        assert_eq!(difference, None, "{force:?}");
        let mut log = JournalLog::new(devices(script, WifiBaseband::Enabled));
        let ((), micros) = timed(&mut log, |counter, hardware| {
            force_txrx::<RomShortDelay, _>(counter, hardware, force);
        });
        assert!(u64::from(micros) <= FORCE_TXRX_BOUND.as_micros() + 2 * SAMPLE_PAST);
    }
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

/// The groups of complete rev0 ROM `phy_set_pbus_mem`: each group's
/// number, first and last entry, of 8, 5, 8, 5, 3 and 1 entries twice,
/// laid one after another from entry 0.
///
/// SOURCE: ROM_REV0_PHY_SET_PBUS_MEM.
const GROUPS: [(u8, u8, u8); 12] = [
    (0, 0, 7),
    (1, 8, 12),
    (2, 13, 20),
    (3, 21, 25),
    (4, 26, 28),
    (5, 29, 29),
    (6, 30, 37),
    (7, 38, 42),
    (8, 43, 50),
    (9, 51, 55),
    (10, 56, 58),
    (11, 59, 59),
];

/// The table's programming with `parameters` over fresh models: its
/// journal, the table memory's model after it.
fn table(parameters: super::memory::PhyPbusMemoryParameters) -> JournalLog<Devices> {
    let mut log = JournalLog::new(devices(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
    ));
    timed(&mut log, |_, hardware| {
        super::memory::pbus_memory(hardware, parameters);
    });
    log
}

const NO_PARAMETERS: super::memory::PhyPbusMemoryParameters =
    super::memory::PhyPbusMemoryParameters {
        parameter_002: 0,
        parameter_014: 0,
    };

#[test]
fn the_table_stores_sixty_entries_in_the_rom_s_twelve_groups() {
    let log = table(NO_PARAMETERS);
    let devices = log.answers();
    // Entries 0 to 59 stored, no other.
    for (index, entry) in devices.fe.pbus_table.entries().iter().enumerate() {
        assert_eq!(entry.is_some(), index < 60, "{index}");
    }
    let groups: Vec<(u8, u8)> = GROUPS
        .iter()
        .map(|&(_, first, last)| (first, last))
        .collect();
    assert_eq!(devices.fe.pbus_table.groups().to_vec(), groups);
}

#[test]
fn the_table_programs_its_sixty_entries_by_index_each_group_s_boundary_at_its_first() {
    use oer_chips_esp32s31_hal::radio::phy::memory::{
        PbusMemoryCommand, program_pbus_memory_entry,
    };
    let parameters = super::memory::PhyPbusMemoryParameters {
        parameter_002: 0x5a,
        parameter_014: 0xa5,
    };
    // The data words as the table's memory holds them after the procedure:
    // their content is the parameters' test's; here they only fill the
    // expectation's entries.
    let stored = table(parameters).answers().fe.pbus_table.entries();
    let difference = compare_runs(
        || {
            devices(
                PbusScript::Idle(HostIdle::AtFirstRead),
                WifiBaseband::Enabled,
            )
        },
        |log| {
            marked(log, |_, _, hardware| {
                super::memory::pbus_memory(hardware, parameters);
            });
        },
        |log| {
            marked(log, |_, log, hardware| {
                // SOURCE: ROM_REV0_PHY_SET_PBUS_MEM, ROM_REV0_PHY_WRITE_PBUS_MEM:
                // entries 0 to 59 in the order of their index, each group's
                // boundary at its first entry, the command `0x200 | index`.
                log.label("phy_set_pbus_mem: sixty entries by index");
                for index in 0..60u8 {
                    let boundary = GROUPS.iter().find(|&&(_, first, _)| first == index).map(
                        |&(group, first, last)| {
                            PbusMemoryGroupBoundary::new(group, first, last)
                                .expect("a group of the twelve")
                        },
                    );
                    let data = stored[usize::from(index)].expect("the procedure stored the entry");
                    let command =
                        PbusMemoryCommand::new(0x200 | u16::from(index)).expect("ten bits");
                    program_pbus_memory_entry(hardware, boundary, data, command);
                }
            });
        },
    );
    assert_eq!(difference, None);
}

#[test]
fn each_parameter_changes_its_own_words_and_no_other() {
    let words = |parameters| -> Vec<Option<u32>> {
        table(parameters).answers().fe.pbus_table.entries().to_vec()
    };
    let base = words(NO_PARAMETERS);
    // Each group's first entry, as the table's memory holds its groups.
    let firsts: Vec<usize> = table(NO_PARAMETERS)
        .answers()
        .fe
        .pbus_table
        .groups()
        .iter()
        .map(|&(first, _)| usize::from(first))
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
fn the_restore_writes_the_rom_s_twelve_group_boundaries() {
    // Current libphy `phy_wakeup_init` calls `phy_set_pbus_reg`, which
    // restores the boundaries cold `phy_set_pbus_mem` packed: the twelve
    // groups, in their order.
    let difference = compare_runs(
        || {
            devices(
                PbusScript::Idle(HostIdle::AtFirstRead),
                WifiBaseband::Enabled,
            )
        },
        |log| {
            marked(log, |_, _, hardware| {
                super::memory::pbus_boundary_restore(hardware);
            });
        },
        |log| {
            marked(log, |_, _, hardware| {
                for (group, first, last) in GROUPS {
                    configure_pbus_memory_group_boundary(
                        hardware,
                        PbusMemoryGroupBoundary::new(group, first, last)
                            .expect("a group of the twelve"),
                    );
                }
            });
        },
    );
    assert_eq!(difference, None);
}

/// A parent of the test: its inputs name the ending and the command.
struct Parent(ForceTest);

impl super::ParentForceTest for Parent {
    type Completion = Result<ForceTest, ForceTest>;

    fn command(&self) -> ForceTest {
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
        let mut log = JournalLog::new(devices(PbusScript::Idle(idle), WifiBaseband::Enabled));
        let mut record = PhyRecord::Clean;
        let (completion, _) = timed(&mut log, |counter, hardware| {
            super::force_for_parent(
                counter,
                hardware,
                Parent(command),
                &mut record,
                WaitSite::TxIq,
            )
        });
        let pbus = &log.answers().fe.pbus;
        (completion, record, (pbus.commands(), pbus.open()))
    };
    // Idle: the command published and closed, the parent's completed input.
    let (completion, record, end) = run(HostIdle::AfterEachCommand(LAST_READ));
    assert_eq!(completion, Ok(command));
    assert_eq!(record, PhyRecord::Clean);
    assert_eq!(end, (1, false));
    // Never idle: the command left open, recorded at the parent's site, the
    // parent's timed-out input.
    let (completion, record, end) = run(HostIdle::Never);
    assert_eq!(completion, Err(command));
    assert_eq!(
        record.last().map(|last| (last.site, last.transaction)),
        Some((WaitSite::TxIq, Transaction::Pbus(command)))
    );
    assert_eq!(end, (1, true));
}
