//! The baseband as a device model for the journal of register accesses.
#![no_std]
#![forbid(unsafe_code)]

use oer_ip_espressif_wifi_bb_block::registers::baseband_watchdog_enable as watchdog;
use oer_portable_machine_model::{BlockWords, Read, offset};

/// `read` of the baseband's comes: its watchdog never timed out, so its trace is empty.
///
/// SOURCE(esp32s31): HW_S31_BASEBAND_WATCHDOG_TRACE_20261223 (the word read 0 at the end of each of 54 minutes).
pub fn read(block: &mut BlockWords<'_>, read: &Read) {
    if read.offset == offset!(watchdog::OFFSET) {
        let trace = watchdog::WATCHDOG_TIMED_OUT_MASK | watchdog::WATCHDOG_TIMEOUT_STATE_MASK;
        block.put(read.offset, trace, 0);
    }
}
