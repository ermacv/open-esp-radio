#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! The flash's cache-side controller, `SPI0` (the vendor's `SPI_MEM_C`):
//! the device [`FlashController`] over the PAC's `Spi0Flash` part.
//!
//! - **Its set-up** ([`SetUp`]): the read the cache reaches the flash by,
//!   as the flash's device states it (a [`MappedAccess`] of [`SpiMode`]),
//!   the controller's clock, its source undivided, and the chip select's
//!   setup and hold. [`FlashController::compare`] answers whether its
//!   words read as the set-up writes them, and
//!   [`FlashController::set_up`] writes them. Neither resets the
//!   controller: its reset is a word of the clock tree's keeper, which
//!   reaches the flash's command port too, so the driver that holds both
//!   decides it.
//! - **Its half of the flash's input timing**: the clock at the sweep's
//!   rate, the dummy phase's input, the data inputs' delays, the cache's
//!   extra dummy cycles and the latch of the delay path the two
//!   controllers share.
//! - **The flash MMU**: an entry's index, then its content.
//!
//! SOURCE(esp32s31): pinned rev0 ROM (esp-rom-elfs 20260528, SHA-256
//! a52ad751...ab87), Blobray function records of
//! `esp_rom_spiflash_config_readmode` @0x2f80ed6e (`CTRL`'s line bits of
//! both controllers cleared, the mode's set) and `spi_cache_mode_switch`
//! @0x2f80e99e (`USER`'s dummy flag, `USER1`'s dummy and address lengths,
//! `USER2`'s command by the mode, `RD_STATUS`'s mode bits cleared);
//! ESP-IDF 9a97f6c5
//! `components/bootloader_support/bootloader_flash/src/bootloader_flash_config_esp32s31.c:40-45`
//! (`bootloader_flash_cs_timing_config`: both chip-select phases on, each
//! time 0); stand read `research/711-spi0-reset-run-2026-12-21.md` §10
//! (the words the loader leaves and those the controller's reset gives).

#[cfg(test)]
extern crate std;

use oer_chips_esp32s31_pac::{
    dictionaries::MspiClockDivision,
    instances,
    spi_mem_c::{MMU_ENTRIES, Spi0Flash, mmu_item_content},
};
use oer_portable_bounded::{Index, bits::U32};
use oer_portable_command_port::{Dummy, MappedAccess, SpiMode};
use oer_portable_mmio::{Fixed, Placement};

#[cfg(test)]
mod tests;

/// The controller's place in the chip: its instance's base.
pub type Placed = Fixed<{ instances::spi0::BASE }>;

/// The flash's cache-side controller.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct FlashController<P: Placement = Placed> {
    words: Spi0Flash<P>,
}

/// The controller's set-up: how the cache reads the flash behind it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SetUp {
    /// The cache's read of the flash, as the flash's device states it.
    pub access: MappedAccess<SpiMode>,
    /// The chip select's setup before a read's first edge, in the
    /// controller's clock cycles less one.
    pub chip_select_setup: Index<32>,
    /// The chip select's hold after a read's last edge, in the
    /// controller's clock cycles less one.
    pub chip_select_hold: Index<32>,
}

/// What a compare of a controller's words with its set-up found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Words {
    /// Every word reads as the set-up writes it.
    Equal,
    /// A word reads otherwise.
    Differs,
}

/// One timing of the flash's data inputs: the delay mode and number of
/// every input, and the extra dummy cycles of a read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InputTiming {
    pub din_mode: U32<3>,
    pub din_num: U32<2>,
    pub extra_dummy: U32<3>,
}

/// The read-mode bits of the control word for `mode`, as `(QIO, QUAD,
/// DIO, DUAL)`: the mode's one bit, none on one line.
const fn lines(mode: SpiMode) -> (bool, bool, bool, bool) {
    match mode {
        SpiMode::Single => (false, false, false, false),
        SpiMode::DualOutput => (false, false, false, true),
        SpiMode::DualIo => (false, false, true, false),
        SpiMode::QuadOutput => (false, true, false, false),
        SpiMode::QuadIo => (true, false, false, false),
    }
}

/// Whether the read is a fast read: every read but the one on one line
/// without dummy cycles, the slow read.
fn fast(access: &MappedAccess<SpiMode>) -> bool {
    !(access.mode == SpiMode::Single && access.read.dummy == Dummy::None)
}

/// The dummy phase's enable and its cycles less one; zero without it.
fn dummy(access: &MappedAccess<SpiMode>) -> (bool, U32<6>) {
    match access.read.dummy {
        Dummy::None => (false, U32::constant::<0>()),
        Dummy::Cycles(last) => (true, U32::from(last)),
    }
}

impl<P: Placement> FlashController<P> {
    /// The device over its part, untouched.
    pub const fn new(words: Spi0Flash<P>) -> Self {
        Self { words }
    }

    /// Whether the controller's words read as [`Self::set_up`] writes
    /// them for `set_up`, and the continuous-mode bits a read sends are
    /// the reset's, none: `RD_STATUS`'s `WB_MODE` and `WB_MODE_EN`, which
    /// the model lets no one write (debug-only) and the controller's reset
    /// clears. It writes nothing.
    pub fn compare(&self, set_up: &SetUp) -> Words {
        let access = &set_up.access;
        let ctrl = self.words.read_spi_mem_ctrl();
        let (dummy_phase, dummy_cycles) = dummy(access);
        let user = self.words.read_spi_mem_user();
        let lengths = self.words.read_spi_mem_user1();
        let command = self.words.read_spi_mem_user2();
        let status = self.words.read_spi_mem_rd_status();
        let clock = self.words.read_spi_mem_clock();
        let times = self.words.read_spi_mem_ctrl2();
        let read_mode = (
            ctrl.spi_mem_fread_qio(),
            ctrl.spi_mem_fread_quad(),
            ctrl.spi_mem_fread_dio(),
            ctrl.spi_mem_fread_dual(),
        ) == lines(access.mode)
            && ctrl.spi_mem_fastrd_mode() == fast(access)
            && !ctrl.spi_mem_data_ie_always_on();
        let phases = user.spi_mem_usr_dummy() == dummy_phase
            && lengths.spi_mem_usr_dummy_cyclelen().get() == dummy_cycles.get()
            && lengths.spi_mem_usr_addr_bitlen().get() == access.address_last_bit.to_u32()
            && command.spi_mem_usr_command_value() == access.read.opcode.value()
            && command.spi_mem_usr_command_bitlen().get() == access.read.opcode.last_bit().to_u32()
            && status.spi_mem_wb_mode() == 0
            && !status.spi_mem_wb_mode_en();
        let undivided = clock.spi_mem_clk_equ_sysclk() == MspiClockDivision::Undivided
            && clock.spi_mem_clkcnt_n() == 0
            && clock.spi_mem_clkcnt_h() == 0
            && clock.spi_mem_clkcnt_l() == 0;
        let chip_select = user.spi_mem_cs_setup()
            && user.spi_mem_cs_hold()
            && times.spi_mem_cs_setup_time().get() == set_up.chip_select_setup.to_u32()
            && times.spi_mem_cs_hold_time().get() == set_up.chip_select_hold.to_u32();
        if read_mode && phases && undivided && chip_select {
            Words::Equal
        } else {
            Words::Differs
        }
    }

    /// Write the controller's set-up: the read's mode in the control
    /// word, its dummy phase, its lengths and its command; the clock, its
    /// source undivided; and both chip-select phases on, each its time.
    /// The data inputs stay enabled only while a read takes them
    /// (`DATA_IE_ALWAYS_ON` clear), as the ROM and the vendor's loader
    /// leave the word, where the controller's reset sets the bit.
    ///
    /// SOURCE(esp32s31): `DATA_IE_ALWAYS_ON`: the ROM's `SPI_init`
    /// @0x2f80eb0e stores the control word whole (Blobray: the store at
    /// 0x2f80ebf4, a word of the ROM's own with `WP` set), which the reset
    /// value's bit does not survive; stand read
    /// `research/711-spi0-reset-run-2026-12-21.md` §10: 0 as the loader
    /// leaves it, 1 after the controller's reset.
    pub fn set_up(&mut self, set_up: &SetUp) {
        let access = &set_up.access;
        let (qio, quad, dio, dual) = lines(access.mode);
        let fast = fast(access);
        self.words.modify_spi_mem_ctrl(|w| {
            w.assign_spi_mem_fread_qio(qio)
                .assign_spi_mem_fread_quad(quad)
                .assign_spi_mem_fread_dio(dio)
                .assign_spi_mem_fread_dual(dual)
                .assign_spi_mem_fastrd_mode(fast)
                .clear_spi_mem_data_ie_always_on();
        });
        let (dummy_phase, dummy_cycles) = dummy(access);
        self.words.modify_spi_mem_user(|w| {
            w.assign_spi_mem_usr_dummy(dummy_phase)
                .set_spi_mem_cs_setup()
                .set_spi_mem_cs_hold();
        });
        self.words.modify_spi_mem_user1(|w| {
            w.set_spi_mem_usr_dummy_cyclelen(dummy_cycles)
                .set_spi_mem_usr_addr_bitlen(U32::from(access.address_last_bit));
        });
        let opcode = access.read.opcode;
        self.words.modify_spi_mem_user2(|w| {
            w.set_spi_mem_usr_command_bitlen(U32::from(opcode.last_bit()))
                .set_spi_mem_usr_command_value(opcode.value());
        });
        self.clock_undivided();
        self.words.modify_spi_mem_ctrl2(|w| {
            w.set_spi_mem_cs_setup_time(U32::from(set_up.chip_select_setup))
                .set_spi_mem_cs_hold_time(U32::from(set_up.chip_select_hold));
        });
    }

    /// Clock the controller at the sweep's rate: its source undivided.
    pub fn select_tuning_clock(&mut self) {
        self.clock_undivided();
    }

    fn clock_undivided(&mut self) {
        self.words.modify_spi_mem_clock(|w| {
            w.set_spi_mem_clk_equ_sysclk(MspiClockDivision::Undivided)
                .set_spi_mem_clkcnt_n(0)
                .set_spi_mem_clkcnt_h(0)
                .set_spi_mem_clkcnt_l(0);
        });
    }

    /// Take the dummy phase's input on the controller's clock.
    pub fn select_dummy_input(&mut self) {
        self.words.modify_spi_mem_ctrl(|w| {
            w.set_spi_mem_fdummy_rin();
        });
    }

    /// Delay every data input and the strobe by `timing`'s mode and
    /// number: the delay path both controllers share.
    pub fn set_input_delays(&mut self, timing: InputTiming) {
        let mode = timing.din_mode;
        self.words.modify_spi_mem_din_mode(|w| {
            w.set_spi_mem_din0_mode(mode)
                .set_spi_mem_din1_mode(mode)
                .set_spi_mem_din2_mode(mode)
                .set_spi_mem_din3_mode(mode)
                .set_spi_mem_din4_mode(mode)
                .set_spi_mem_din5_mode(mode)
                .set_spi_mem_din6_mode(mode)
                .set_spi_mem_din7_mode(mode)
                .set_spi_mem_dins_mode(mode);
        });
        let num = timing.din_num;
        self.words.modify_spi_mem_din_num(|w| {
            w.set_spi_mem_din0_num(num)
                .set_spi_mem_din1_num(num)
                .set_spi_mem_din2_num(num)
                .set_spi_mem_din3_num(num)
                .set_spi_mem_din4_num(num)
                .set_spi_mem_din5_num(num)
                .set_spi_mem_din6_num(num)
                .set_spi_mem_din7_num(num)
                .set_spi_mem_dins_num(num);
        });
    }

    /// Open the timing's clock; with `extra_dummy`, set the cache's reads
    /// to that many extra dummy cycles too, their calibration on with any
    /// and off without. `None` leaves the cache's reads as they are.
    pub fn set_timing(&mut self, extra_dummy: Option<U32<3>>) {
        self.words.modify_spi_mem_timing_cali(|w| {
            w.set_spi_mem_timing_clk_ena();
            if let Some(extra_dummy) = extra_dummy {
                w.assign_spi_mem_timing_cali(extra_dummy.get() != 0)
                    .set_spi_mem_extra_dummy_cyclelen(extra_dummy);
            }
        });
    }

    /// Latch the delay path the two controllers share: the command port
    /// has no update of its own.
    pub fn latch_timing(&mut self) {
        self.words.trigger_spi_mem_timing_cali_update();
    }

    /// The flash page entry `index` maps, or `None` when it is not valid.
    pub fn read_entry(&mut self, index: EntryIndex) -> Option<Page> {
        self.select(index);
        let content = self.words.read_mmu_item_content();
        content.valid().then(|| content.paddr())
    }

    /// Map flash `page` at entry `index`, or write the entry invalid (its
    /// page zero) for `None`. A flash entry maps flash alone, its content
    /// plaintext (`SENSITIVE` clear).
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/esp_hal_cache/esp32s31/include/hal/mmu_ll.h:309-366`
    /// (index, then content) and
    /// `components/soc/esp32s31/include/soc/ext_mem_defs.h:57,75` (the
    /// valid flag, 11 page bits).
    pub fn write_entry(&mut self, index: EntryIndex, page: Option<Page>) {
        self.select(index);
        self.words.modify_mmu_item_content(|w| {
            w.set_paddr(page.unwrap_or(U32::constant::<0>()))
                .assign_valid(page.is_some())
                .clear_sensitive();
        });
    }

    fn select(&mut self, index: EntryIndex) {
        self.words.modify_spi_mem_mmu_item_index(|w| {
            w.set_spi_mmu_item_index(index.to_u32());
        });
    }
}

/// The flash MMU's entries.
pub const ENTRIES: u32 = MMU_ENTRIES;

/// One entry of the flash MMU, by its index.
pub type EntryIndex = Index<{ MMU_ENTRIES as usize }>;

/// A physical page of the flash, as an entry's page field holds it.
pub type Page = U32<{ mmu_item_content::PADDR_WIDTH }>;

#[cfg(test)]
impl<'a> FlashController<oer_portable_mmio::Host<'a>> {
    /// The controller over host memory from the instance's base.
    pub fn host(words: &'a mut [u32]) -> Result<Self, oer_portable_mmio::HostTooSmall> {
        Ok(Self::new(Spi0Flash::host(words)?))
    }
}
