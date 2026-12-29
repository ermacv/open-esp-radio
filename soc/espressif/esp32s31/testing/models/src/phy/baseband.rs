//! The baseband as a device model for the journal of register accesses, and the view of a journal
//! without the reads of the first tone path's control word.

use alloc::vec::Vec;

use oer_ip_espressif_wifi_bb_block::registers::baseband_watchdog_enable as watchdog;
use oer_portable_machine_model::{BlockWords, Direction, Entry, EntryIndex, Read, offset};

use crate::regions;

/// `read` of the baseband's comes: its watchdog never timed out, so its trace is empty.
///
/// SOURCE: HW_S31_BASEBAND_WATCHDOG_TRACE_20261223 (the word read 0 at the end of each of 54 minutes).
pub fn read(block: &mut BlockWords<'_>, read: &Read) {
    if read.offset == offset!(watchdog::OFFSET) {
        let trace = watchdog::WATCHDOG_TIMED_OUT_MASK | watchdog::WATCHDOG_TIMEOUT_STATE_MASK;
        block.put(read.offset, trace, 0);
    }
}

/// A journal's `entries` but the reads of the first tone path's control
/// word, each with the index of the record's entry it stands for: a
/// comparison by the view (`compare_runs_by`) of two runs that read the
/// word in different places. Every write of the word stays, so a write
/// back of what a read found shows what was written between the two
/// places.
pub fn without_tone_word_reads<M: Copy>(entries: &[Entry<M>]) -> Vec<(EntryIndex, Entry<M>)> {
    use oer_ip_espressif_fe_block::registers::tone_path_0_control;
    entries
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, entry)| {
            !matches!(entry, Entry::Access(access)
                if access.region == regions::fe::REGION
                    && access.offset == offset!(tone_path_0_control::OFFSET)
                    && access.direction == Direction::Read)
        })
        .map(|(at, entry)| (EntryIndex::new(at), entry))
        .collect()
}
