//! The command port of an MSPI controller, `SPI1` to the flash and `MEMSPI3` to the PSRAM, for the
//! journal of register accesses: one device at either block. It answers the writes to the block's
//! words and names no device behind it.
//!
//! - A write of the command word that sets its user command starts a transaction. The model takes it
//!   from the block's words, read by the PAC's accessors ([`Started`]). The composition hands it to
//!   the device behind the port and gives the port what the device answered ([`CommandPort::load`]).
//! - The command word reads as written while the transaction runs, by the run's time since its start,
//!   and every command's bit clear once it ended.
//! - The data words read what the device answered once the transaction ended, and as written while it
//!   runs or where nothing was answered.
//! - A command that the code under test did not start ([`Foreign`]) sets its bit over its time.
//! - The controller's reset ([`CommandPort::reset`]) ends a running transaction.
//! - Every other word of the block reads as written.
//!
//! No record measured a transaction alone. Its cycles over its clock are some hundreds of
//! nanoseconds, under a microsecond at the PSRAM's 250 MHz and a few at the flash's 80 MHz, so a
//! length is made up for a test.
//!
//! SOURCE: ESP_IDF_4D59230D_SOC_ESP32S31_REGISTER_SOC_SPI1_MEM_C_REG_H_L16 (the user command's bit starts
//! an operation and is cleared once it is done; the types `spi1-mem-c` and `spi1-mem-s` have the same
//! word, every command's bit self-clearing).

use core::cell::Cell;

use oer_portable_bus_contracts_command_port::Dummy;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{BlockWords, Read, Region, RunInstant, Write, offset};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::{Index, bits::U32};
use oer_soc_espressif_esp32s31_pac::{spi1_mem_c as flash, spi1_mem_s as psram};

use flash::{Spi1Flash, cmd, w};

#[cfg(test)]
mod tests;

/// The port's data words.
pub const DATA_WORDS: usize = 16;

/// The words and fields that the model reads lie alike in both blocks, so it reads either by the one's
/// view.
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

/// One transaction the port started, as its words held it: each a field of the command's wire format,
/// or a count of the port's cycles or bits.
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
    /// The last bit of the input phase; none without the phase.
    pub input: Option<Index<1024>>,
}

/// Commands that the code under test did not start, as an earlier stage or the cache's own way to the
/// memory leaves them: their bits of the command word, set over a stretch of the run's time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Foreign {
    /// The bits, of the word's commands.
    pub bits: u32,
    pub begins: Begins,
    /// How long they stand from there.
    pub lasts: Duration,
}

/// When a command of another's begins.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Begins {
    /// This long into the run.
    At(Duration),
    /// As the first word of a transaction is set up: between the look that found the port idle and the
    /// start.
    WithTheSetUp,
}

/// The place of a phase's last cycle or bit, as the port's `field` holds it.
fn last<const WIDTH: u32, const N: usize>(field: U32<WIDTH>) -> Option<Index<N>> {
    Index::new(usize::try_from(field.get()).ok()?).ok()
}

/// The command port.
#[derive(Debug)]
pub struct CommandPort {
    region: Region,
    ends: HostIdle,
    foreign: &'static [Foreign],
    /// When the last transaction started; none before the first and behind a reset.
    started: Cell<Option<RunInstant>>,
    /// When a word of the block but the command's was first written; none before.
    set_up: Cell<Option<RunInstant>>,
    /// The data words the device answered; none when it answered nothing.
    input: Cell<Option<[u32; DATA_WORDS]>>,
}

impl CommandPort {
    /// The port idle at the journal's `region`, a transaction ending as `ends` says of a command.
    pub const fn new(region: Region, ends: HostIdle) -> Self {
        Self::beside(region, ends, &[])
    }

    /// The same beside the commands `foreign`.
    pub const fn beside(region: Region, ends: HostIdle, foreign: &'static [Foreign]) -> Self {
        Self {
            region,
            ends,
            foreign,
            started: Cell::new(None),
            set_up: Cell::new(None),
            input: Cell::new(None),
        }
    }

    /// The controller's reset, whose words the caller puts at their reset values: a running transaction
    /// ends, and what the device answered is gone.
    pub fn reset(&self) {
        self.started.set(None);
        self.input.set(None);
    }

    /// Told of `write`, which stands in `block`: one of the command word that sets the user command
    /// starts a transaction, which it returns.
    pub fn written(&self, block: &BlockWords<'_>, write: &Write) -> Option<Started> {
        if write.region != self.region {
            return None;
        }
        if write.offset != offset!(cmd::OFFSET) {
            self.set_up.set(self.set_up.get().or(Some(write.now)));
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
            output: Index::<DATA_WORDS>::array().map(|index| view.read_w(index).buf()),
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
        self.started.set(Some(write.now));
        Some(started)
    }

    /// What the device behind the port answers to the transaction just started: its data words, or
    /// `None`.
    pub fn load(&self, input: Option<[u32; DATA_WORDS]>) {
        self.input.set(input);
    }

    /// `read` comes: the command word, or one of the data words that the device answered, is put into
    /// `block`.
    pub fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        if read.region != self.region {
            return;
        }
        let ended = self.ends.idle(read.now, self.started.get());
        if read.offset == offset!(cmd::OFFSET) {
            let own = if ended {
                read.word & !cmd::BUSY
            } else {
                read.word
            };
            block.set(read.offset, own | self.foreign_bits(read.now));
            return;
        }
        let data = read.offset.get().checked_sub(offset!(w::OFFSET).get());
        let data = data.and_then(|bytes| usize::try_from(bytes / 4).ok());
        if ended
            && let Some(index) = data.and_then(|index| Index::<DATA_WORDS>::new(index).ok())
            && let Some(input) = self.input.get()
        {
            block.set(read.offset, index.read(&input));
        }
    }

    /// The bits of the other commands that stand at `now`.
    fn foreign_bits(&self, now: RunInstant) -> u32 {
        let stands = |one: &&Foreign| {
            let since = match one.begins {
                Begins::At(at) => now.as_micros().checked_sub(at.as_micros()),
                Begins::WithTheSetUp => self
                    .set_up
                    .get()
                    .and_then(|at| now.checked_duration_since(at))
                    .map(|passed| passed.as_micros()),
            };
            since.is_some_and(|passed| passed < one.lasts.as_micros())
        };
        self.foreign
            .iter()
            .filter(stands)
            .fold(0, |bits, one| bits | one.bits)
    }
}
