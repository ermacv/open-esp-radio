#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::disallowed_types,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! The PSRAM's cache-side controller, `MEMSPI2` (the vendor's
//! `PSRAM_MSPI0`): two devices over the block's two PAC parts.
//!
//! - [`PsramController`], over `Memspi2Psram`: its bus clock, the DLL of
//!   the data strobe's timing, the chip select's timing and the cache's
//!   octal DDR access.
//! - [`PsramMmu`], over `Memspi2PsramMmu`: the PSRAM MMU's entries, an
//!   entry's index then its content, in the window [`WINDOW_BASE`] of the
//!   chip facts' memory map.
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

use oer_chips_esp32s31_knowledge::memory;
use oer_chips_esp32s31_pac::{
    dictionaries::MspiClockDivision,
    instances,
    spi_mem_s::{MMU_ENTRIES, Memspi2Psram, Memspi2PsramMmu, mmu_item_content},
};
use oer_portable_bounded::{Index, bits::U32};
use oer_portable_command_port::{ChipSelectTiming, Dummy, MappedAccess, MappedWrite, OctalDdr};
use oer_portable_mmio::{Fixed, Placement};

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
pub struct PsramController<P: Placement = Fixed<{ instances::memspi2::BASE }>> {
    words: Memspi2Psram<P>,
}

impl<P: Placement> PsramController<P> {
    /// The device over its part, untouched.
    pub const fn new(words: Memspi2Psram<P>) -> Self {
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

/// The PSRAM MMU window's first virtual address: `[memory] psram-window`'s
/// origin, the chip facts' rendered value.
pub const WINDOW_BASE: u32 = memory::PSRAM_WINDOW.start;

/// The PSRAM MMU window's bytes: `[memory] psram-window`'s length.
pub const WINDOW_BYTES: u32 = const {
    match memory::PSRAM_WINDOW
        .end
        .checked_sub(memory::PSRAM_WINDOW.start)
    {
        Some(bytes) => bytes,
        None => panic!("a rendered window ends after its start"),
    }
};

/// The bytes one entry maps: `[staged] mmu-page-bytes`.
pub const PAGE_BYTES: u32 = memory::MMU_PAGE_BYTES;

/// The PSRAM MMU's entries.
pub const ENTRIES: u32 = MMU_ENTRIES;

/// The physical pages an entry's page field names.
pub const PHYSICAL_PAGES: u32 = const {
    match mmu_item_content::PADDR_MAX.checked_add(1) {
        Some(pages) => pages,
        None => panic!("the page field is narrower than 32 bits"),
    }
};

/// One entry of the PSRAM MMU, by its index.
pub type EntryIndex = Index<{ MMU_ENTRIES as usize }>;

/// A physical page of the PSRAM, as an entry's page field holds it.
pub type Page = U32<{ mmu_item_content::PADDR_WIDTH }>;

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
pub struct PsramMmu<P: Placement = Fixed<{ instances::memspi2::BASE }>> {
    words: Memspi2PsramMmu<P>,
}

impl<P: Placement> PsramMmu<P> {
    /// The device over its part, untouched.
    pub const fn new(words: Memspi2PsramMmu<P>) -> Self {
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

    /// Map `page` at entry `index`, or write the entry invalid (its page
    /// zero) for `None`.
    pub fn write_entry(&mut self, index: EntryIndex, page: Option<Page>) {
        self.select(index);
        self.words.modify_mmu_item_content(|w| {
            w.set_paddr(page.unwrap_or(U32::constant::<0>()))
                .set_access_psram()
                .assign_valid(page.is_some())
                .clear_sensitive();
        });
    }

    fn select(&mut self, index: EntryIndex) {
        self.words.modify_mmu_item_index(|w| {
            w.set_mmu_item_index(u32::from(index.to_u16()));
        });
    }
}
