//! `SPI1`'s host model, the flash's command port, for the journal of
//! register accesses: it answers the writes to the block's words and
//! names no device behind it.
//!
//! - A write of the command word that sets its user command starts a
//!   transaction. The model takes it from the block's words,
//!   read by the PAC's accessors: the command
//!   phase's value, the address, the dummy cycles and the bits of its
//!   input ([`Started`]). The composition hands it to the device behind
//!   the port and gives the port what the device answered
//!   ([`CommandPort::load`]).
//! - The command word reads running as the model's [`Completion`] says,
//!   then no command running.
//! - The data words read what the device answered to the last
//!   transaction, or as written when it answered nothing.
//! - The controller's reset ([`CommandPort::reset`]) ends a running
//!   transaction and gives every word of the block its reset value.
//! - Every other word of the block reads as written.
#![no_std]
#![forbid(unsafe_code)]

use core::cell::Cell;
use oer_portable_bus_contracts_command_port::Dummy;

use oer_portable_machine_model::{BlockWords, Read, Region, Write, offset};
use oer_portable_values_address_space::Offset;
use oer_portable_values_bounded::{Index, bits::U32};
use oer_soc_espressif_esp32s31_pac::spi1_mem_c::{
    Spi1Flash, clock, cmd, ctrl, user, user1, user2, w,
};

#[cfg(test)]
mod tests;

/// The port's data words.
pub const DATA_WORDS: usize = 16;

/// The words the controller's reset gives that are not zero, by their
/// byte offset.
///
/// SOURCE(esp32s31): HW_S31_FLASH_RESET_WORDS_20261221 (`CTRL` 0x002ca00c,
/// `CLOCK` 0x00030103, `USER` 0x80000000, `USER1` 0x5c000007, `USER2`
/// 0x70000000, `TIMING_CALI` 0).
const RESET: [(Offset, u32); 5] = [
    (offset!(ctrl::OFFSET), 0x002c_a00c),
    (offset!(clock::OFFSET), 0x0003_0103),
    (offset!(user::OFFSET), 0x8000_0000),
    (offset!(user1::OFFSET), 0x5c00_0007),
    (offset!(user2::OFFSET), 0x7000_0000),
];

/// When a started transaction ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Completion {
    /// After the command word read running this many times.
    AfterBusyReads(u32),
    /// Never: the command word reads running from the start on.
    Never,
}

/// One transaction the port started, as its words held it: each a field
/// of the command's wire format, or a count of the port's cycles or bits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Started {
    /// The command phase's value.
    pub opcode: u16,
    /// The address phase's value.
    pub address: u32,
    /// The dummy phase.
    pub dummy: Dummy,
    /// The last bit of the input phase; none without the phase.
    pub input: Option<Index<1024>>,
}

/// The port's state as the command word shows it.
#[derive(Clone, Copy, Debug)]
enum State {
    /// No transaction runs.
    Idle,
    /// A transaction runs, `left` running reads before its end.
    Running { left: Completion },
}

/// The place of a phase's last cycle or bit, as the port's `field` holds it.
fn last<const WIDTH: u32, const N: usize>(field: U32<WIDTH>) -> Option<Index<N>> {
    Index::new(usize::try_from(field.get()).ok()?).ok()
}

/// The command port.
pub struct CommandPort {
    region: Region,
    completion: Completion,
    state: Cell<State>,
    /// The data words the device answered; none when it answered nothing.
    input: Cell<Option<[u32; DATA_WORDS]>>,
}

impl CommandPort {
    /// The port idle at the journal's `region`, each transaction ending as
    /// `completion` says.
    pub fn new(region: Region, completion: Completion) -> Self {
        Self {
            region,
            completion,
            state: Cell::new(State::Idle),
            input: Cell::new(None),
        }
    }

    /// The controller's reset: a running transaction ends, what the
    /// device answered is gone, and every word of `block` has its reset value.
    pub fn reset(&self, block: &mut BlockWords<'_>) {
        block.fill(0);
        for (offset, value) in RESET {
            block.set(offset, value);
        }
        self.state.set(State::Idle);
        self.input.set(None);
    }

    /// Told of `write`, which stands in `block`: one of the
    /// command word that sets the user command starts a transaction, which
    /// it returns.
    pub fn written(&self, block: &BlockWords<'_>, write: &Write) -> Option<Started> {
        if write.region != self.region {
            return None;
        }
        if write.offset != offset!(cmd::OFFSET) {
            return None;
        }
        let mut image = block.image();
        let view = Spi1Flash::host(&mut image).ok()?;
        if !view.read_cmd().usr() {
            return None;
        }
        let phases = view.read_user();
        let started = Started {
            opcode: view.read_user2().usr_command_value(),
            address: view.read_addr().usr_addr_value(),
            dummy: match phases.usr_dummy() {
                true => Dummy::Cycles(last(view.read_user1().usr_dummy_cyclelen())?),
                false => Dummy::None,
            },
            input: match phases.usr_miso() {
                true => Some(last(view.read_miso_dlen().usr_miso_dbitlen())?),
                false => None,
            },
        };
        self.input.set(None);
        self.state.set(State::Running {
            left: self.completion,
        });
        Some(started)
    }

    /// What the device behind the port answered to the transaction just
    /// started: its data words, or `None`.
    pub fn load(&self, input: Option<[u32; DATA_WORDS]>) {
        self.input.set(input);
    }

    /// `read` comes: the command word, or one of the data words that the device answered,
    /// is put into `block`.
    pub fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        if read.region != self.region {
            return;
        }
        if read.offset == offset!(cmd::OFFSET) {
            block.set(read.offset, self.command_word(read.word));
            return;
        }
        let data = read.offset.get().checked_sub(offset!(w::OFFSET).get());
        let data = data.and_then(|bytes| usize::try_from(bytes / 4).ok());
        if let Some(index) = data.and_then(|index| Index::<DATA_WORDS>::new(index).ok())
            && let Some(input) = self.input.get()
        {
            block.set(read.offset, index.read(&input));
        }
    }

    /// The command word: as written while the transaction runs, each
    /// command's bit clear once it ended.
    fn command_word(&self, written: u32) -> u32 {
        match self.state.get() {
            State::Idle => written & !cmd::BUSY,
            State::Running { left } => match left {
                Completion::Never => written,
                Completion::AfterBusyReads(0) => {
                    self.state.set(State::Idle);
                    written & !cmd::BUSY
                }
                Completion::AfterBusyReads(reads) => {
                    self.state.set(State::Running {
                        left: Completion::AfterBusyReads(reads.saturating_sub(1)),
                    });
                    written
                }
            },
        }
    }
}
