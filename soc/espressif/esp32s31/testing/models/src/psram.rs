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
use oer_portable_bus_contracts_command_port::Dummy;

use oer_ip_ap_memory_octal_psram_model::{Command, Die, REGISTERS};
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{Answers, BlockFacts, BlockWords, Read, Region, Write, offset};
use oer_portable_values_address_space::Offset;

use oer_ip_espressif_spi1_mem_c_block::registers as flash;
use oer_ip_espressif_spi1_mem_c_model::{CommandPort, Foreign};
use oer_ip_espressif_spi1_mem_s_block::registers as psram;

use crate::regions::memspi3::REGION as MEMSPI3;

/// The word of the port's chip selects.
const SELECT: Offset = offset!(psram::misc::OFFSET);

/// The model of a command port reads the words of the flash's by its unit's view. Those of the PSRAM's lie alike, so it
/// stands for both.
const _: () = {
    macro_rules! alike {
        ($($word:ident: $($name:ident)+;)+) => {
            $($(
                if flash::$word::$name as u64 != psram::$word::$name as u64 {
                    panic!("the two command ports differ in a word that the model reads");
                }
            )+)+
        };
    }
    alike! {
        cmd: OFFSET BUSY USR_MASK;
        addr: OFFSET USR_ADDR_VALUE_MASK;
        user: OFFSET USR_DUMMY_MASK USR_MISO_MASK;
        user1: OFFSET USR_DUMMY_CYCLELEN_MASK;
        user2: OFFSET USR_COMMAND_VALUE_MASK;
        miso_dlen: OFFSET USR_MISO_DBITLEN_MASK;
        w: OFFSET;
    }
};

/// One transaction the port started.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Transaction {
    /// The die's command, or `None` for an opcode that names none.
    pub command: Option<Command>,
    /// The address phase's value.
    pub address: u32,
    /// The first data word when it started.
    pub output: u32,
    /// The dummy phase, as the port's words gave it.
    pub dummy: Dummy,
}

/// The command port and the die behind it.
pub struct Psram {
    port: CommandPort,
    die: Die,
    transactions: Cell<Vec<Transaction>>,
    wrong: Cell<bool>,
}

impl Psram {
    /// The port idle over the die's `registers`, a transaction ending as `ends` says of a command.
    pub fn new(registers: [u8; REGISTERS], ends: HostIdle) -> Self {
        Self::beside(registers, ends, &[])
    }

    /// The same, the port beside the commands `foreign`.
    pub fn beside(registers: [u8; REGISTERS], ends: HostIdle, foreign: &'static [Foreign]) -> Self {
        Self {
            port: CommandPort::beside(MEMSPI3, ends, foreign),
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

    /// Whether the die is in half sleep.
    pub fn is_asleep(&self) -> bool {
        self.die.is_asleep()
    }

    /// The transactions started, in order.
    pub fn transactions(&self) -> Vec<Transaction> {
        let transactions = self.transactions.take();
        self.transactions.set(transactions.clone());
        transactions
    }

    /// Told of `write`, which stands in `block`: a transaction that it
    /// starts runs on the die.
    pub fn written(&self, block: &BlockWords<'_>, write: &Write) {
        if write.region == MEMSPI3
            && write.offset == SELECT
            && write.value & (psram::misc::CS_KEEP_ACTIVE_MASK | psram::misc::CS1_DIS_MASK)
                == psram::misc::CS_KEEP_ACTIVE_MASK
        {
            self.die.chip_select_held_low();
        }
        let Some(started) = self.port.written(block, write) else {
            return;
        };
        let command = Command::of(started.opcode);
        let mut transactions = self.transactions.take();
        transactions.push(Transaction {
            command,
            address: started.address,
            output: started.output.first().copied().unwrap_or(0),
            dummy: started.dummy,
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

    /// `read` comes: the port's command word and its data words are put into `block`.
    pub fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.port.read(block, read);
    }
}

/// The port alone: the words it does not own read as written.
impl Answers for Psram {
    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        Self::read(self, block, read);
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        Self::written(self, block, write);
    }

    fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
        crate::facts::of(region)
    }
}
