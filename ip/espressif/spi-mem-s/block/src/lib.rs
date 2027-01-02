#![no_std]
#![forbid(unsafe_code)]

//! Espressif's controller by which the cache reaches the PSRAM (the vendor's
//! `PSRAM_MSPI0`): two devices over the unit's two divisions.
//!
//! - [`PsramController`], over `Controller`: its bus clock, the DLL of
//!   the data strobe's timing, the chip select's timing and the cache's
//!   octal DDR access.
//! - [`PsramMmu`], over `Mmu`: the PSRAM MMU's entries, an
//!   entry's index then its content. Which addresses the entries stand for,
//!   and how many bytes one maps, the chip says.
//!
//! Each atom writes its block's words as the vendor's sequence does, with
//! the vendor's values for the AP octal PSRAM at 250 MHz; none decides.
//!
//! SOURCE: ESP-IDF 4d80c1b2
//! `components/esp_hal_mspi/esp32s31/include/hal/psram_ctrlr_ll.h:487-503`
//! (the bus divider: N = div − 1, H = div / 2 − 1, L = div − 1, or the
//! undivided clock), `:513-518` (the DLL), `:535-618` (chip select: setup,
//! hold, hold delay, split transfers), `:70-362` (the cache's commands
//! 0x0000/0x8080, 32-bit addresses, dummies, DDR, octal lines, AXI and
//! splices); esp-hal 1f646c5 `esp-hal/src/psram/oct_hex.rs:62-139,189-200`
//! (the same words, the cache's dummy lengths as the controller holds
//! them).

#[cfg(test)]
extern crate std;

use oer_portable_bus_contracts_command_port::{
    ChipSelectTiming, Dummy, MappedAccess, MappedWrite, OctalDdr,
};
use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{Index, bits::U32};

use registers::{Controller, MMU_ENTRIES, Mmu, dictionaries::MspiClockDivision, mmu_item_content};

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

/// The divider from the controller's source clock to its bus clock: the
/// source undivided, or divided by two to 256. Its fields are the clock
/// word's: N = div − 1 and L = N, H = div / 2 − 1.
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

/// The PSRAM's cache-side controller.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct PsramController<P: Placement> {
    words: Controller<P>,
}

impl<P: Placement> PsramController<P> {
    /// The device over its part, untouched.
    pub const fn new(words: Controller<P>) -> Self {
        Self { words }
    }

    /// Clock the controller's bus at its source divided by `divider`.
    pub fn set_clock(&mut self, divider: ClockDivider) {
        let (division, n, h) = divider.fields();
        self.words.modify_sram_clk(|w| {
            w.set_sclk_equ_sysclk(division)
                .set_sclkcnt_n(n)
                .set_sclkcnt_h(h)
                .set_sclkcnt_l(n);
        });
    }

    /// Enable the DLL of the data strobe's timing, of both the controller's
    /// and the memory's timing words.
    pub fn enable_dll(&mut self) {
        self.words.modify_timing_cali(|w| {
            w.set_dll_timing_cali();
        });
        self.words.modify_smem_timing_cali(|w| {
            w.set_dll_timing_cali();
        });
    }

    /// The chip select's setup, hold and hold delay its device needs
    /// (`timing`, each field the cycles less one), and split transfers.
    /// The fields' widths hold every time a timing takes, a fact the
    /// build checks.
    pub fn set_chip_select_timing(&mut self, timing: ChipSelectTiming) {
        self.words.modify_smem_ac(|w| {
            w.set_cs_setup()
                .set_cs_hold()
                .set_split_trans_en()
                .set_cs_setup_time(U32::from(timing.setup()))
                .set_cs_hold_time(U32::from(timing.hold()))
                .set_cs_hold_delay(U32::from(timing.hold_delay()));
        });
    }

    /// The cache's access to the memory behind the port, as its device
    /// states it (`access`): each direction's command and dummy cycles,
    /// the address's length and the mode's lines; and splices and AXI
    /// accesses allowed. Each length field holds the length less one; a
    /// direction without dummy cycles has its dummy phase disabled. The
    /// four-byte address flag accompanies a 32-bit address.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/esp_hal_mspi/esp32s31/include/hal/psram_ctrlr_ll.h:130-150`
    /// (the dummy fields hold the bit count minus one) and
    /// `components/esp_psram/device/esp_psram_impl_ap_oct.c:339-346` (the
    /// four-byte address enabled with a 32-bit address).
    pub fn configure_cache_access(&mut self, access: &MappedAccess<OctalDdr>) {
        let dummy = |dummy: Dummy| match dummy {
            Dummy::None => (false, U32::constant::<0>()),
            Dummy::Cycles(last) => (true, U32::from(last)),
        };
        let (read_dummy, read_cycles) = dummy(access.read.dummy);
        let (write, (write_dummy, write_cycles)) = match access.write {
            MappedWrite::None => (None, (false, U32::constant::<0>())),
            MappedWrite::Command(command) => (Some(command.opcode), dummy(command.dummy)),
        };
        let four_bytes = access.address_last_bit.get() == 31;
        let words = &mut self.words;
        words.modify_cache_sctrl(|w| {
            w.assign_cache_usr_saddr_4byte(four_bytes)
                .assign_usr_wr_sram_dummy(write_dummy)
                .assign_usr_rd_sram_dummy(read_dummy)
                .set_cache_sram_usr_rcmd()
                .set_sram_rdummy_cyclelen(read_cycles)
                .set_sram_wdummy_cyclelen(write_cycles)
                .set_sram_addr_bitlen(U32::from(access.address_last_bit))
                .assign_cache_sram_usr_wcmd(write.is_some())
                .set_sram_oct();
        });
        words.modify_sram_cmd(|w| {
            w.set_sdin_oct()
                .set_sdout_oct()
                .set_saddr_oct()
                .set_scmd_oct()
                .set_sdummy_wout()
                .clear_sdin_hex()
                .clear_sdout_hex();
        });
        let read = access.read.opcode;
        words.modify_sram_drd_cmd(|w| {
            w.set_cache_sram_usr_rd_cmd_bitlen(U32::from(read.last_bit()))
                .set_cache_sram_usr_rd_cmd_value(read.value());
        });
        // A memory without a mapped write leaves the write's command word
        // as it is: its enable above is cleared.
        if let Some(write) = write {
            words.modify_sram_dwr_cmd(|w| {
                w.set_cache_sram_usr_wr_cmd_bitlen(U32::from(write.last_bit()))
                    .set_cache_sram_usr_wr_cmd_value(write.value());
            });
        }
        words.modify_ctrl1(|w| {
            w.set_ar_splice_en().set_aw_splice_en();
        });
        words.modify_smem_ddr(|w| {
            w.set_var_dummy().clear_rdat_swp().clear_wdat_swp().set_en();
        });
        words.modify_cache_fctrl(|w| {
            w.set_axi_req_en().clear_close_axi_inf_en();
        });
    }
}

impl<P: Placement> PsramController<P> {
    /// Let the register drive the chip select's output, as it does from the reset: the command port can
    /// then hold the select low while nothing is sent.
    ///
    /// SOURCE(esp32s31): ESP-IDF v6.1
    /// `components/esp_hal_mspi/esp32s31/include/hal/psram_ctrlr_ll.h:947-966`
    /// (`psram_ctrlr_ll_half_sleep_wakeup`, which writes the bit and then what it found in it back).
    pub fn drive_chip_select(&mut self) {
        self.words.modify_misc(|w| {
            w.set_cs_oe_ctrl();
        });
    }

    /// Whether no transfer runs or waits: each of the controller's queues is empty. Who asks has seen to
    /// it that none begins.
    ///
    /// SOURCE(esp32s31): ESP-IDF 4d59230d
    /// `components/esp_hal_mspi/esp32s31/include/hal/psram_ctrlr_ll.h:753-764`
    /// (`psram_ctrlr_ll_wait_all_transaction_done`, which the vendor waits for before each
    /// light sleep: the same six flags).
    pub fn is_idle(&self) -> bool {
        let queues = self.words.read_smem_axi_addr_ctrl();
        queues.all_fifo_empty()
            && queues.rdata_afifo_rempty()
            && queues.raddr_afifo_rempty()
            && queues.wdata_afifo_rempty()
            && queues.wblen_afifo_rempty()
            && queues.all_axi_trans_afifo_empty()
    }
}

/// The PSRAM MMU's entries.
pub const ENTRIES: usize = MMU_ENTRIES as usize;

/// One entry of the PSRAM MMU, by its index.
pub type EntryIndex = Index<ENTRIES>;

/// The width of an entry's page field.
pub const PAGE_BITS: u32 = mmu_item_content::PADDR_WIDTH;

/// A physical page of the PSRAM, as an entry's page field holds it.
pub type Page = U32<PAGE_BITS>;

/// What an entry of the PSRAM MMU holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Entry {
    /// The entry is not valid.
    Free,
    /// The entry maps this page of the PSRAM.
    Page(Page),
    /// The entry is valid without its PSRAM access flag: it maps no page
    /// of the PSRAM.
    Foreign,
}

/// The PSRAM MMU: an entry's index, then its content (the physical page,
/// the PSRAM access flag and the valid flag). A PSRAM entry maps PSRAM
/// alone; the content is plaintext (`SENSITIVE` clear).
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_cache/esp32s31/include/hal/mmu_ll.h:321-344` and
/// `components/soc/esp32s31/include/soc/ext_mem_defs.h:59-76`; plaintext
/// PSRAM: esp-hal 1f646c5 `esp-hal/src/psram/oct_hex.rs:24-33`.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct PsramMmu<P: Placement> {
    words: Mmu<P>,
}

impl<P: Placement> PsramMmu<P> {
    /// The device over its part, untouched.
    pub const fn new(words: Mmu<P>) -> Self {
        Self { words }
    }

    /// What entry `index` holds: a PSRAM entry has both its valid and its
    /// PSRAM access flags set.
    pub fn read_entry(&mut self, index: EntryIndex) -> Entry {
        self.select(index);
        let content = self.words.read_mmu_item_content();
        if !content.valid() {
            Entry::Free
        } else if content.access_psram() {
            Entry::Page(content.paddr())
        } else {
            Entry::Foreign
        }
    }

    /// Map `page` at entry `index`.
    pub fn write_entry(&mut self, index: EntryIndex, page: Page) {
        self.select(index);
        self.words.modify_mmu_item_content(|w| {
            w.set_paddr(page)
                .set_access_psram()
                .set_valid()
                .clear_sensitive();
        });
    }

    /// Take entry `index`'s mapping down: its valid flag is cleared, and
    /// [`Self::read_entry`] answers [`Entry::Free`]. A line the cache took through it stays
    /// until it is dropped.
    ///
    /// SOURCE: as the flash's (`spi-mem-c`): ESP-IDF 4d59230d
    /// `components/esp_hal_cache/esp32s31/include/hal/mmu_ll.h:374-394`
    /// (`mmu_ll_set_entry_invalid`).
    pub fn clear_entry(&mut self, index: EntryIndex) {
        self.select(index);
        self.words.modify_mmu_item_content(|w| {
            w.clear_valid();
        });
    }

    fn select(&mut self, index: EntryIndex) {
        self.words.modify_mmu_item_index(|w| {
            w.set_mmu_item_index(u32::from(index.to_u16()));
        });
    }
}
