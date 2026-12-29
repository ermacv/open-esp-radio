//! `MEMSPI3`'s host model, the PSRAM's command port, for the journal of
//! register accesses: it answers the writes to the block's words and
//! names no device behind it.
//!
//! - A write of the command word that sets its user command starts a
//!   transaction. The model takes it from the block's words,
//!   read by the PAC's accessors: the command
//!   phase's value, the address, the data words and the dummy
//!   cycles ([`Started`]). The composition hands it to the device behind
//!   the port and gives the port what the device answered
//!   ([`CommandPort::load`]).
//! - The command word reads busy as the model's [`Completion`] says, then
//!   as it read before the start.
//! - The data words read what the device answered to the last
//!   transaction, or as written when it answered nothing.
//! - Every other word of the block reads as written.
#![no_std]
#![forbid(unsafe_code)]

use core::cell::Cell;
use oer_portable_bus_contracts_command_port::Dummy;

use oer_portable_machine_model::{BlockWords, Read, Region, Write, offset};
use oer_portable_values_bounded::{Index, bits::U32};
use oer_soc_espressif_esp32s31_pac::spi1_mem_s::Memspi3Psram;

#[cfg(test)]
mod tests;

/// The data words of the port's buffer.
pub const DATA_WORDS: usize = 16;

/// When a started transaction ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Completion {
    /// After the command word read busy this many times.
    AfterBusyReads(u32),
    /// Never: the command word reads busy from the start on.
    Never,
}

/// One transaction the port started, as its words held it: each a field
/// of the command's wire format, or a count of the port's cycles.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Started {
    /// The command phase's value.
    pub opcode: u16,
    /// The address phase's value.
    pub address: u32,
    /// The data words when it started.
    pub output: [u32; DATA_WORDS],
    /// The dummy phase.
    pub dummy: Dummy,
}

/// The port's state as the command word shows it.
#[derive(Clone, Copy, Debug)]
enum State {
    /// No transaction runs: the command word reads as it read before the
    /// last start, or as written before the first.
    Idle { word: Option<u32> },
    /// A transaction runs, `left` busy reads before its end.
    Running { word: Option<u32>, left: Completion },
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
            state: Cell::new(State::Idle { word: None }),
            input: Cell::new(None),
        }
    }

    /// Told of `write`, which stands in `block`: one of the
    /// command word that sets the user command starts a transaction, which
    /// it returns.
    pub fn written(&self, block: &BlockWords<'_>, write: &Write) -> Option<Started> {
        if write.region != self.region {
            return None;
        }
        if write.offset != offset!(oer_soc_espressif_esp32s31_pac::spi1_mem_s::cmd::OFFSET) {
            return None;
        }
        let mut image = block.image();
        let view = Memspi3Psram::host(&mut image).ok()?;
        if !view.cmd_usr_busy() {
            return None;
        }
        let started = Started {
            opcode: view.read_user2().usr_command_value(),
            address: view.read_addr().usr_addr_value(),
            output: Index::<DATA_WORDS>::array().map(|index| view.read_w(index).buf()),
            dummy: match view.read_user().usr_dummy() {
                true => Dummy::Cycles(last(view.read_user1().usr_dummy_cyclelen())?),
                false => Dummy::None,
            },
        };
        self.input.set(None);
        let word = match self.state.get() {
            State::Idle { word } | State::Running { word, .. } => word,
        };
        self.state.set(State::Running {
            word,
            left: self.completion,
        });
        Some(started)
    }

    /// What the device behind the port answered to the transaction just
    /// started: its input words, or `None`.
    pub fn load(&self, input: Option<[u32; DATA_WORDS]>) {
        self.input.set(input);
    }

    /// `read` comes: the command word, or one of the data words that the device answered,
    /// is put into `block`.
    pub fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        if read.region != self.region {
            return;
        }
        if read.offset == offset!(oer_soc_espressif_esp32s31_pac::spi1_mem_s::cmd::OFFSET) {
            block.set(read.offset, self.command_word(read.word));
            return;
        }
        let first = offset!(oer_soc_espressif_esp32s31_pac::spi1_mem_s::w::OFFSET);
        let data = read.offset.get().checked_sub(first.get());
        let data = data.and_then(|bytes| usize::try_from(bytes / 4).ok());
        if let Some(index) = data.and_then(|index| Index::<DATA_WORDS>::new(index).ok())
            && let Some(input) = self.input.get()
        {
            block.set(read.offset, index.read(&input));
        }
    }

    fn command_word(&self, written: u32) -> u32 {
        match self.state.get() {
            State::Idle { word } => {
                let word = word.unwrap_or(written);
                self.state.set(State::Idle { word: Some(word) });
                word
            }
            State::Running { word, left } => match left {
                Completion::Never => written,
                Completion::AfterBusyReads(0) => {
                    let word = word.unwrap_or(written);
                    self.state.set(State::Idle { word: Some(word) });
                    word
                }
                Completion::AfterBusyReads(reads) => {
                    self.state.set(State::Running {
                        word,
                        left: Completion::AfterBusyReads(reads.saturating_sub(1)),
                    });
                    written
                }
            },
        }
    }
}
