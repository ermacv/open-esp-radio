//! The PBUS procedures on the journal of register accesses, over the PBUS,
//! modem and table models: each order against the vendor's, written out as
//! HAL operations on a second journal; the endings each reaches, its record
//! and its bound, read from the models; the table's entries and groups as
//! its memory holds them.

use crate::analog::pbus::force_test;
use oer_ip_espressif_fe_block::pbus::SidesForce;
use oer_ip_espressif_fe_block::pbus_memory::{PbusMemoryGroupBoundary, PbusMemoryWord};
use oer_ip_espressif_fe_block::registers::dictionaries::SideForce;
use oer_ip_espressif_fe_block::registers::{mode::WorkModeEnable, pbus_command::DebugModeEnable};
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{JournalLog, Place, RunInstant, Unmarked, compare_runs};
use oer_portable_time_values::Duration;
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_hal::radio::owner::SensedHardware;
use oer_soc_espressif_esp32s31_hal::radio::phy::pbus;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_hal::radio::places::journal::JournalPlaces;
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::regions;
use std::vec::Vec;

use super::{CLEAR, ForceTxRx, force, force_txrx, pbus_clear};
use crate::{
    fault::PhyFault,
    journal_runs::{RunCounter, poll, settle},
    record::{PhyRecord, Transaction, WaitSite},
};
use oer_ip_espressif_fe_block::{
    pbus::{ForceTest, PbusPoint},
    registers::pbus_command::{Path as PbusPath, Selector},
};

/// The observation settle's bound, on a counter a microsecond a sample.
const OBSERVATION_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(20);

/// The settle's last read after its command: a microsecond past its bound
/// (the command's write and the first sample take no time, the first read
/// follows the second sample, the read after the sample that sees the
/// bound is the last).
const LAST_READ: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(OBSERVATION_BOUND.as_micros() + 1);

/// A host busy a microsecond past the last read: the wait runs out.
const PAST_LAST_READ: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(LAST_READ.as_micros() + 1);

/// Each settle's last sample, past its limit, on a counter a microsecond a
/// sample.
const SAMPLE_PAST: u64 = 1;

type Devices = PhyDevices<FromFacts>;
type Hardware<'h, 'a, M> = SensedHardware<
    'h,
    JournalPlaces<'a, Devices, M>,
    oer_soc_espressif_esp32s31_hal::radio::domain::WithCalibration,
>;

/// The models: PBUS as `script` says, the Wi-Fi baseband as `baseband`.
fn devices(script: PbusScript, baseband: WifiBaseband) -> Devices {
    PhyDevices::new(script, baseband, FromFacts)
}

/// `body` over the chip's blocks on `log`, a counter a microsecond a
/// sample: what it returned and when it ended.
fn timed<T>(
    log: &mut JournalLog<Devices>,
    body: impl FnOnce(
        &JournalLog<Devices>,
        &mut Hardware<'_, '_, oer_portable_machine_model::Unmarked>,
    ) -> T,
) -> (T, RunInstant) {
    let log = &*log;
    let result = with_sensed_hardware(log, |hardware| body(log, hardware));
    (result, log.time().now())
}

/// `body` over the chip's blocks on `log`, on the run's counter.
fn journalled<T>(
    log: &mut JournalLog<Devices>,
    body: impl FnOnce(
        &RunCounter<'_, Devices>,
        &JournalLog<Devices>,
        &mut Hardware<'_, '_, Unmarked>,
    ) -> T,
) -> T {
    let log = &*log;
    let counter = RunCounter::new(log);
    with_sensed_hardware(log, |hardware| body(&counter, log, hardware))
}

/// What a run of the clear ended in: its result, its record, its journal
/// with the models after it.
struct Run {
    cleared: Result<(), PhyFault>,
    record: PhyRecord,
    log: JournalLog<Devices>,
}

/// The clear over PBUS as `script` says, the Wi-Fi baseband as `baseband`.
fn clear(script: PbusScript, baseband: WifiBaseband) -> Run {
    let mut log = JournalLog::new(devices(script, baseband));
    let mut record = PhyRecord::CLEAN;
    let (cleared, _) = timed(&mut log, |counter, hardware| {
        pbus_clear::<_>(counter, hardware, &mut record, WaitSite::WakePbusClear)
    });
    Run {
        cleared,
        record,
        log,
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
                    assert_eq!(run.record, PhyRecord::CLEAN, "{idle:?}");
                }
                Err(fault) => {
                    // The first force test ran out: one command, withdrawn,
                    // its last observation busy, the command recorded.
                    assert_eq!(fault, PhyFault);
                    assert_eq!(
                        run.record.last_cause(),
                        Some((WaitSite::WakePbusClear, crate::record::Cause::Pbus))
                    );
                    assert_eq!(pbus.commands(), 1, "{idle:?}");
                    assert!(!pbus.open(), "{idle:?}");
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
    counter: &RunCounter<'_, Devices>,
    log: &JournalLog<Devices>,
    hardware: &mut Hardware<'_, '_, Unmarked>,
    baseband: WifiBaseband,
) {
    use PbusPath::{First, Second};
    use Selector::{Bb, DcoA, DcoB, Rfrx, RftxA, RftxB};
    log.label("phy_pbus_clear_reg: debug mode");
    let mut bus = pbus(hardware);
    bus.set_work_mode(WorkModeEnable::Disabled);
    bus.set_debug_mode(DebugModeEnable::Enabled);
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
            poll(counter, Duration::from_micros(20)),
        )
        .expect("the force test ends idle");
    }
    log.label("phy_pbus_clear_reg: work mode");
    let mut bus = pbus(hardware);
    bus.set_debug_mode(DebugModeEnable::Disabled);
    bus.set_work_mode(WorkModeEnable::Enabled);
    let _ = oer_soc_espressif_esp32s31_hal::radio::phy::wifi_baseband(hardware);
    if baseband == WifiBaseband::Enabled {
        log.label("phy_pbus_clear_reg: the work mode's pulse");
        settle(counter, Duration::from_micros(1));
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(hardware)
            .configure_pbus_work_mode_pulse();
        settle(counter, Duration::from_micros(2));
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(hardware)
            .clear_pbus_work_mode_pulse();
    }
}

#[test]
fn the_clear_runs_the_rom_s_debug_mode_twelve_force_tests_and_work_mode() {
    for baseband in [WifiBaseband::Disabled, WifiBaseband::Enabled] {
        for idle in [
            HostIdle::AtFirstRead,
            HostIdle::AfterEachCommand(oer_portable_time_values::Duration::from_micros(5)),
        ] {
            let difference = compare_runs(
                || devices(PbusScript::Idle(idle), baseband),
                |log| {
                    journalled(log, |counter, _, hardware| {
                        let mut record = PhyRecord::CLEAN;
                        pbus_clear::<_>(counter, hardware, &mut record, WaitSite::WakePbusClear)
                    })
                    .expect("the clear ends done");
                },
                |log| {
                    journalled(log, |counter, log, hardware| {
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
        assert_eq!(run.cleared, Err(PhyFault), "{stuck}");
        assert_eq!(run.log.answers().fe.pbus.commands(), stuck + 1, "{stuck}");
        assert!(!run.log.answers().fe.pbus.open(), "{stuck}");
        assert_eq!(
            run.record.last().map(|last| (last.site, last.transaction)),
            Some((WaitSite::WakePbusClear, Transaction::Pbus(command))),
            "{stuck}"
        );
    }
}

#[test]
fn a_force_test_of_the_clear_has_until_the_last_read_of_its_wait() {
    // Every force test idle at its wait's last read, 21 µs after its command.
    let longest = clear(
        PbusScript::Idle(HostIdle::AfterEachCommand(LAST_READ)),
        WifiBaseband::Enabled,
    );
    assert_eq!(longest.cleared, Ok(()));
    // A microsecond more in each force test runs the first out.
    let out = clear(
        PbusScript::Idle(HostIdle::AfterEachCommand(PAST_LAST_READ)),
        WifiBaseband::Enabled,
    );
    assert_eq!(out.cleared, Err(PhyFault));
    assert_eq!(
        out.record.last_cause(),
        Some((WaitSite::WakePbusClear, crate::record::Cause::Pbus))
    );
}

#[test]
fn a_force_test_waits_twenty_microseconds_at_most_and_records_its_command() {
    let command = CLEAR[0];
    let run = |idle| {
        let mut log = JournalLog::new(devices(PbusScript::Idle(idle), WifiBaseband::Enabled));
        let mut record = PhyRecord::CLEAN;
        let (forced, ended) = timed(&mut log, |counter, hardware| {
            force(counter, hardware, command, &mut record, WaitSite::RxGain)
        });
        (forced, record, ended)
    };
    let (forced, record, ended) = run(HostIdle::AfterEachCommand(LAST_READ));
    assert_eq!((forced, record), (Ok(()), PhyRecord::CLEAN));
    assert!(ended.as_micros() <= 20 + SAMPLE_PAST, "{ended:?}");
    let (forced, record, ended) = run(HostIdle::Never);
    assert_eq!(forced, Err(PhyFault));
    assert_eq!(
        record.last().map(|last| (last.site, last.transaction)),
        Some((WaitSite::RxGain, Transaction::Pbus(command)))
    );
    assert!(ended.as_micros() <= 20 + SAMPLE_PAST, "{ended:?}");
}

#[test]
fn a_force_and_its_release_write_two_states_each_with_its_settle() {
    // Complete rev0 ROM `phy_force_txrx_off` (0x2f827bb0, size 0x66): two
    // replacements of bits 11:8, each followed by a 1 µs delay; the force
    // holds the transmit side and then both, the release frees them in that order.
    for (force, states) in [
        (
            ForceTxRx::Hold,
            [
                SidesForce {
                    transmit: SideForce::Off,
                    receive: SideForce::Released,
                },
                SidesForce {
                    transmit: SideForce::Off,
                    receive: SideForce::Off,
                },
            ],
        ),
        (
            ForceTxRx::Release,
            [
                SidesForce {
                    transmit: SideForce::Released,
                    receive: SideForce::Off,
                },
                SidesForce {
                    transmit: SideForce::Released,
                    receive: SideForce::Released,
                },
            ],
        ),
    ] {
        let script = PbusScript::Idle(HostIdle::AtFirstRead);
        let difference = compare_runs(
            || devices(script, WifiBaseband::Enabled),
            |log| {
                journalled(log, |counter, _, hardware| {
                    force_txrx::<_>(counter, hardware, force);
                });
            },
            |log| {
                journalled(log, |counter, _, hardware| {
                    for state in states {
                        oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware)
                            .force_sides(state);
                        settle(counter, Duration::from_micros(1));
                    }
                });
            },
        );
        assert_eq!(difference, None, "{force:?}");
    }
}

#[test]
fn the_table_lays_sixty_entries_in_twelve_contiguous_groups() {
    use super::memory::{BOUNDARIES, SLOTS};
    let mut next = 0;
    for boundary in BOUNDARIES {
        let (first, last) = boundary.entries();
        assert_eq!(first.to_u8(), next);
        next = last.to_u8() + 1;
    }
    assert_eq!(usize::from(next), SLOTS.len());
    assert_eq!(SLOTS.len(), 60);
    for (entry, slot) in SLOTS.iter().enumerate() {
        assert_eq!(slot.command.get(), 0x200 + u16::try_from(entry).unwrap());
        let first = BOUNDARIES
            .iter()
            .any(|boundary| boundary.entries().0.get() == entry);
        assert_eq!(slot.boundary.is_some(), first);
    }
}

/// A pair at each depth writes what the vendor's count writes around the
/// pair's body: at the outermost the force before and the release after;
/// nested once nothing before and the force again after; deeper nothing.
#[test]
fn a_pair_writes_what_the_vendor_s_count_writes_at_each_depth() {
    use super::{ForceTxRxDepth, ForceTxRxPair};
    use crate::journal_runs::{PairCall, vendor_count, vendor_force_txrx_off};
    for depth in [
        ForceTxRxDepth::Outermost,
        ForceTxRxDepth::Outermost.nested(),
        ForceTxRxDepth::Outermost.nested().nested(),
    ] {
        let script = PbusScript::Idle(HostIdle::AtFirstRead);
        let difference = compare_runs(
            || devices(script, WifiBaseband::Enabled),
            |log| {
                journalled(log, |counter, _, hardware| {
                    let Ok(()) = crate::scope::within(
                        ForceTxRxPair {
                            counter,
                            registers: hardware,
                            depth,
                        },
                        |_| {
                            settle(counter, Duration::from_micros(7));
                            Ok::<_, core::convert::Infallible>(())
                        },
                    );
                });
            },
            |log| {
                journalled(log, |counter, _, hardware| {
                    let mut count = vendor_count(depth);
                    vendor_force_txrx_off(counter, hardware, &mut count, PairCall::Enter);
                    settle(counter, Duration::from_micros(7));
                    vendor_force_txrx_off(counter, hardware, &mut count, PairCall::Leave);
                });
            },
        );
        assert_eq!(difference, None, "{depth:?}");
    }
    // The depths nest no deeper than three.
    assert_eq!(ForceTxRxDepth::Deeper.nested(), ForceTxRxDepth::Deeper);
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

/// The table's programming over fresh models: its journal, the table
/// memory's model after it.
fn table() -> JournalLog<Devices> {
    let mut log = JournalLog::new(devices(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
    ));
    timed(&mut log, |_, hardware| {
        super::memory::pbus_memory(hardware);
    });
    log
}

#[test]
fn the_table_stores_sixty_entries_in_the_rom_s_twelve_groups() {
    let log = table();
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
    use oer_ip_espressif_fe_block::pbus_memory::PbusMemoryCommand;
    use oer_soc_espressif_esp32s31_hal::radio::phy::pbus_memory;
    let words = WORDS.concat();
    assert_eq!(words.len(), 60);
    let difference = compare_runs(
        || {
            devices(
                PbusScript::Idle(HostIdle::AtFirstRead),
                WifiBaseband::Enabled,
            )
        },
        |log| {
            journalled(log, |_, _, hardware| {
                super::memory::pbus_memory(hardware);
            });
        },
        |log| {
            journalled(log, |_, log, hardware| {
                // SOURCE: ROM_REV0_PHY_SET_PBUS_MEM, ROM_REV0_PHY_WRITE_PBUS_MEM:
                // entries 0 to 59 in the order of their index, each group's
                // boundary at its first entry, the command `0x200 | index`.
                log.label("phy_set_pbus_mem: sixty entries by index");
                for index in 0..60u8 {
                    let boundary = GROUPS.iter().find(|&&(_, first, _)| first == index).map(
                        |&(group, first, last)| {
                            PbusMemoryGroupBoundary::new(
                                oer_portable_values_bounded::Index::try_from_byte(group)
                                    .expect("a group of the twelve"),
                                oer_portable_values_bounded::Index::from_byte(first),
                                oer_portable_values_bounded::Index::from_byte(last),
                            )
                        },
                    );
                    let data = words[usize::from(index)];
                    let command =
                        PbusMemoryCommand::new(0x200 | u16::from(index)).expect("ten bits");
                    let mut memory = pbus_memory(hardware);
                    if let Some(boundary) = boundary {
                        memory.set_group_boundary(boundary);
                    }
                    memory.write_entry(data, command);
                }
            });
        },
    );
    assert_eq!(difference, None);
}

/// The table's sixty words, a group a row. The two of `phy_param` are the first word of groups 0
/// and 6 (`phy_param[2]`, 0xbf) and the third of group 8 (`phy_param[20]`, 1).
///
/// SOURCE: ROM_REV0_PHY_SET_PBUS_MEM. The comparison `registration` holds each to the vendor's.
const WORDS: [&[PbusMemoryWord]; 12] = [
    &[
        PbusMemoryWord::constant::<0x0009_7fff>(),
        PbusMemoryWord::constant::<0x0044_01ff>(),
        PbusMemoryWord::constant::<0x0017_13ff>(),
        PbusMemoryWord::constant::<0x0048_03ff>(),
        PbusMemoryWord::constant::<0x0054_01ff>(),
        PbusMemoryWord::constant::<0x0004_87ff>(),
        PbusMemoryWord::constant::<0x00f5_0000>(),
        PbusMemoryWord::constant::<0x00f6_0000>(),
    ],
    &[
        PbusMemoryWord::constant::<0x0004_01ff>(),
        PbusMemoryWord::constant::<0x0008_01ff>(),
        PbusMemoryWord::constant::<0x0014_01ff>(),
        PbusMemoryWord::constant::<0x0018_01ff>(),
        PbusMemoryWord::constant::<0x0048_01ff>(),
    ],
    &[
        PbusMemoryWord::constant::<0x0005_01ff>(),
        PbusMemoryWord::constant::<0x0014_f9ff>(),
        PbusMemoryWord::constant::<0x0048_01ff>(),
        PbusMemoryWord::constant::<0x0044_17ff>(),
        PbusMemoryWord::constant::<0x00f0_0000>(),
        PbusMemoryWord::constant::<0x00f1_0000>(),
        PbusMemoryWord::constant::<0x00f2_0000>(),
        PbusMemoryWord::constant::<0x00f4_0000>(),
    ],
    &[
        PbusMemoryWord::constant::<0x0004_01ff>(),
        PbusMemoryWord::constant::<0x0048_01ff>(),
        PbusMemoryWord::constant::<0x0014_01ff>(),
        PbusMemoryWord::constant::<0x0018_01ff>(),
        PbusMemoryWord::constant::<0x0044_01ff>(),
    ],
    &[
        PbusMemoryWord::constant::<0x0014_f9ff>(),
        PbusMemoryWord::constant::<0x0057_81ff>(),
        PbusMemoryWord::constant::<0x00f3_0000>(),
    ],
    &[PbusMemoryWord::constant::<0x0054_01ff>()],
    &[
        PbusMemoryWord::constant::<0x0009_7fff>(),
        PbusMemoryWord::constant::<0x0044_01ff>(),
        PbusMemoryWord::constant::<0x0017_17ff>(),
        PbusMemoryWord::constant::<0x0048_03ff>(),
        PbusMemoryWord::constant::<0x0054_01ff>(),
        PbusMemoryWord::constant::<0x0004_87ff>(),
        PbusMemoryWord::constant::<0x00f5_0000>(),
        PbusMemoryWord::constant::<0x00f6_0000>(),
    ],
    &[
        PbusMemoryWord::constant::<0x0004_01ff>(),
        PbusMemoryWord::constant::<0x0008_01ff>(),
        PbusMemoryWord::constant::<0x0014_01ff>(),
        PbusMemoryWord::constant::<0x0018_01ff>(),
        PbusMemoryWord::constant::<0x0048_01ff>(),
    ],
    &[
        PbusMemoryWord::constant::<0x0005_01ff>(),
        PbusMemoryWord::constant::<0x0014_fdff>(),
        PbusMemoryWord::constant::<0x0048_11ff>(),
        PbusMemoryWord::constant::<0x0044_17ff>(),
        PbusMemoryWord::constant::<0x00f0_0000>(),
        PbusMemoryWord::constant::<0x00f1_0000>(),
        PbusMemoryWord::constant::<0x00f2_0000>(),
        PbusMemoryWord::constant::<0x00f4_0000>(),
    ],
    &[
        PbusMemoryWord::constant::<0x0004_01ff>(),
        PbusMemoryWord::constant::<0x0048_01ff>(),
        PbusMemoryWord::constant::<0x0014_01ff>(),
        PbusMemoryWord::constant::<0x0018_01ff>(),
        PbusMemoryWord::constant::<0x0044_01ff>(),
    ],
    &[
        PbusMemoryWord::constant::<0x0014_fdff>(),
        PbusMemoryWord::constant::<0x0057_81ff>(),
        PbusMemoryWord::constant::<0x00f3_0000>(),
    ],
    &[PbusMemoryWord::constant::<0x0054_01ff>()],
];

#[test]
fn the_restore_stores_whole_the_words_the_table_s_twelve_groups_pack() {
    // Current libphy `phy_wakeup_init` calls ROM `phy_set_pbus_reg`, which
    // stores whole, without a read, the six words cold `phy_set_pbus_mem`
    // packed: group 2k in word k's low half, 2k + 1 in its high half, each
    // its first then its last entry. The restore's table is those words.
    let mut log = JournalLog::new(devices(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
    ));
    journalled(&mut log, |_, _, hardware| {
        super::memory::restore_group_boundaries(hardware);
    });
    let packed: Vec<u32> = GROUPS
        .chunks(2)
        .map(|pair| {
            let [(_, even_first, even_last), (_, odd_first, odd_last)] = [pair[0], pair[1]];
            u32::from_le_bytes([even_first, even_last, odd_first, odd_last])
        })
        .collect();
    use oer_ip_espressif_fe_block::registers::group_boundary::{OFFSET, STRIDE};
    let boundary = |index| {
        let offset = Offset::of_usize(OFFSET + index * STRIDE).expect("a word of the block");
        Place::at(regions::fe::REGION, offset)
    };
    let expected: Vec<_> = packed
        .into_iter()
        .enumerate()
        .map(|(index, word)| boundary(index).stores(word))
        .collect();
    assert_eq!(log.accesses(), expected);
}

#[test]
fn a_force_test_runs_on_the_bus_and_answers_its_ending() {
    let command = CLEAR[3];
    let run = |idle| {
        let mut log = JournalLog::new(devices(PbusScript::Idle(idle), WifiBaseband::Enabled));
        let mut record = PhyRecord::CLEAN;
        let (completion, _) = timed(&mut log, |counter, hardware| {
            super::force(counter, hardware, command, &mut record, WaitSite::TxIq)
        });
        let pbus = &log.answers().fe.pbus;
        (completion, record, (pbus.commands(), pbus.open()))
    };
    // Idle: the command published and closed, done.
    let (completion, record, end) = run(HostIdle::AfterEachCommand(LAST_READ));
    assert_eq!(completion, Ok(()));
    assert_eq!(record, PhyRecord::CLEAN);
    assert_eq!(end, (1, false));
    // Never idle: the command withdrawn, recorded at the caller's site, the
    // PBUS fault.
    let (completion, record, end) = run(HostIdle::Never);
    assert_eq!(completion, Err(crate::fault::PhyFault));
    assert_eq!(
        record.last().map(|last| (last.site, last.transaction)),
        Some((WaitSite::TxIq, Transaction::Pbus(command)))
    );
    assert_eq!(end, (1, false));
}
