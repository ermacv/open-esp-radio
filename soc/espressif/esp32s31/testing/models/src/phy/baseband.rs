//! The view of a journal without the reads of the first tone path's control word.

use alloc::vec::Vec;

use oer_portable_machine_model::{Direction, Entry, EntryIndex, offset};

use crate::regions;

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
