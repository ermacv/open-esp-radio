//! The PSRAM die the package wires to `MEMSPI3`'s command port, as the
//! composition of the two units' host models: the port's model turns the
//! writes to its words into the transaction it starts, the die's model
//! answers it, and the port's first data word reads the answer.
//!
//! The composition records each transaction started: the die's command
//! its opcode names, the address, the output word and the dummy cycles,
//! as the port's words gave them.
//!
//! What is read of the memory can be told to be wrong ([`Psram::read_wrong`]):
//! the read strobe at a point where the port does not hear the die. A mode
//! register read stays right.

use alloc::vec::Vec;
use core::cell::Cell;

use oer_ip_ap_memory_octal_psram_model::{Command, Die, REGISTERS};
use oer_portable_machine_model::{Answers, Read, Write};
use oer_soc_espressif_esp32s31_ip_memspi3_model::{CommandPort, Completion};

use crate::regions::memspi3::REGION as MEMSPI3;

/// One transaction the port started.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Transaction {
    /// The die's command, or `None` for an opcode that names none.
    pub command: Option<Command>,
    /// The address phase's value.
    pub address: u32,
    /// The first data word when it started.
    pub output: u32,
    /// The dummy phase's cycles, as the port's words gave them; 0 without
    /// the phase.
    pub dummy_cycles: u32,
}

/// The command port and the die behind it.
pub struct Psram {
    port: CommandPort,
    die: Die,
    transactions: Cell<Vec<Transaction>>,
    wrong: Cell<bool>,
}

impl Psram {
    /// The port idle over the die's `registers`, each transaction ending
    /// as `completion` says.
    pub fn new(registers: [u8; REGISTERS], completion: Completion) -> Self {
        Self {
            port: CommandPort::new(MEMSPI3, completion),
            die: Die::new(registers),
            transactions: Cell::new(Vec::new()),
            wrong: Cell::new(false),
        }
    }

    /// Whether one bit of what is read of the memory is wrong from here on.
    pub fn read_wrong(&self, wrong: bool) {
        self.wrong.set(wrong);
    }

    /// The die's mode registers now.
    pub fn registers(&self) -> [u8; REGISTERS] {
        self.die.registers()
    }

    /// The transactions started, in order.
    pub fn transactions(&self) -> Vec<Transaction> {
        let transactions = self.transactions.take();
        self.transactions.set(transactions.clone());
        transactions
    }

    /// Told of `write`: the port keeps its word, and a transaction it
    /// starts runs on the die.
    pub fn written(&self, write: &Write) {
        let Some(started) = self.port.written(write) else {
            return;
        };
        let command = Command::of(started.opcode);
        let mut transactions = self.transactions.take();
        transactions.push(Transaction {
            command,
            address: started.address,
            output: started.output.first().copied().unwrap_or(0),
            dummy_cycles: started.dummy_cycles,
        });
        self.transactions.set(transactions);
        let mut answer = self
            .die
            .transact(started.opcode, started.address, &started.output);
        if self.wrong.get()
            && command == Some(Command::SyncRead)
            && let Some(last) = answer.as_mut().and_then(|answer| answer.last_mut())
        {
            *last ^= 1;
        }
        self.port.load(answer);
    }

    /// The answer of `read` when it reads the port's command word or one
    /// of its data words.
    pub fn answer(&self, read: &Read) -> Option<u32> {
        self.port.answer(read)
    }
}

/// The port alone: the words it does not own read as written.
impl Answers for Psram {
    fn written(&self, write: &Write) {
        Self::written(self, write);
    }

    fn answer(&self, read: &Read) -> u32 {
        Self::answer(self, read).unwrap_or_else(|| read.written())
    }
}
