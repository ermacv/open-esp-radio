//! `SPI1`'s host model, the flash's command port, for the journal of
//! register accesses: it answers the writes to the block's words and
//! names no device behind it.
//!
//! - A write of the command word that sets its user command starts a
//!   transaction. The model takes it from the port's words as written,
//!   read by the PAC's accessors over a copy of the block: the command
//!   phase's value, the address, the dummy cycles and the bits of its
//!   input ([`Started`]). The composition hands it to the device behind
//!   the port and gives the port what the device answered
//!   ([`CommandPort::load`]).
//! - The command word reads running as the model's [`Completion`] says,
//!   then no command running.
//! - The data words read what the device answered to the last
//!   transaction, or as written when it answered nothing.
//! - The controller's reset ([`CommandPort::reset`]) ends a running
//!   transaction and gives every word of the block its reset value, which
//!   it reads until it is written.
//! - Every other word of the block reads as written.
#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_macros,
        clippy::disallowed_methods,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

extern crate alloc;

use alloc::{boxed::Box, vec::Vec};
use core::cell::Cell;

use oer_portable_machine_model::{Read, Region, Write, offset};
use oer_portable_values_bounded::Index;
use oer_soc_espressif_esp32s31_pac::{
    instances,
    spi1_mem_c::{Spi1Flash, clock, cmd, ctrl, user, user1, user2, w},
};

#[cfg(test)]
mod tests;

/// The words of the block a copy holds: its window.
const WORDS: usize = instances::spi1::SIZE / 4;

/// The port's data words.
pub const DATA_WORDS: usize = 16;

/// The words the controller's reset gives that are not zero, by their
/// byte offset.
///
/// SOURCE(esp32s31): stand run
/// `research/711-spi0-reset-run-2026-12-21.md` §10 (board s31-c, the
/// words read after the flash controller's reset: `CTRL` 0x002ca00c,
/// `CLOCK` 0x00030103, `USER` 0x80000000, `USER1` 0x5c000007, `USER2`
/// 0x70000000, `TIMING_CALI` 0).
const RESET: [(usize, u32); 5] = [
    (ctrl::OFFSET, 0x002c_a00c),
    (clock::OFFSET, 0x0003_0103),
    (user::OFFSET, 0x8000_0000),
    (user1::OFFSET, 0x5c00_0007),
    (user2::OFFSET, 0x7000_0000),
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
    /// The dummy phase's cycles; 0 without the phase.
    pub dummy_cycles: u32,
    /// The input phase's bits; 0 without the phase.
    pub input_bits: u32,
}

/// The port's state as the command word shows it.
#[derive(Clone, Copy, Debug)]
enum State {
    /// No transaction runs.
    Idle,
    /// A transaction runs, `left` running reads before its end.
    Running { left: Completion },
}

/// The command port.
pub struct CommandPort {
    region: Region,
    completion: Completion,
    /// Each word as it was last written or reset; `None` before either.
    words: Box<[Cell<Option<u32>>]>,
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
            words: (0..WORDS).map(|_| Cell::new(None)).collect(),
            state: Cell::new(State::Idle),
            input: Cell::new(None),
        }
    }

    fn word(&self, offset: usize) -> Option<&Cell<Option<u32>>> {
        self.words.get(offset / 4)
    }

    /// The controller's reset: a running transaction ends, what the
    /// device answered is gone, and every word reads its reset value until
    /// it is written.
    pub fn reset(&self) {
        for word in &self.words {
            word.set(Some(0));
        }
        for (offset, value) in RESET {
            if let Some(word) = self.word(offset) {
                word.set(Some(value));
            }
        }
        self.state.set(State::Idle);
        self.input.set(None);
    }

    /// Told of `write`: a write of the block keeps its word; one of the
    /// command word that sets the user command starts a transaction, which
    /// it returns.
    pub fn written(&self, write: &Write) -> Option<Started> {
        if write.region != self.region {
            return None;
        }
        if let Some(word) = usize::try_from(write.offset.get())
            .ok()
            .and_then(|offset| self.word(offset))
        {
            word.set(Some(write.word));
        }
        if write.offset != offset!(cmd::OFFSET) {
            return None;
        }
        let mut copy: Vec<u32> = self
            .words
            .iter()
            .map(|word| word.get().unwrap_or(0))
            .collect();
        let view = Spi1Flash::host(&mut copy).ok()?;
        if !view.read_cmd().usr() {
            return None;
        }
        let phases = view.read_user();
        let started = Started {
            opcode: view.read_user2().usr_command_value(),
            address: view.read_addr().usr_addr_value(),
            dummy_cycles: if phases.usr_dummy() {
                view.read_user1()
                    .usr_dummy_cyclelen()
                    .get()
                    .saturating_add(1)
            } else {
                0
            },
            input_bits: if phases.usr_miso() {
                view.read_miso_dlen()
                    .usr_miso_dbitlen()
                    .get()
                    .saturating_add(1)
            } else {
                0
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

    /// The answer of `read` when it reads the block's command word, one
    /// of its data words the device answered, or a word the reset gave
    /// its value and nothing wrote since.
    pub fn answer(&self, read: &Read) -> Option<u32> {
        if read.region != self.region {
            return None;
        }
        if read.offset == offset!(cmd::OFFSET) {
            return Some(self.command_word(read.written()));
        }
        let offset = usize::try_from(read.offset.get()).ok()?;
        let data = offset
            .checked_sub(w::OFFSET)
            .and_then(|bytes| Index::<DATA_WORDS>::new(bytes / 4).ok());
        if let (Some(index), Some(input)) = (data, self.input.get()) {
            return Some(index.read(&input));
        }
        self.word(offset)?.get()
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
