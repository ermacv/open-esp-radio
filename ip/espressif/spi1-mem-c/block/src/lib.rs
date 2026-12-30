#![no_std]
#![forbid(unsafe_code)]

//! Espressif's command port to the flash (the vendor's `SPI1_MEM_C`, the
//! flash controller's command side): the device [`FlashCommandPort`] over
//! the unit's one division, its user transactions, each a
//! [`Transaction`] of [`SpiMode`] the device behind it builds, to the chip
//! select its composition gives beside it (the facts' `attach`: the block
//! names no device's select), and its half of the flash's input timing.
//!
//! A transaction is a value of the port, in three views, each with only
//! the operations its state has:
//!
//! - [`Idle`]: no command of the command word runs, so the phases may
//!   change; [`FlashCommandPort::idle`] gives it, or lends the port back
//!   while one runs;
//! - [`Running`]: [`Idle::start`] gives it once the hardware takes the
//!   start, or gives the idle view back;
//! - [`Ended`]: [`Running::end`] gives it once every command of the word
//!   ended, or gives the running view back; it reads the input.
//!
//! Each refusal returns what was lent, so its caller asks again under its
//! own wait. The command word's other commands (the flash's own read,
//! erase, program and status commands) self-clear as the user command
//! does; a view waits for all of them.
//!
//! SOURCE(esp32s31): pinned rev0 ROM (esp-rom-elfs 20260528, SHA-256
//! a52ad751...ab87), Blobray function records of `_esp_rom_spiflash_read`
//! @0x2f80f0c2 (`USER.USR_MOSI` cleared, `USER.USR_MISO` set, `USER2` an
//! 8-bit command), `esp_rom_spi_set_rd_cmd_bit_len` @0x2f80e020
//! (`USER.USR_ADDR`/`USER1.USR_ADDR_BITLEN` and `USER.USR_DUMMY`/
//! `USER1.USR_DUMMY_CYCLELEN`, zero dummy cycles leaving the length 0) and
//! `SPI_read_data` @0x2f80e24a (`ADDR`, `MISO_DLEN` (bits − 1),
//! `CMD.USR`, the data words); ESP-IDF 4d80c1b2
//! `components/esp_hal_mspi/esp32s31/include/hal/spimem_flash_ll.h:500-504`
//! (the chip select: the selected line's disable cleared, the other's
//! set) and `:512-538` (the read mode: `CTRL`'s QIO, QUAD, DIO and DUAL
//! reads cleared and its fast read set, then the mode's one bit; the slow
//! read clears the fast read) and `:561-582` (the input's and the output's
//! phase and length less one),
//! `components/soc/esp32s31/register/soc/spi1_mem_c_reg.h` (`USER`'s
//! `FWRITE_DUAL`, `FWRITE_QUAD`, `FWRITE_DIO` and `FWRITE_QIO`: the lines
//! of a write's address and data phases), and
//! `components/soc/esp32s31/register/soc/spi1_mem_c_reg.h:16` (`USR`
//! self-clears when the command completes).

#[cfg(test)]
extern crate std;

use oer_portable_bus_contracts_command_port::{
    AddressPhase, ChipSelectLine, Data, Dummy, INPUT_WORDS, OUTPUT_WORDS, SpiMode, Transaction,
};
use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{Index, bits::U32};

use registers::CommandPort;

/// The registers and the divisions, rendered from the unit's facts.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "generated, for good: the value form of a one-bit field (`assign_`) takes the bit's value, one fact and not a choice of behaviour; a literal has the pair without an argument"
)]
pub mod registers {
    include!(concat!(env!("OUT_DIR"), "/registers.rs"));
}

#[cfg(test)]
mod tests;

/// The port's first data word.
const FIRST_WORD: Index<INPUT_WORDS> = Index::constant::<0>();

/// The flash's command port.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct FlashCommandPort<P: Placement> {
    words: CommandPort<P>,
}

impl<P: Placement> FlashCommandPort<P> {
    /// The device over its part, untouched.
    pub const fn new(words: CommandPort<P>) -> Self {
        Self { words }
    }

    /// The port with no command of its command word running, or the port
    /// lent back while one runs.
    ///
    /// # Errors
    ///
    /// A command runs: the port, lent back.
    pub fn idle(&mut self) -> Result<Idle<'_, P>, &mut Self> {
        if self.busy() {
            Err(self)
        } else {
            Ok(Idle { port: self })
        }
    }

    /// Whether the port's words read as [`Self::set_up`] writes them, and
    /// it sends no continuous-mode bits from its status word
    /// (`RD_STATUS.WB_MODE_EN`, which the model lets no one write and the
    /// controller's reset clears): a read of this port sends them in its
    /// address phase. It writes nothing.
    pub fn compare(&self) -> Words {
        let clock = self.words.read_clock();
        let undivided = clock.clk_equ_sysclk()
            && clock.clkcnt_n() == 0
            && clock.clkcnt_h() == 0
            && clock.clkcnt_l() == 0;
        let timing = self.words.read_timing_cali();
        let untuned = !timing.timing_cali() && timing.extra_dummy_cyclelen().get() == 0;
        if undivided && untuned && !self.words.read_rd_status().wb_mode_en() {
            Words::Equal
        } else {
            Words::Differs
        }
    }

    /// Write the port's set-up: its clock, its source undivided, and no
    /// input timing (no extra dummy cycle, its calibration off). A
    /// transaction's phases, mode and chip select are written for each
    /// transaction ([`Idle::configure`]), so they are no set-up.
    ///
    /// Two fields the controller's reset changes are not written and not
    /// compared: `CTRL.RESANDRES` (0 to 1) and `CTRL1.CS_HOLD_DLY_RES`
    /// (511 to 1023). They are parameters of the commands `RES`, `DP`,
    /// `HPM` and `PES`, which this port never starts; the ROM writes both
    /// right before it starts one and relies on no earlier value, and an
    /// operation that sends such a command writes its own.
    ///
    /// SOURCE(esp32s31): pinned rev0 ROM, Blobray function record of
    /// `SPI_WakeUp` @0x2f80e410 (`CTRL1` at 0x2f80e420, `RESANDRES`
    /// cleared at 0x2f80e434, `CMD.FLASH_RES` started at 0x2f80e43a);
    /// ESP-IDF 4d80c1b2
    /// `components/soc/esp32s31/register/soc/spi1_mem_c_reg.h:271-275`
    /// (`RESANDRES` joins `FLASH_RES`) and `:347-350` (the wait after
    /// those commands, in 128 clocks); HW_S31_FLASH_RECORD_WORDS_20261221
    /// (both fields before and after the reset).
    pub fn set_up(&mut self) {
        self.clock_undivided();
        self.set_timing(U32::constant::<0>());
    }

    /// Whether any command of the command word still runs: the user
    /// command or any other the word starts, each self-clearing.
    fn busy(&self) -> bool {
        let cmd = self.words.read_cmd();
        cmd.flash_pe()
            || cmd.usr()
            || cmd.flash_hpm()
            || cmd.flash_res()
            || cmd.flash_dp()
            || cmd.flash_ce()
            || cmd.flash_be()
            || cmd.flash_se()
            || cmd.flash_pp()
            || cmd.flash_wrsr()
            || cmd.flash_rdsr()
            || cmd.flash_rdid()
            || cmd.flash_wrdi()
            || cmd.flash_wren()
            || cmd.flash_read()
    }

    /// Clock the port at the sweep's rate: the undivided system clock.
    pub fn select_tuning_clock(&mut self) {
        self.clock_undivided();
    }

    fn clock_undivided(&mut self) {
        self.words.modify_clock(|w| {
            w.set_clk_equ_sysclk()
                .set_clkcnt_n(0)
                .set_clkcnt_h(0)
                .set_clkcnt_l(0);
        });
    }

    /// Take the dummy phase's input on the port's clock.
    pub fn select_dummy_input(&mut self) {
        self.words.modify_ctrl(|w| {
            w.set_fdummy_rin();
        });
    }

    /// Set the port's timing: `extra_dummy` cycles, its calibration on
    /// with any and off without; the cache's controller latches the delay
    /// path the two share, this port has no update of its own.
    pub fn set_timing(&mut self, extra_dummy: U32<3>) {
        self.words.modify_timing_cali(|w| {
            w.assign_timing_cali(extra_dummy.get() != 0)
                .set_extra_dummy_cyclelen(extra_dummy);
        });
    }
}

#[cfg(test)]
impl<'a> FlashCommandPort<oer_portable_machine_mmio::Host<'a>> {
    /// The port over host memory from the instance's base.
    pub fn host(words: &'a mut [u32]) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
        Ok(Self::new(CommandPort::host(words)?))
    }
}

/// What a compare of the port's words with its set-up found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Words {
    /// Every word reads as the set-up writes it.
    Equal,
    /// A word reads otherwise.
    Differs,
}

/// The port while no command runs: its phases may be set.
#[must_use = "an idle port starts nothing until it is started"]
pub struct Idle<'a, P: Placement> {
    port: &'a mut FlashCommandPort<P>,
}

impl<'a, P: Placement> Idle<'a, P> {
    /// Set `transaction` up to its start: its mode, its phases and
    /// address, its output word and length or its input's length, and
    /// `select`, the chip select its composition wired the device to,
    /// active alone. Each phase is enabled with its length less one, or
    /// disabled with zero; the lengths' types hold every length the fields
    /// take, a fact the build checks. The mode's lines are the control
    /// word's for a read and the user word's for an output, which a
    /// transaction without one leaves on one line.
    pub fn configure(&mut self, transaction: &Transaction<SpiMode>, select: ChipSelectLine) {
        let words = &mut self.port.words;
        let mode = transaction.mode;
        // The vendor's modes: the single read with dummy cycles is the
        // fast read, without them the slow read.
        let fast = !(mode == SpiMode::Single && transaction.dummy == Dummy::None);
        words.modify_ctrl(|w| {
            w.assign_fread_qio(mode == SpiMode::QuadIo)
                .assign_fread_quad(mode == SpiMode::QuadOutput)
                .assign_fread_dio(mode == SpiMode::DualIo)
                .assign_fread_dual(mode == SpiMode::DualOutput)
                .assign_fastrd_mode(fast);
        });
        let opcode = transaction.opcode;
        words.modify_user2(|w| {
            w.set_usr_command_bitlen(U32::from(opcode.last_bit()))
                .set_usr_command_value(opcode.value());
        });
        let output = matches!(transaction.data, Data::Out { .. } | Data::OutBlock(_));
        words.modify_user(|w| {
            w.set_usr_command()
                .assign_fwrite_qio(output && mode == SpiMode::QuadIo)
                .assign_fwrite_quad(output && mode == SpiMode::QuadOutput)
                .assign_fwrite_dio(output && mode == SpiMode::DualIo)
                .assign_fwrite_dual(output && mode == SpiMode::DualOutput);
            match transaction.address {
                AddressPhase::None => w.clear_usr_addr(),
                AddressPhase::Bits { .. } => w.set_usr_addr(),
            };
            match transaction.data {
                Data::None => w.clear_usr_mosi().clear_usr_miso(),
                Data::Out { .. } | Data::OutBlock(_) => w.set_usr_mosi().clear_usr_miso(),
                Data::In { .. } => w.clear_usr_mosi().set_usr_miso(),
            };
            match transaction.dummy {
                Dummy::None => w.clear_usr_dummy(),
                Dummy::Cycles(_) => w.set_usr_dummy(),
            };
        });
        let (address_bitlen, address) = match transaction.address {
            AddressPhase::None => (U32::constant::<0>(), None),
            AddressPhase::Bits { last_bit, value } => (U32::from(last_bit), Some(value)),
        };
        let dummy = match transaction.dummy {
            Dummy::None => U32::constant::<0>(),
            Dummy::Cycles(last) => U32::from(last),
        };
        words.modify_user1(|w| {
            w.set_usr_addr_bitlen(address_bitlen)
                .set_usr_dummy_cyclelen(dummy);
        });
        if let Some(address) = address {
            words.modify_addr(|w| {
                w.set_usr_addr_value(address);
            });
        }
        let (output, input, word) = match transaction.data {
            Data::None => (U32::constant::<0>(), U32::constant::<0>(), None),
            Data::Out { last_bit, word } => (U32::from(last_bit), U32::constant::<0>(), Some(word)),
            Data::OutBlock(_) => (
                U32::from(Index::<512>::constant::<{ OUTPUT_WORDS * 32 - 1 }>()),
                U32::constant::<0>(),
                None,
            ),
            Data::In { last_bit } => (U32::constant::<0>(), U32::from(last_bit), None),
        };
        words.modify_mosi_dlen(|w| {
            w.set_usr_mosi_dbitlen(output);
        });
        words.modify_miso_dlen(|w| {
            w.set_usr_miso_dbitlen(input);
        });
        if let Some(word) = word {
            words.write_w(FIRST_WORD, word);
        }
        if let Data::OutBlock(block) = transaction.data {
            for (index, word) in Index::<OUTPUT_WORDS>::every().zip(block) {
                words.write_w(index, word);
            }
        }
        words.modify_misc(|w| {
            w.assign_cs0_dis(select != ChipSelectLine::Zero)
                .assign_cs1_dis(select != ChipSelectLine::One);
        });
    }

    /// Start the transaction.
    ///
    /// # Errors
    ///
    /// The hardware did not take the start: the idle view, given back.
    pub fn start(self) -> Result<Running<'a, P>, Self> {
        match self.port.words.start_cmd_usr() {
            Ok(()) => Ok(Running { port: self.port }),
            Err(_) => Err(self),
        }
    }
}

/// The port while its transaction runs.
#[must_use = "a running transaction is awaited to its end"]
pub struct Running<'a, P: Placement> {
    port: &'a mut FlashCommandPort<P>,
}

impl<'a, P: Placement> Running<'a, P> {
    /// The transaction's end: no command of the word runs.
    ///
    /// # Errors
    ///
    /// A command still runs: the running view, given back.
    pub fn end(self) -> Result<Ended<'a, P>, Self> {
        if self.port.busy() {
            Err(self)
        } else {
            Ok(Ended { port: self.port })
        }
    }
}

/// The port after its transaction ended.
pub struct Ended<'a, P: Placement> {
    port: &'a mut FlashCommandPort<P>,
}

impl<P: Placement> Ended<'_, P> {
    /// The transaction's input data word at `index`.
    pub fn word(&self, index: Index<INPUT_WORDS>) -> u32 {
        self.port.words.read_w(index).buf()
    }
}
