#![no_std]
#![forbid(unsafe_code)]

//! Espressif's controller by which the cache reads the flash (the vendor's `SPI_MEM_C`):
//! the device [`FlashController`] over the unit's one division.
//!
//! - **Its set-up** ([`SetUp`]): the read the cache reaches the flash by,
//!   as the flash's device states it (a [`MappedAccess`] of [`SpiMode`]),
//!   the controller's clock, its source undivided, the chip select's
//!   setup and hold, the bytes an entry of the flash MMU maps, and no
//!   input timing. [`FlashController::compare`] answers whether its
//!   words read as the set-up leaves them, and
//!   [`Drained::set_up`] writes them. Neither resets the
//!   controller: its reset is a word of the clock tree's keeper, which
//!   reaches the flash's command port too, so the driver that holds both
//!   decides it.
//! - **Its interface to the cache**: [`FlashController::close`] gives the
//!   guard [`Closed`], whose [`Closed::drained`] gives [`Drained`], the
//!   controller at rest: no transfer runs and none can enter. Every way
//!   out of either opens the interface.
//! - **What only a controller at rest takes** ([`Drained`]'s operations):
//!   its set-up, its clock, the dummy phase's input, the data inputs'
//!   delays, the cache's extra dummy cycles and the latch of the delay
//!   path the two controllers share. The reset of both controllers and
//!   the flash clock are the keeper's words, and the command port's clock
//!   and dummy cycles that port's: the driver that holds all three writes
//!   them beside this proof.
//! - **The flash MMU**: an entry's index, then its content.
//!
//! SOURCE(esp32s31): pinned rev0 ROM (esp-rom-elfs 20260528, SHA-256
//! a52ad751...ab87), Blobray function records of
//! `esp_rom_spiflash_config_readmode` @0x2f80ed6e (`CTRL`'s line bits of both
//! controllers cleared, the mode's set) and `spi_cache_mode_switch` @0x2f80e99e
//! (`USER`'s dummy flag, `USER1`'s dummy and address lengths, `USER2`'s command
//! by the mode, `RD_STATUS`'s mode bits cleared) and `SPI_init` @0x2f80eb0e
//! (`CACHE_FCTRL`'s bit 31 set, the store at 0x2f80eb22, and bit 31 of
//! `SPI_SMEM_AXI_ADDR_CTRL` polled until it is set, before the controller's
//! reset); ESP-IDF 9a97f6c5
//! `components/bootloader_support/bootloader_flash/src/bootloader_flash_config_esp32s31.c:40-45`
//! (`bootloader_flash_cs_timing_config`: both chip-select phases on, each time
//! 0); HW_S31_FLASH_RESET_WORDS_20261221 (the words the loader leaves and those
//! the controller's reset gives).

#[cfg(test)]
extern crate std;

use oer_portable_bus_contracts_command_port::{Dummy, MappedAccess, SpiMode};
use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{Index, bits::U32};

use registers::{Controller, MMU_ENTRIES, dictionaries::MspiClockDivision, mmu_item_content};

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

pub use registers::dictionaries::FlashMmuPage;

/// The flash's cache-side controller.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct FlashController<P: Placement> {
    words: Controller<P>,
}

/// The controller's set-up: how the cache reads the flash behind it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SetUp {
    /// The cache's read of the flash, as the flash's device states it.
    pub access: MappedAccess<SpiMode>,
    /// The chip select's times around a read.
    pub chip_select: ChipSelectAround,
    /// The bytes one entry of the flash MMU maps. The controller's reset
    /// keeps the entries and not this: they would map 256 KiB each.
    pub page: FlashMmuPage,
}

/// The chip select's setup before a read's first edge and its hold after the
/// last, in the controller's clock cycles, each held less one. The third time
/// of a chip select, the delay before the next read, is not the set-up's: the
/// controller keeps its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChipSelectAround {
    setup: Index<32>,
    hold: Index<32>,
}

impl ChipSelectAround {
    /// `SETUP` and `HOLD` cycles: each 1 to 32, else it refuses to build.
    ///
    /// ```compile_fail,E0080
    /// let _ = oer_ip_espressif_spi_mem_c_block::ChipSelectAround::constant::<0, 1>();
    /// ```
    ///
    /// ```compile_fail,E0080
    /// let _ = oer_ip_espressif_spi_mem_c_block::ChipSelectAround::constant::<1, 33>();
    /// ```
    pub const fn constant<const SETUP: usize, const HOLD: usize>() -> Self {
        const {
            match (
                Index::new(SETUP.wrapping_sub(1)),
                Index::new(HOLD.wrapping_sub(1)),
            ) {
                (Ok(setup), Ok(hold)) => Self { setup, hold },
                _ => panic!("a chip select's time is 1 to 32 cycles"),
            }
        }
    }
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

/// No input timing: no delay of an input and no extra dummy cycle, the
/// words of a controller no tuning has reached.
const UNTUNED: InputTiming = InputTiming {
    din_mode: U32::constant::<0>(),
    din_num: U32::constant::<0>(),
    extra_dummy: U32::constant::<0>(),
};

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
    pub const fn new(words: Controller<P>) -> Self {
        Self { words }
    }

    /// Whether the controller's words read as [`Drained::set_up`] writes
    /// them for `set_up`, its interface is open, and the continuous-mode
    /// bits a read sends are the reset's, none: `RD_STATUS`'s `WB_MODE`
    /// and `WB_MODE_EN`, which the model lets no one write (debug-only)
    /// and the controller's reset clears. It writes nothing.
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
        let interface = self.words.read_spi_mem_cache_fctrl();
        let mmu = self.words.read_spi_mem_mmu_power_ctrl();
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
            && times.spi_mem_cs_setup_time().get() == set_up.chip_select.setup.to_u32()
            && times.spi_mem_cs_hold_time().get() == set_up.chip_select.hold.to_u32();
        let cache = interface.spi_mem_axi_req_en()
            && interface.spi_mem_cache_flash_usr_cmd()
            && !interface.spi_close_axi_inf_en()
            && mmu.spi_mmu_page_size() == set_up.page;
        if read_mode && phases && undivided && chip_select && cache && self.untuned() {
            Words::Equal
        } else {
            Words::Differs
        }
    }

    /// Whether the input timing's words read as [`UNTUNED`]: no delay of
    /// an input, no extra dummy cycle, and the timing's clock on.
    fn untuned(&self) -> bool {
        let mode = self.words.read_spi_mem_din_mode();
        let num = self.words.read_spi_mem_din_num();
        let timing = self.words.read_spi_mem_timing_cali();
        [
            mode.spi_mem_din0_mode(),
            mode.spi_mem_din1_mode(),
            mode.spi_mem_din2_mode(),
            mode.spi_mem_din3_mode(),
            mode.spi_mem_din4_mode(),
            mode.spi_mem_din5_mode(),
            mode.spi_mem_din6_mode(),
            mode.spi_mem_din7_mode(),
            mode.spi_mem_dins_mode(),
        ]
        .iter()
        .all(|mode| mode.get() == UNTUNED.din_mode.get())
            && [
                num.spi_mem_din0_num(),
                num.spi_mem_din1_num(),
                num.spi_mem_din2_num(),
                num.spi_mem_din3_num(),
                num.spi_mem_din4_num(),
                num.spi_mem_din5_num(),
                num.spi_mem_din6_num(),
                num.spi_mem_din7_num(),
                num.spi_mem_dins_num(),
            ]
            .iter()
            .all(|num| num.get() == UNTUNED.din_num.get())
            && timing.spi_mem_timing_clk_ena()
            && !timing.spi_mem_timing_cali()
            && timing.spi_mem_extra_dummy_cyclelen().get() == UNTUNED.extra_dummy.get()
    }

    /// Close the interface to the cache: a transfer that enters is
    /// answered with an error, so none enters while those inside end.
    pub fn close(&mut self) -> Closed<'_, P> {
        let closed = Closed { controller: self };
        closed.controller.words.modify_spi_mem_cache_fctrl(|w| {
            w.set_spi_close_axi_inf_en();
        });
        closed
    }

    /// The flash page entry `index` maps, or `None` when it is not valid.
    pub fn read_entry(&mut self, index: EntryIndex) -> Option<Page> {
        self.select(index);
        let content = self.words.read_mmu_item_content();
        content.valid().then(|| content.paddr())
    }

    /// Map flash `page` at entry `index`. A flash entry maps flash alone,
    /// its content plaintext (`SENSITIVE` clear).
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/esp_hal_cache/esp32s31/include/hal/mmu_ll.h:309-366`
    /// (index, then content) and
    /// `components/soc/esp32s31/include/soc/ext_mem_defs.h:57,75` (the
    /// valid flag, 11 page bits).
    pub fn write_entry(&mut self, index: EntryIndex, page: Page) {
        self.select(index);
        self.words.modify_mmu_item_content(|w| {
            w.set_paddr(page).set_valid().clear_sensitive();
        });
    }

    /// Take entry `index`'s mapping down: its valid flag is cleared, and
    /// [`Self::read_entry`] answers `None`. A line the cache took through it stays
    /// until it is dropped.
    ///
    /// SOURCE: ESP-IDF 4d59230d
    /// `components/esp_hal_cache/esp32s31/include/hal/mmu_ll.h:374-394`
    /// (`mmu_ll_set_entry_invalid`: index, then a content without the flag, stored
    /// whole; this keeps the content's other bits).
    pub fn clear_entry(&mut self, index: EntryIndex) {
        self.select(index);
        self.words.modify_mmu_item_content(|w| {
            w.clear_valid();
        });
    }

    fn select(&mut self, index: EntryIndex) {
        self.words.modify_spi_mem_mmu_item_index(|w| {
            w.set_spi_mmu_item_index(index.to_u32());
        });
    }
}

/// The controller with its interface to the cache closed: transfers that
/// entered before may still run. A guard: its end opens the interface.
#[must_use = "the interface opens again as the guard ends"]
pub struct Closed<'a, P: Placement> {
    controller: &'a mut FlashController<P>,
}

/// The interface opened again, by whichever way its scope ends: a wait for
/// the controller at rest that ran out, or the last write of what was done
/// at rest.
///
/// The ROM's `SPI_init` opens it earlier, before `spi_cache_mode_switch`
/// writes the cache's read.
///
/// SOURCE(esp32s31): `SPI_init`, the store at 0x2f80ec2c; ESP-IDF
/// 4d80c1b2 `components/esp_hal_mspi/esp32s31/include/hal/mspi_ll.h:664-667`
/// (`mspi_ll_flash_enable_axi_access`).
impl<P: Placement> Drop for Closed<'_, P> {
    fn drop(&mut self) {
        self.controller.words.modify_spi_mem_cache_fctrl(|w| {
            w.clear_spi_close_axi_inf_en();
        });
    }
}

impl<'a, P: Placement> Closed<'a, P> {
    /// The controller at rest: every transfer ended and its state machine
    /// is idle; or the view back while one runs.
    ///
    /// SOURCE(esp32s31): `SPI_init`, the poll of this bit after its close
    /// (from 0x2f80eb22); ESP-IDF 4d80c1b2
    /// `components/soc/esp32s31/register/soc/spi_mem_c_reg.h`
    /// (`SPI_ALL_AXI_TRANS_AFIFO_EMPTY`: every queue empty and
    /// `spi0_mst_st` idle).
    ///
    /// # Errors
    ///
    /// A transfer still runs: the view, given back.
    pub fn drained(self) -> Result<Drained<'a, P>, Self> {
        if self
            .controller
            .words
            .read_spi_smem_axi_addr_ctrl()
            .spi_all_axi_trans_afifo_empty()
        {
            Ok(Drained(self))
        } else {
            Err(self)
        }
    }
}

/// The controller at rest: its interface is closed and it was seen idle
/// after that, so it runs no transfer and lets none in. What a transfer
/// may not meet is written through it alone; its end opens the interface.
///
/// ```compile_fail,E0599
/// # use oer_ip_espressif_spi_mem_c_block::FlashController;
/// fn latch<P: oer_portable_machine_mmio::Placement>(controller: &mut FlashController<P>) {
///     controller.latch_timing(); // a controller that may run a transfer
/// }
/// ```
#[must_use = "the interface opens again as the guard ends"]
pub struct Drained<'a, P: Placement>(Closed<'a, P>);

impl<P: Placement> Drained<'_, P> {
    const fn controller(&mut self) -> &mut FlashController<P> {
        self.0.controller
    }

    /// Write the controller's set-up: the read's mode in the control
    /// word, its dummy phase, its lengths and its command; the clock, its
    /// source undivided; both chip-select phases on, each its time; the
    /// MMU's page; the input timing's words with no timing, which
    /// [`Self::latch_timing`] latches for both controllers once; and the
    /// cache's access on, by the command of `USER2`. The interface stays
    /// closed, the reset's own word, until the guard's end.
    /// The data inputs stay enabled only while a read takes them
    /// (`DATA_IE_ALWAYS_ON` clear), as the ROM and the vendor's loader
    /// leave the word, where the controller's reset sets the bit.
    ///
    /// SOURCE(esp32s31): `DATA_IE_ALWAYS_ON`: the ROM's `SPI_init`
    /// @0x2f80eb0e stores the control word whole (Blobray: the store at
    /// 0x2f80ebf4, a word of the ROM's own with `WP` set), which the reset
    /// value's bit does not survive; HW_S31_FLASH_RESET_WORDS_20261221: 0
    /// as the loader leaves it, 1 after the controller's reset.
    /// `AXI_REQ_EN` and `CACHE_FLASH_USR_CMD`: the same function's stores
    /// at 0x2f80ec24 and 0x2f80ec38. The MMU's page: ESP-IDF 4d80c1b2
    /// `components/esp_hal_cache/esp32s31/include/hal/mmu_ll.h:155-174`
    /// (`mmu_ll_set_page_size`).
    ///
    /// Not written, though `SPI_init` does: 255 to the low ten bits of
    /// the words at 0x24 and 0x28 (the stores at 0x2f80ec12 and
    /// 0x2f80ec06) and bit 1 of `MISC` (0x2f80eb94). The vendor's header
    /// names none of them for this controller, and each reads 0 after the
    /// ROM's store as after the reset (S31_FLASH_RESET_RUN_WORDS_24_28).
    pub fn set_up(&mut self, set_up: &SetUp) {
        let access = &set_up.access;
        let (qio, quad, dio, dual) = lines(access.mode);
        let fast = fast(access);
        self.controller().words.modify_spi_mem_ctrl(|w| {
            w.assign_spi_mem_fread_qio(qio)
                .assign_spi_mem_fread_quad(quad)
                .assign_spi_mem_fread_dio(dio)
                .assign_spi_mem_fread_dual(dual)
                .assign_spi_mem_fastrd_mode(fast)
                .clear_spi_mem_data_ie_always_on();
        });
        let (dummy_phase, dummy_cycles) = dummy(access);
        self.controller().words.modify_spi_mem_user(|w| {
            w.assign_spi_mem_usr_dummy(dummy_phase)
                .set_spi_mem_cs_setup()
                .set_spi_mem_cs_hold();
        });
        self.controller().words.modify_spi_mem_user1(|w| {
            w.set_spi_mem_usr_dummy_cyclelen(dummy_cycles)
                .set_spi_mem_usr_addr_bitlen(U32::from(access.address_last_bit));
        });
        let opcode = access.read.opcode;
        self.controller().words.modify_spi_mem_user2(|w| {
            w.set_spi_mem_usr_command_bitlen(U32::from(opcode.last_bit()))
                .set_spi_mem_usr_command_value(opcode.value());
        });
        self.clock_undivided();
        self.controller().words.modify_spi_mem_ctrl2(|w| {
            w.set_spi_mem_cs_setup_time(U32::from(set_up.chip_select.setup))
                .set_spi_mem_cs_hold_time(U32::from(set_up.chip_select.hold));
        });
        let page = set_up.page;
        self.controller().words.modify_spi_mem_mmu_power_ctrl(|w| {
            w.set_spi_mmu_page_size(page);
        });
        self.set_input_delays(UNTUNED);
        self.set_timing(Some(UNTUNED.extra_dummy));
        self.controller().words.modify_spi_mem_cache_fctrl(|w| {
            w.set_spi_mem_axi_req_en().set_spi_mem_cache_flash_usr_cmd();
        });
    }

    /// Clock the controller at the sweep's rate: its source undivided.
    pub fn select_tuning_clock(&mut self) {
        self.clock_undivided();
    }

    fn clock_undivided(&mut self) {
        self.controller().words.modify_spi_mem_clock(|w| {
            w.set_spi_mem_clk_equ_sysclk(MspiClockDivision::Undivided)
                .set_spi_mem_clkcnt_n(0)
                .set_spi_mem_clkcnt_h(0)
                .set_spi_mem_clkcnt_l(0);
        });
    }

    /// Take the dummy phase's input on the controller's clock.
    pub fn select_dummy_input(&mut self) {
        self.controller().words.modify_spi_mem_ctrl(|w| {
            w.set_spi_mem_fdummy_rin();
        });
    }

    /// Delay every data input and the strobe by `timing`'s mode and
    /// number: the delay path both controllers share.
    pub fn set_input_delays(&mut self, timing: InputTiming) {
        let mode = timing.din_mode;
        self.controller().words.modify_spi_mem_din_mode(|w| {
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
        self.controller().words.modify_spi_mem_din_num(|w| {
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
        self.controller().words.modify_spi_mem_timing_cali(|w| {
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
        self.controller().words.trigger_spi_mem_timing_cali_update();
    }
}

/// The flash MMU's entries.
pub const ENTRIES: usize = MMU_ENTRIES as usize;

/// One entry of the flash MMU, by its index.
pub type EntryIndex = Index<ENTRIES>;

/// The width of an entry's page field.
pub const PAGE_BITS: u32 = mmu_item_content::PADDR_WIDTH;

/// A physical page of the flash, as an entry's page field holds it.
pub type Page = U32<PAGE_BITS>;

#[cfg(test)]
impl<'a> FlashController<oer_portable_machine_mmio::Host<'a>> {
    /// The controller over host memory from the instance's base.
    pub fn host(words: &'a mut [u32]) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
        Ok(Self::new(Controller::host(words)?))
    }
}
