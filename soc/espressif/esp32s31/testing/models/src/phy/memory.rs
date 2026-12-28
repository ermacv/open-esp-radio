//! The PBUS table memory as a device model for the journal of register
//! accesses: told of the writes of its words, it holds the table's entries
//! and its groups' boundaries as its device holds them; its words read as
//! written. It reads a written field through the PAC's host placement over
//! a copy of the word, never by a mask.

use core::cell::Cell;

use oer_ip_espressif_fe_block::registers::{PbusMemory, data_0, group_boundary, memory_command};
use oer_portable_machine_model::Write;
use oer_portable_values_bounded::Index;
use oer_soc_espressif_esp32s31_pac::instances;

/// The words of the front-end block a copy holds: the block's window.
const FE_WORDS: usize = instances::fe::SIZE / 4;
/// The entries a command's index reaches: its byte.
const ENTRIES: usize = 1 << 8;
/// The groups the boundary words hold, two a word.
const GROUPS: usize = 2 * group_boundary::COUNT;

/// The PBUS table memory.
///
/// - A write of the data word holds its value for the next entry.
/// - A write of the command word with its bit 9 set and its bit 8 clear
///   stores that value at the command's index.
/// - A boundary word holds an even and an odd group's first and last
///   entries.
///
/// SOURCE: ROM_REV0_PHY_WRITE_PBUS_MEM (each entry: on a group's first its
/// boundary, then `DATA_0`, then the command `0x200 | index`);
/// ROM_REV0_PHY_SET_PBUS_MEM.
#[derive(Debug)]
pub struct PbusTable {
    /// The data word as last written.
    data: Cell<u32>,
    /// The entries stored, by index.
    entries: Cell<[Option<u32>; ENTRIES]>,
    /// Each group's first and last entry, as its boundary word holds them.
    groups: Cell<[(u8, u8); GROUPS]>,
}

impl Default for PbusTable {
    fn default() -> Self {
        Self::new()
    }
}

impl PbusTable {
    /// The table with no entry stored, its words zero.
    pub const fn new() -> Self {
        Self {
            data: Cell::new(0),
            entries: Cell::new([None; ENTRIES]),
            groups: Cell::new([(0, 0); GROUPS]),
        }
    }

    /// The entries stored, by index.
    pub fn entries(&self) -> [Option<u32>; ENTRIES] {
        self.entries.get()
    }

    /// Each group's first and last entry.
    pub fn groups(&self) -> [(u8, u8); GROUPS] {
        self.groups.get()
    }

    /// Told of `write`: a write of the data, the command or a boundary
    /// word.
    pub fn written(&self, write: &Write) {
        let Ok(word) = usize::try_from(write.offset.get() / 4) else {
            return;
        };
        let mut words = [0; FE_WORDS];
        let Some(place) = words.get_mut(word) else {
            return;
        };
        *place = write.word;
        let Ok(memory) = PbusMemory::host(&mut words) else {
            return;
        };
        const DATA: usize = data_0::OFFSET / 4;
        const COMMAND: usize = memory_command::OFFSET / 4;
        const FIRST_BOUNDARY: usize = group_boundary::OFFSET / 4;
        const LAST_BOUNDARY: usize = FIRST_BOUNDARY + group_boundary::COUNT - 1;
        match word {
            DATA => self.data.set(write.word),
            COMMAND => {
                let command = memory.read_memory_command();
                if command.pbus_command_bit_9() && !command.gain_write_or_pbus_command_bit_8() {
                    let mut entries = self.entries.get();
                    if let Some(entry) = entries.get_mut(usize::from(command.memory_index())) {
                        *entry = Some(self.data.get());
                    }
                    self.entries.set(entries);
                }
            }
            FIRST_BOUNDARY..=LAST_BOUNDARY => {
                let pair = word.saturating_sub(FIRST_BOUNDARY);
                let Ok(index) = Index::<{ group_boundary::COUNT }>::new(pair) else {
                    return;
                };
                let boundary = memory.read_group_boundary(index);
                let mut groups = self.groups.get();
                let even = pair.saturating_mul(2);
                if let Some(even) = groups.get_mut(even) {
                    *even = (
                        boundary.even_group_first_entry(),
                        boundary.even_group_last_entry(),
                    );
                }
                if let Some(odd) = groups.get_mut(even.saturating_add(1)) {
                    *odd = (
                        boundary.odd_group_first_entry(),
                        boundary.odd_group_last_entry(),
                    );
                }
                self.groups.set(groups);
            }
            _ => {}
        }
    }
}
