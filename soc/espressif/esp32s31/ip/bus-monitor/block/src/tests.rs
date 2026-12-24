//! The block over the register journal.

use std::vec::Vec;

use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::{AsWritten, Direction, JournalLog};
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::*;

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
    let mut memory = std::vec![0; 0x400 / 4];
    let hart1 = 0x88 + 0x68;
    let kept = [
        LATER.cause,
        LATER.value,
        LATER.address,
        3,
        FIRST.cause,
        FIRST.value,
        FIRST.address,
        3,
    ];
    memory[hart1 / 4..][..kept.len()].copy_from_slice(&kept);
    let words = BusMonitorHarts::host(&mut memory).expect("the words");
    let told = Lockup::held(&words, Hart::H1);
    assert_eq!((told.first, told.later), (FIRST, LATER));
    let none = Lockup::held(&words, Hart::H0);
    assert_eq!((none.first.address, none.later.address), (0, 0));
}

/// Every other bit of the hart's words stays, and the other hart's words are not written.
#[test]
fn a_hart_is_recorded_beside_what_else_its_words_hold() {
    for hart in [Hart::H0, Hart::H1] {
        let mut log = JournalLog::new(AsWritten);
        let memory = log.block(regions::bus_monitor::REGION, 0x2000_0004);
        BusMonitor::new(BusMonitorHarts::new(
            Block::hooked(&log, memory).expect("the words"),
        ))
        .record(hart);
        let words = BusMonitorHarts::new(Block::hooked(&log, memory).expect("the words"));
        let (enables, recorder) = (
            words.read_montr_ena(hart.index()),
            words.read_rcd_en(hart.index()),
        );
        assert!(enables.trace_lockup_ena());
        assert!(recorder.rcd_recorden() && recorder.rcd_pdebugen());
        let written: Vec<_> = log
            .accesses()
            .into_iter()
            .filter(|access| access.direction == Direction::Write)
            .map(|access| access.value & 0x2000_0004)
            .collect();
        assert_eq!(written, [0x2000_0004; 2]);
    }
}
