//! The PSRAM behind `MEMSPI3`'s command port, as a device model for the
//! journal of register accesses: the port's transactions to the PSRAM's
//! mode registers, and the registers themselves.
//!
//! - A write of the command word that sets its user command starts a
//!   transaction. The model takes it from the port's words as written,
//!   read by the PAC's accessors over a copy of the block: the command
//!   phase's value (the die's command, one of the device's
//!   `oer-devices-ap-octal-psram-device`), the address, and the first data word. A write transaction leaves the data word's two bytes in the
//!   register at the address and the one after it. A read transaction
//!   answers the first data word with those two registers.
//! - The command word reads busy as the model's [`Completion`] says, then
//!   as it read before the start.
//! - Every other word of the block reads as written.
//!
//! SOURCE: ESP-IDF 4d80c1b2
//! `components/esp_psram/device/esp_psram_impl_ap_oct.c:156-232`
//! (a mode register read and write move the pair at an address, the
//! first register in the data's low byte).

use alloc::{boxed::Box, vec::Vec};
use core::cell::Cell;

use oer_chips_esp32s31_pac::{instances, spi1_mem_s::Memspi3Psram};
use oer_devices_ap_octal_psram_device::commands;
use oer_portable_bounded::Index;
use oer_portable_command_port::Dummy;
use oer_tools_test_journal::{Answers, Read, Write, offset};

use crate::regions::memspi3::REGION as MEMSPI3;

/// The words of the block a copy holds: its window.
const WORDS: usize = instances::memspi3::SIZE / 4;

/// The PSRAM's mode registers MR0 to MR9.
pub const REGISTERS: usize = 10;

/// When a started transaction ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Completion {
    /// After the command word read busy this many times.
    AfterBusyReads(u32),
    /// Never: the command word reads busy from the start on.
    Never,
}

/// The die's command a transaction's opcode names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command {
    ModeRegisterRead,
    ModeRegisterWrite,
}

impl Command {
    /// The command whose opcode is `opcode`, as the device builds it.
    fn of(opcode: u16) -> Option<Self> {
        [
            (
                commands::mode_register_read(0, Dummy::None).opcode.value(),
                Self::ModeRegisterRead,
            ),
            (
                commands::mode_register_write(0, 0).opcode.value(),
                Self::ModeRegisterWrite,
            ),
        ]
        .into_iter()
        .find_map(|(value, command)| (value == opcode).then_some(command))
    }
}

/// One transaction the port started.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Transaction {
    /// The die's command, or `None` for a value that names none.
    pub command: Option<Command>,
    /// The address phase's value.
    pub address: u32,
    /// The first data word when it started.
    pub output: u32,
    /// The dummy phase's cycles, as the port's words gave them; 0 without
    /// the phase.
    pub dummy_cycles: u32,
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

/// The command port and the PSRAM behind it.
pub struct PsramCommandPort {
    completion: Completion,
    words: Box<[Cell<u32>]>,
    registers: [Cell<u8>; REGISTERS],
    state: Cell<State>,
    /// The first data word a read transaction answers; none after a write.
    input: Cell<Option<u32>>,
    transactions: Cell<Vec<Transaction>>,
}

impl PsramCommandPort {
    /// The port idle over the PSRAM's `registers`, each transaction ending
    /// as `completion` says.
    pub fn new(registers: [u8; REGISTERS], completion: Completion) -> Self {
        Self {
            completion,
            words: (0..WORDS).map(|_| Cell::new(0)).collect(),
            registers: registers.map(Cell::new),
            state: Cell::new(State::Idle { word: None }),
            input: Cell::new(None),
            transactions: Cell::new(Vec::new()),
        }
    }

    /// The mode registers now.
    pub fn registers(&self) -> [u8; REGISTERS] {
        core::array::from_fn(|index| self.registers.get(index).map_or(0, Cell::get))
    }

    /// The transactions started, in order.
    pub fn transactions(&self) -> Vec<Transaction> {
        let transactions = self.transactions.take();
        self.transactions.set(transactions.clone());
        transactions
    }

    /// Told of `write`: a write of the block keeps its word; one of the
    /// command word that sets the user command starts a transaction.
    pub fn written(&self, write: &Write) {
        if write.region != MEMSPI3 {
            return;
        }
        let index = write.offset.get() / 4;
        if let Some(word) = usize::try_from(index)
            .ok()
            .and_then(|index| self.words.get(index))
        {
            word.set(write.word);
        }
        if write.offset != offset!(oer_chips_esp32s31_pac::spi1_mem_s::cmd::OFFSET) {
            return;
        }
        let mut copy: Vec<u32> = self.words.iter().map(Cell::get).collect();
        let Ok(view) = Memspi3Psram::host(&mut copy) else {
            return;
        };
        if !view.cmd_usr_busy() {
            return;
        }
        let transaction = Transaction {
            command: Command::of(view.read_user2().usr_command_value()),
            address: view.read_addr().usr_addr_value(),
            output: view.read_w(Index::constant::<0>()).buf(),
            dummy_cycles: if view.read_user().usr_dummy() {
                view.read_user1()
                    .usr_dummy_cyclelen()
                    .get()
                    .saturating_add(1)
            } else {
                0
            },
        };
        self.start(transaction);
    }

    /// The answer of `read` when it reads the block's command word or its
    /// first data word.
    pub fn answer(&self, read: &Read) -> Option<u32> {
        if read.region != MEMSPI3 {
            return None;
        }
        if read.offset == offset!(oer_chips_esp32s31_pac::spi1_mem_s::cmd::OFFSET) {
            return Some(self.command_word(read.written()));
        }
        if read.offset == offset!(oer_chips_esp32s31_pac::spi1_mem_s::w::OFFSET) {
            return Some(self.input.get().unwrap_or_else(|| read.written()));
        }
        None
    }

    fn start(&self, transaction: Transaction) {
        let mut transactions = self.transactions.take();
        transactions.push(transaction);
        self.transactions.set(transactions);
        let pair = usize::try_from(transaction.address)
            .ok()
            .map(|first| (first, first.checked_add(1)));
        match (transaction.command, pair) {
            (Some(Command::ModeRegisterWrite), Some((first, second))) => {
                let [low, high, ..] = transaction.output.to_le_bytes();
                if let Some(register) = self.registers.get(first) {
                    register.set(low);
                }
                if let Some(register) = second.and_then(|second| self.registers.get(second)) {
                    register.set(high);
                }
                self.input.set(None);
            }
            (Some(Command::ModeRegisterRead), Some((first, second))) => {
                let low = self.registers.get(first).map_or(0, Cell::get);
                let high = second
                    .and_then(|second| self.registers.get(second))
                    .map_or(0, Cell::get);
                self.input
                    .set(Some(u32::from(u16::from_le_bytes([low, high]))));
            }
            _ => self.input.set(None),
        }
        let word = match self.state.get() {
            State::Idle { word } | State::Running { word, .. } => word,
        };
        self.state.set(State::Running {
            word,
            left: self.completion,
        });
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

/// The port alone: the words it does not own read as written.
impl Answers for PsramCommandPort {
    fn written(&self, write: &Write) {
        Self::written(self, write);
    }

    fn answer(&self, read: &Read) -> u32 {
        Self::answer(self, read).unwrap_or_else(|| read.written())
    }
}
