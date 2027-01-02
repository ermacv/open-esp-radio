//! The command memory over the journal of register accesses.

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{JournalLog, OneBlock, Unmarked, compare_runs};

use super::*;

/// The tests' instance of the block.
struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = registers::SIZE;
}

type Log = JournalLog<OneBlock, Unmarked>;

fn memory(log: &mut Log) -> CommandMemory<Hooked<'_, Log, Unit>> {
    CommandMemory::new(Block::hooked_at(log, Unit))
}

#[test]
fn the_memory_holds_each_slot_s_command_in_slot_order() {
    let command = |slot: Slot| {
        let slot = u8::try_from(slot.get()).expect("45 slots");
        Command {
            block: 0x60 | (slot & 0xf),
            register: slot,
            value: !slot,
        }
    };
    let difference = compare_runs(
        || OneBlock(&oer_ip_espressif_testing_words::I2C_ANA_MST_MEM),
        |log| load(&mut memory(log), command),
        |log| {
            let mut memory = memory(log);
            for slot in 0..45u8 {
                let index = Index::new(usize::from(slot)).expect("45 slots");
                memory.write_command_memory(index, |w| {
                    w.set_block(0x60 | (slot & 0xf))
                        .set_register(slot)
                        .set_data(!slot);
                });
            }
        },
    );
    assert_eq!(difference, None);
}
