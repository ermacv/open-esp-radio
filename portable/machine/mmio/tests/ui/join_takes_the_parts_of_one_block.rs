#![no_std]
use oer_portable_machine_mmio::{At, Block, Divided, Instance, Registers, Words};

pub struct First;
impl Instance for First {
    const BASE: usize = 0x1000;
    const BYTES: usize = 0x1000;
}

pub struct Second;
impl Instance for Second {
    const BASE: usize = 0x1008;
    const BYTES: usize = 0x1000;
}

pub struct Pair;
impl Registers for Pair {
    type Sharing = oer_portable_machine_mmio::sharing::Owned;
    const WORDS: &'static [usize] = &[0, 4];
}

impl Divided for Pair {
    type Division = (Low, High);
}

pub struct Low;
impl Words for Low {
    const OWNED: &'static [usize] = &[0];
    const OBSERVED: &'static [usize] = &[];
}

pub struct High;
impl Words for High {
    const OWNED: &'static [usize] = &[4];
    const OBSERVED: &'static [usize] = &[];
}

type FirstBlock = Block<At<First>, Pair>;
type SecondBlock = Block<At<Second>, Pair>;

pub fn rejoin(first: FirstBlock, second: SecondBlock) {
    let (low, first_high) = first.divide();
    let (second_low, second_high) = second.divide();
    // The parts of the block at 0x1000 join.
    #[cfg(not(ui_reject))]
    let (joined, rest) = (FirstBlock::join((low, first_high)), second_high);
    // A part of another block does not join with them.
    #[cfg(ui_reject)]
    let (joined, rest) = (FirstBlock::join((low, second_high)), first_high); // ui-error: E0308
    drop((joined, rest, second_low));
}
