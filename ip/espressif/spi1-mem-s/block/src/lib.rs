#![no_std]
#![forbid(unsafe_code)]

//! Espressif's command port to the PSRAM (the vendor's `PSRAM_MSPI1`): the
//! device [`PsramCommandPort`] over the unit's one division, its
//! bus clock and its user transactions, each a
//! [`Transaction`](oer_portable_bus_contracts_command_port::Transaction) the device
//! behind it builds, to the chip select its composition gives beside it
//! (the facts' `attach`: the block names no device's select).
//!
//! A transaction is a value of the port, in three views, each with only
//! the operations its state has:
//!
//! - [`Idle`]: no transaction runs, so its phases may change;
//!   [`PsramCommandPort::idle`] gives it, or lends the port back while one
//!   runs;
//! - [`Running`]: [`Idle::start`] gives it once the hardware takes the
//!   start, or gives the idle view back;
//! - [`Ended`]: [`Running::end`] gives it once the transaction ends, or
//!   gives the running view back; it reads the input.
//!
//! Each refusal returns what was lent, so its caller asks again under its
//! own wait. Each view's step reads the command word once.
//!
//! SOURCE(esp32s31): pinned rev0 ROM (esp-rom-elfs 20260528, SHA-256
//! a52ad751...ab87), Blobray function records of `esp_rom_spi_set_op_mode`
//! @0x2f811334 (mode 7: the default `esp_rom_spi_reset_rw_mode` with flag
//! 0, then `CTRL` octal command, address and data, fast read; `DDR`
//! enabled, its command DDR not disabled), `esp_rom_spi_reset_rw_mode`
//! @0x2f811304 (flag 0: `CTRL`'s quad, dual, DIO, QIO and octal read modes
//! and `USER`'s write modes cleared) and `esp_rom_spi_cmd_config`
//! @0x2f8114b6 (each phase enabled with its length − 1, or disabled with
//! length 0; the address written when an address phase is set; the data
//! words not read by the ROM beyond the 16 bits sent; with no address
//! phase, @0x2f8115b6-0x2f8115ca, the four-byte flag untouched; with
//! another length than 32 bits, @0x2f8115b0-0x2f8115b2, the flag
//! cleared). Mode 7 is
//! `OPI_DTR`: ESP-IDF 4d80c1b2
//! `components/esp_rom/include/esp_rom_spiflash.h:24-37` and
//! `components/esp_hal_mspi/esp32s31/include/hal/psram_ctrlr_ll.h:741`,
//! esp-hal 1f646c5 `esp-hal/src/psram/oct_hex.rs:332`. The ROM's
//! four-byte address flag (`CACHE_FCTRL.CACHE_USR_ADDR_4BYTE`) also
//! controls user commands on this port: it must accompany a 32-bit
//! address. SOURCE(esp32s31): HW5_PSRAM_USER_ADDRESS_20261026, runs
//! hw5-20261026-density-04/05; `esp_rom_spi_cmd_config`
//! @0x2f811516-0x2f811524 sets the flag for 32 bits.

#[cfg(test)]
extern crate std;

use oer_portable_bus_contracts_command_port::{
    AddressPhase, ChipSelectLine, Data, Dummy, INPUT_WORDS, OUTPUT_WORDS, OctalDdr, Transaction,
};
use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{Index, bits::U32};

use registers::{
    CommandPort,
    dictionaries::{ChipSelect, DdrCommandEdge, MspiClockDivision},
};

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

/// The divider from the port's source clock to its bus clock: the source
/// undivided, or divided by two to 256. Its fields are the clock word's:
/// N = div − 1 and L = N, H = div / 2 − 1.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_mspi/esp32s31/include/hal/psram_ctrlr_ll.h:487-503`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClockDivider {
    /// The source clock itself.
    Undivided,
    /// The source divided: the clock word's N (and L) and H.
    Divided { n: u8, h: u8 },
}

impl ClockDivider {
    /// The divider by `divisor`, or `None` for zero or a divisor past 256,
    /// which the clock word's eight-bit count cannot hold. Built in a const
    /// item from the two rates, a build refuses one it does not admit.
    pub const fn new(divisor: u32) -> Option<Self> {
        match divisor {
            0 => None,
            1 => Some(Self::Undivided),
            _ => match (divisor.checked_sub(1), (divisor / 2).checked_sub(1)) {
                (Some(n), Some(h)) => match (n.to_be_bytes(), h.to_be_bytes()) {
                    ([0, 0, 0, n], [0, 0, 0, h]) => Some(Self::Divided { n, h }),
                    _ => None,
                },
                _ => None,
            },
        }
    }

    /// The clock word's three counts and its division.
    const fn fields(self) -> (MspiClockDivision, u8, u8) {
        match self {
            Self::Undivided => (MspiClockDivision::Undivided, 0, 0),
            Self::Divided { n, h } => (MspiClockDivision::Divided, n, h),
        }
    }
}

/// The port's first data word.
const FIRST_WORD: Index<16> = Index::constant::<0>();

/// The PSRAM's command port.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct PsramCommandPort<P: Placement> {
    words: CommandPort<P>,
}

impl<P: Placement> PsramCommandPort<P> {
    /// The device over its part, untouched.
    pub const fn new(words: CommandPort<P>) -> Self {
        Self { words }
    }

    /// Clock the port's bus at its source divided by `divider`.
    pub fn set_clock(&mut self, divider: ClockDivider) {
        let (division, n, h) = divider.fields();
        self.words.modify_clock(|w| {
            w.set_clk_equ_sysclk(division)
                .set_clkcnt_n(n)
                .set_clkcnt_h(h)
                .set_clkcnt_l(n);
        });
    }

    /// The port with no transaction running, or the port lent back while
    /// one runs.
    ///
    /// # Errors
    ///
    /// A transaction runs: the port, lent back.
    pub fn idle(&mut self) -> Result<Idle<'_, P>, &mut Self> {
        if self.words.cmd_usr_busy() {
            Err(self)
        } else {
            Ok(Idle { port: self })
        }
    }
}

/// The port while no transaction runs: its phases may be set.
#[must_use = "an idle port starts nothing until it is started"]
pub struct Idle<'a, P: Placement> {
    port: &'a mut PsramCommandPort<P>,
}

impl<'a, P: Placement> Idle<'a, P> {
    /// Hold `select` low with nothing sent, until [`Self::let_chip_select_go`].
    ///
    /// SOURCE(esp32s31): ESP-IDF v6.1
    /// `components/esp_hal_mspi/esp32s31/include/hal/psram_ctrlr_ll.h:947-966`
    /// (`psram_ctrlr_ll_half_sleep_wakeup`).
    pub fn hold_chip_select(&mut self, select: ChipSelectLine) {
        self.port.words.modify_misc(|w| {
            w.set_cs_keep_active();
        });
        self.select(select);
    }

    /// No chip select held low with nothing sent, and none active: the next transaction names its own.
    ///
    /// SOURCE(esp32s31): as [`Self::hold_chip_select`]; he leaves the other line active, which nothing
    /// is sent to.
    pub fn let_chip_select_go(&mut self) {
        self.port.words.modify_misc(|w| {
            w.set_cs1_dis(ChipSelect::Disabled)
                .set_cs0_dis(ChipSelect::Disabled);
        });
        self.port.words.modify_misc(|w| {
            w.clear_cs_keep_active();
        });
    }

    fn select(&mut self, select: ChipSelectLine) {
        let (cs0, cs1) = match select {
            ChipSelectLine::Zero => (ChipSelect::Active, ChipSelect::Disabled),
            ChipSelectLine::One => (ChipSelect::Disabled, ChipSelect::Active),
        };
        self.port.words.modify_misc(|w| {
            w.set_cs1_dis(cs1).set_cs0_dis(cs0);
        });
    }

    /// Set `transaction` up to its start: its mode, its phases and
    /// address (the effects of the ROM's `esp_rom_spi_set_op_mode(3, …)`
    /// and `esp_rom_spi_cmd_config(3, …)`), its output word, and `select`,
    /// the chip select its composition wired the device to, active alone.
    /// Each phase is enabled with its length less one, or disabled with
    /// zero; the lengths' types hold every length the fields take, a fact
    /// the build checks.
    pub fn configure(&mut self, transaction: &Transaction<OctalDdr>, select: ChipSelectLine) {
        self.set_octal_ddr_mode();
        let words = &mut self.port.words;
        let opcode = transaction.opcode;
        words.modify_user2(|w| {
            w.set_usr_command_bitlen(U32::from(opcode.last_bit()))
                .set_usr_command_value(opcode.value());
        });
        words.modify_user(|w| {
            w.set_usr_command();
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
            AddressPhase::Bits { last_bit, value } => {
                (U32::from(last_bit), Some((last_bit, value)))
            }
        };
        let dummy = match transaction.dummy {
            Dummy::None => U32::constant::<0>(),
            Dummy::Cycles(last) => U32::from(last),
        };
        words.modify_user1(|w| {
            w.set_usr_addr_bitlen(address_bitlen)
                .set_usr_dummy_cyclelen(dummy);
        });
        if let Some((last_bit, value)) = address {
            words.modify_addr(|w| {
                w.set_usr_addr_value(value);
            });
            // The four-byte flag accompanies a 32-bit address and is
            // cleared for another length.
            words.modify_cache_fctrl(|w| {
                if last_bit.get() == 31 {
                    w.set_cache_usr_addr_4byte();
                } else {
                    w.clear_cache_usr_addr_4byte();
                }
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
        self.select(select);
    }

    /// Put the port in octal DDR mode: the effects of the ROM's
    /// `esp_rom_spi_set_op_mode(3, OPI_DTR)`.
    fn set_octal_ddr_mode(&mut self) {
        let words = &mut self.port.words;
        words.modify_ctrl(|w| {
            w.clear_fcmd_quad()
                .clear_fread_dual()
                .clear_fread_quad()
                .clear_fread_dio()
                .clear_fread_qio()
                .set_fdout_oct()
                .set_fdin_oct()
                .set_faddr_oct()
                .set_fcmd_oct()
                .set_fastrd_mode();
        });
        words.modify_user(|w| {
            w.clear_fwrite_dual()
                .clear_fwrite_quad()
                .clear_fwrite_dio()
                .clear_fwrite_qio();
        });
        words.modify_ddr(|w| {
            w.set_cmd_dis(DdrCommandEdge::Dual).set_en();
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
    port: &'a mut PsramCommandPort<P>,
}

impl<'a, P: Placement> Running<'a, P> {
    /// The transaction's end.
    ///
    /// # Errors
    ///
    /// The transaction still runs: the running view, given back.
    pub fn end(self) -> Result<Ended<'a, P>, Self> {
        if self.port.words.cmd_usr_busy() {
            Err(self)
        } else {
            Ok(Ended { port: self.port })
        }
    }
}

/// The port after its transaction ended.
pub struct Ended<'a, P: Placement> {
    port: &'a mut PsramCommandPort<P>,
}

impl<P: Placement> Ended<'_, P> {
    /// The transaction's input data word at `index`.
    pub fn word(&self, index: Index<INPUT_WORDS>) -> u32 {
        self.port.words.read_w(index).buf()
    }
}
