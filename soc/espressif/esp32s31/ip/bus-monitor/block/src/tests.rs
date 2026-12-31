//! The block over the register journal.

use oer_soc_espressif_esp32s31_pac::instances;

use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::{Unmarked, compare_runs};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

use super::*;
use oer_soc_espressif_esp32s31_pac::bus_monitor::{
    core_rcd_pdebugpc, core_trace_lockup_cause_0, core_trace_lockup_cause_1,
    core_trace_lockup_iaddr_0, core_trace_lockup_iaddr_1, core_trace_lockup_tval_0,
    core_trace_lockup_tval_1,
};

/// The hardware keeps the later exception in the words `_0`, and each hart's in its own
/// (`HW_S31_LOCKUP_RECORD_20261224`): the two of the stand's run, of hart 1 here.
#[test]
fn a_lock_up_s_two_exceptions_are_read_apart_and_each_hart_s_from_its_own() {
    const LATER: Exception = Exception {
        cause: 5,
        value: 0x53ff_f5a8,
        address: 0x2f00_2880,
    };
    const FIRST: Exception = Exception {
        cause: 2,
        value: 0,
        address: 0x2f00_31b2,
    };
    let mut memory = std::vec![0; instances::bus_monitor::SIZE / 4];
    for (register, kept) in [
        (core_trace_lockup_cause_0::OFFSET, LATER.cause),
        (core_trace_lockup_tval_0::OFFSET, LATER.value),
        (core_trace_lockup_iaddr_0::OFFSET, LATER.address),
        (core_trace_lockup_cause_1::OFFSET, FIRST.cause),
        (core_trace_lockup_tval_1::OFFSET, FIRST.value),
        (core_trace_lockup_iaddr_1::OFFSET, FIRST.address),
    ] {
        memory[(register + core_trace_lockup_cause_0::STRIDE) / 4] = kept;
    }
    let words = BusMonitorHarts::host(&mut memory).expect("the words");
    let told = Lockup::held(&words, Hart::H1);
    assert_eq!((told.first, told.later), (FIRST, LATER));
    let none = Lockup::held(&words, Hart::H0);
    assert_eq!((none.first.address, none.later.address), (0, 0));
}

/// Every other bit of the hart's words stays, and the other hart's words are not written.
#[test]
fn a_hart_is_recorded_beside_what_else_its_words_hold() {
    for (hart, fill) in Hart::ALL
        .into_iter()
        .flat_map(|hart| [(hart, 0), (hart, u32::MAX)])
    {
        let parted = compare_runs::<_, Unmarked>(
            || FromFacts,
            |log| {
                log.fill(fill);
                let part = BusMonitorHarts::new(Block::hooked_at(&*log, instances::BusMonitor));
                BusMonitor::new(part).record(hart);
            },
            |log| {
                log.fill(fill);
                let mut part = BusMonitorHarts::new(Block::hooked_at(&*log, instances::BusMonitor));
                part.modify_core_montr_ena(hart.index(), |word| {
                    word.set_core_trace_lockup_ena();
                });
                part.modify_core_rcd_en(hart.index(), |word| {
                    word.set_core_rcd_pdebugen().set_core_rcd_recorden();
                });
            },
        );
        assert_eq!(parted, None, "{hart:?} over {fill:#x}");
    }
}

/// Each hart has its own word: one read for the other's would profile the reader.
#[test]
fn a_hart_s_counter_is_read_from_its_own_word() {
    let mut memory = std::vec![0; instances::bus_monitor::SIZE / 4];
    for (hart, counter) in [(0, 0x4000_1000), (1, 0x4000_2000)] {
        memory[(core_rcd_pdebugpc::OFFSET + hart * core_rcd_pdebugpc::STRIDE) / 4] = counter;
    }
    let counters = Counters::new(BusMonitorCounters::host(&mut memory).expect("the words"));
    assert_eq!(
        [Hart::H0, Hart::H1].map(|hart| counters.of(hart)),
        [0x4000_1000, 0x4000_2000]
    );
}

#[test]
fn a_debugger_is_seen_at_its_own_hart_alone_and_by_its_module() {
    use oer_soc_espressif_esp32s31_pac::bus_monitor::core_debug_mode;
    for active in Hart::ALL {
        let index = (core_debug_mode::OFFSET + active.get() * core_debug_mode::STRIDE) / 4;
        for (mask, seen) in [
            (core_debug_mode::CORE_DEBUG_MODE_MASK, false),
            (core_debug_mode::CORE_DEBUG_MODULE_ACTIVE_MASK, true),
        ] {
            let mut words = std::vec![0_u32; instances::bus_monitor::SIZE / 4];
            words[index] = mask;
            let debugger = Debugger::new(DebugModeStatus::host(&mut words).expect("the words"));
            for hart in Hart::ALL {
                assert_eq!(debugger.attached(hart), seen && hart == active);
            }
        }
    }
}
