use core::cell::Cell;

use super::*;
use crate::sharing::Owned;

struct Words;

impl Registers for Words {
    type Sharing = Owned;
    const WORDS: &'static [usize] = &[0, 4];
    const BYTES: &'static [usize] = &[9];
}

impl crate::Words for Words {
    const OWNED: &'static [usize] = &[0, 4];
    const OBSERVED: &'static [usize] = &[];
    const OWNED_BYTES: &'static [usize] = &[9];
}

/// What the hook was last asked: the call, the memory, the offset and the
/// value; loads answer the offset plus the memory.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Call {
    #[default]
    None,
    Load(u8, usize),
    Store(u8, usize, u32),
    LoadByte(u8, usize),
    StoreByte(u8, usize, u32),
}

struct Last {
    bytes: usize,
    call: Cell<Call>,
}

impl Hook for Last {
    type Memory = u8;

    fn bytes(&self, _: u8) -> usize {
        self.bytes
    }

    fn load(&self, memory: u8, offset: usize) -> u32 {
        self.call.set(Call::Load(memory, offset));
        0x100 + u32::from(memory)
    }

    fn store(&self, memory: u8, offset: usize, value: u32) {
        self.call.set(Call::Store(memory, offset, value));
    }

    fn load_byte(&self, memory: u8, offset: usize) -> u32 {
        self.call.set(Call::LoadByte(memory, offset));
        0x20 + u32::from(memory)
    }

    fn store_byte(&self, memory: u8, offset: usize, value: u32) {
        self.call.set(Call::StoreByte(memory, offset, value));
    }
}

#[test]
fn each_access_reaches_the_hook_with_its_memory_offset_and_value() {
    let hook = Last {
        bytes: 12,
        call: Cell::new(Call::None),
    };
    let mut block = Block::<_, Words>::hooked(&hook, 3).unwrap();
    block.write::<4>(0x1234_5678);
    assert_eq!(hook.call.get(), Call::Store(3, 4, 0x1234_5678));
    assert_eq!(block.read::<0>(), 0x103);
    assert_eq!(hook.call.get(), Call::Load(3, 0));
    block.write_byte::<9>(0xab);
    assert_eq!(hook.call.get(), Call::StoreByte(3, 9, 0xab));
    assert_eq!(block.read_byte::<9>(), 0x23);
    assert_eq!(hook.call.get(), Call::LoadByte(3, 9));
    let reader = block.into_reader::<Words>();
    assert_eq!(reader.read::<4>(), 0x103);
    assert_eq!(hook.call.get(), Call::Load(3, 4));
    assert_eq!(reader.read_byte::<9>(), 0x23);
    assert_eq!(hook.call.get(), Call::LoadByte(3, 9));
}

#[test]
fn a_memory_smaller_than_the_block_is_refused() {
    let hook = Last {
        bytes: 7,
        call: Cell::new(Call::None),
    };
    assert_eq!(
        Block::<_, Words>::hooked(&hook, 0).err(),
        Some(HostTooSmall {
            required: 12,
            available: 7,
        })
    );
    assert_eq!(hook.call.get(), Call::None);
}
