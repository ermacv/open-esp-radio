#![no_std]
use oer_portable_machine_mmio::{At, Block, Instance, Part, Reader, Registers, Words, sharing};

pub struct First;
impl Instance for First {
    const BASE: usize = 0x1000;
    const BYTES: usize = 0x1000;
}

pub struct Owned;
impl Registers for Owned {
    type Sharing = sharing::Owned;
    const WORDS: &'static [usize] = &[0];
}

pub struct Shared;
impl Registers for Shared {
    type Sharing = sharing::Shared;
    const WORDS: &'static [usize] = &[0];
}

impl Words for Owned {
    const OWNED: &'static [usize] = &[0];
    const OBSERVED: &'static [usize] = &[];
}

fn sync<T: Sync>() {}
fn send<T: Send>() {}

pub fn sharing() {
    sync::<Block<At<First>, Shared>>();
    sync::<Reader<At<First>, Owned, Owned>>();
    send::<Block<At<First>, Owned>>();
    send::<Part<At<First>, Owned, Owned>>();

    #[cfg(ui_reject)]
    {
        sync::<Block<At<First>, Owned>>(); // ui-error: E0277
        sync::<Part<At<First>, Owned, Owned>>(); // ui-error: E0277
        sync::<Block<oer_portable_machine_mmio::Host<'static>, Shared>>(); // ui-error: E0277
    }
}
