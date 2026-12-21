//! The flash driver: the owner of the flash's two controllers, the
//! cache-side one (`SPI0`, the block
//! `oer-chips-esp32s31-ip-spi-mem-c-block`) and the command port (`SPI1`,
//! `oer-chips-esp32s31-ip-spi1-mem-c-block`), which it joins to the
//! module's flash (`devices/spi-nor-flash`) where the chip's facts wire
//! it.
//!
//! - **The take** ([`Flash`], the family's `FlashDriver`): one reset
//!   reaches both controllers, a word of the clock tree's keeper, so one
//!   owner holds both and is lent the keeper. Each block answers whether
//!   its words read as its set-up writes them; equal in both, the driver
//!   writes nothing. Otherwise it closes the cache's interface, waits
//!   for the cache-side controller at rest, pulses the reset, which takes
//!   that proof, writes both set-ups and opens the interface last. The
//!   set-ups hold no input timing; the family's sweep follows the take
//!   and nothing of it is kept to be written back. The flash MMU's
//!   entries are not written: the reset keeps them, and changes the bytes
//!   an entry maps, which the set-up writes.
//! - **The read** ([`BootReader`], the family's `FlashReader`) is the
//!   flash's read in the mode the ROM reads the first image in
//!   (`[rom.boot] first-image-mode`, rendered as `FLASH_BOOT_MODE`), which
//!   the stages after it keep: chosen at compile time, for the command
//!   port's transactions and for the cache's access alike.
//! - The chip select is the module's (`FLASH_CHIP_SELECT`).
//! - Each transaction's polls (the port idle, its start, its end) run
//!   under the boot's one named wait, each from its own start.
//!
//! SOURCE(esp32s31): stand run
//! `research/711-spi0-reset-run-2026-12-21.md` §10 (board s31-c): the
//! flash controller's reset returns both controllers' words to their
//! reset values and keeps the MMU; a read through the window after it,
//! with no set-up, takes a load access fault.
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

#[cfg(test)]
extern crate std;

use core::marker::PhantomData;

use oer_chips_esp32s31_ip_hp_sys_clkrst_block::{BootClocks, ClockGate, FlashClock, Reset};
use oer_chips_esp32s31_ip_spi_mem_c_block::{
    self as spi0, Closed, Drained, EntryIndex, FlashController, FlashMmuPage, SetUp,
};
use oer_chips_esp32s31_ip_spi1_mem_c_block::{self as spi1, Ended, FlashCommandPort};
use oer_chips_esp32s31_knowledge::{
    devices::{FLASH_BOOT_MODE, FLASH_CHIP_SELECT},
    memory::{self, MMU_PAGE_BYTES},
};
use oer_chips_family_boot::{
    Access, WaitFailure,
    flash::{FlashDriver, FlashPort, FlashReader, TimedReads, Words},
    mmu::{self, MmuRegisters, MmuWindow},
    wait::{BootDeadline, BootWait},
};
use oer_devices_spi_nor_flash_device::{commands, mapped};
use oer_portable_bounded::{Index, bits::U32};
use oer_portable_clock::Clock;
use oer_portable_command_port::{
    CommandPort, INPUT_WORDS, Input, MappedAccess, SpiMode, Transaction,
};
use oer_portable_mmio::Placement;
use oer_portable_time::Duration;

#[cfg(test)]
mod tests;

pub use spi0::InputTiming;

/// The keeper the take and the sweep are lent: the clock tree's boot
/// clock words, the flash clock and the flash controllers' reset among
/// them.
pub type Keeper = BootClocks;

/// The flash's reads the ROM reads a first image by: one for each mode
/// an image header names.
#[derive(Clone, Copy)]
enum BootRead {
    QuadIo,
    QuadOutput,
    DualIo,
    DualOutput,
}

/// The boot's read, by the facts' mode. An image header names no single
/// line mode: a build refuses one.
const BOOT_READ: BootRead = match FLASH_BOOT_MODE {
    SpiMode::QuadIo => BootRead::QuadIo,
    SpiMode::QuadOutput => BootRead::QuadOutput,
    SpiMode::DualIo => BootRead::DualIo,
    SpiMode::DualOutput => BootRead::DualOutput,
    SpiMode::Single => panic!("the ROM reads no first image on one line"),
};

/// The cache's access to the flash: the boot's read, as the flash's
/// device states it for a controller that sends it by itself.
const CACHE_ACCESS: MappedAccess<SpiMode> = match BOOT_READ {
    BootRead::QuadIo => mapped::quad_io_read(),
    BootRead::QuadOutput => mapped::quad_output_read(),
    BootRead::DualIo => mapped::dual_io_read(),
    BootRead::DualOutput => mapped::dual_output_read(),
};

/// The bytes an entry of the flash MMU maps, by the facts' page
/// (`[staged] mmu-page-bytes`): a build refuses a page the controller has
/// no code for.
const PAGE: FlashMmuPage = match MMU_PAGE_BYTES {
    0x4_0000 => FlashMmuPage::Kib256,
    0x2_0000 => FlashMmuPage::Kib128,
    0x1_0000 => FlashMmuPage::Kib64,
    0x8000 => FlashMmuPage::Kib32,
    _ => panic!("the flash MMU has no page of this size"),
};

/// The cache-side controller's set-up: the boot's read, the facts' MMU
/// page, and the chip-select times the vendor runs the flash with at its final rate,
/// both phases on, each one clock long (a time of 0).
///
/// SOURCE: ESP-IDF 9a97f6c5
/// `components/bootloader_support/bootloader_flash/src/bootloader_flash_config_esp32s31.c:40-45`
/// (`bootloader_flash_cs_timing_config`: `USER.CS_HOLD` and `USER.CS_SETUP`
/// set, `CTRL2.CS_HOLD_TIME` and `CTRL2.CS_SETUP_TIME` 0), called by
/// `bootloader_init_flash_configure` (`:218-222`). The application does not
/// write them again: `components/esp_system/port/cpu_start.c:679` calls it
/// only under `CONFIG_IDF_TARGET_ESP32`, and the S31 timing tuning
/// (`components/esp_hw_support/mspi/mspi_timing_tuning/port/esp32s31/mspi_timing_config.c`)
/// writes no chip-select word. Stand read
/// `research/709-what-the-bootstrap-takes-over-2026-12-20.md` §PR 6: the
/// loader leaves `CTRL2` 0x2c00 and `USER` 0x200000c0 on all three boards;
/// the ROM leaves setup 1 and hold 2, which the take does not keep.
const SET_UP: SetUp = SetUp {
    access: CACHE_ACCESS,
    chip_select_setup: Index::constant::<0>(),
    chip_select_hold: Index::constant::<0>(),
    page: PAGE,
};

/// The crystal undivided, every gate open: the flash clock the take wants.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_mspi/esp32s31/include/hal/mspi_ll.h:256-265`
/// (`FLASH_CLK_SRC_SEL`: 0 XTAL, 1 BBPLL, 2 CPLL); stand read
/// `research/709-what-the-bootstrap-takes-over-2026-12-20.md` §PR 6 (the
/// ROM leaves 0 with divider 0 after a DIO/80-MHz header, all three
/// boards). It depends on no PLL: the ROM leaves it, and the vendor's
/// loader leaves the CPLL / 4, which the CPU clock's set-up calibrates
/// again.
const FLASH_START: FlashClock = FlashClock {
    system: ClockGate::Enabled,
    pll: ClockGate::Enabled,
    core: ClockGate::Enabled,
    source: U32::constant::<0>(),
    divider: 0,
};

/// The sweep's flash clock: the 480-MHz SPLL divided by four, 120 MHz, its
/// gates open.
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/flash/timing.rs:73-90`
/// (`set_flash_clock_120mhz`: source 1, divider field 3).
const FLASH_TUNING: FlashClock = FlashClock {
    system: ClockGate::Enabled,
    pll: ClockGate::Enabled,
    core: ClockGate::Enabled,
    source: U32::constant::<1>(),
    divider: 3,
};

/// The flash's two controllers, one owner: the cache-side controller with
/// the flash MMU, and the command port.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Flash<P: Placement = spi0::Placed, Q: Placement = spi1::Placed> {
    controller: FlashController<P>,
    port: FlashCommandPort<Q>,
}

impl<P: Placement, Q: Placement> Flash<P, Q> {
    /// The owner of both controllers, untouched.
    pub const fn new(controller: FlashController<P>, port: FlashCommandPort<Q>) -> Self {
        Self { controller, port }
    }
}

/// The wait for the cache-side controller at rest before its reset: its
/// interface to the cache closed, every transfer inside ended. The longest
/// of them, one 64-byte line on two lines at the crystal's 40 MHz, takes
/// under 10 us, and the queues hold a few. The ROM's `SPI_init` polls the
/// same bit without a limit (`ip/spi-mem-c/block`); this bound is this
/// driver's.
pub const IDLE_WAIT: BootWait = const {
    match BootWait::new("flash-idle", Duration::from_millis(1)) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
};

/// One pulse of the reset both controllers share. It takes the proof that
/// the cache-side controller is at rest behind a closed interface, so no
/// transfer is cut. The pulse has no settle: the words read their reset
/// values at the first read after the release.
///
/// SOURCE(esp32s31): stand run `research/711-spi0-reset-run-2026-12-21.md`
/// §10 (both resets asserted, then released; the words read inside the
/// same masked stretch equal those read after it).
fn pulse<P: Placement, K: Placement>(keeper: &mut BootClocks<K>, _: Drained<'_, P>) {
    keeper.reset_flash_controller(Reset::Asserted);
    keeper.reset_flash_controller(Reset::Released);
}

/// The flash's command port, lent to the boot's read.
impl<P: Placement, Q: Placement> FlashPort for Flash<P, Q> {
    type Block = FlashCommandPort<Q>;

    fn command_port(&mut self, _: Access<'_>) -> &mut FlashCommandPort<Q> {
        &mut self.port
    }
}

/// The take's and the sweep's steps over both controllers and the keeper
/// lent for them.
///
/// The sweep's steps keep the order of their source: the flash clock,
/// then each controller's clock, then each one's dummy input; a
/// candidate's shared delays, the cache's extra dummy only for a cache
/// candidate, the cache-side controller's latch, the command port's extra
/// dummy and the latch again (the command port has none of its own).
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/flash/timing.rs:73-152`
/// (`set_flash_clock_120mhz`, `set_flash_timing`).
impl<P: Placement, Q: Placement, K: Placement> FlashDriver<BootClocks<K>> for Flash<P, Q> {
    type Timing = InputTiming;

    fn controllers(&self, _: Access<'_>) -> Words {
        match (self.controller.compare(&SET_UP), self.port.compare()) {
            (spi0::Words::Equal, spi1::Words::Equal) => Words::Equal,
            (spi0::Words::Differs, _) | (_, spi1::Words::Differs) => Words::Differs,
        }
    }

    /// The interface closed, the wait for the controller at rest, the
    /// pulse, SPI0's words, SPI1's, the one latch of the timing both
    /// share, and the interface opened. The order of the close, the wait,
    /// the reset and the words is the ROM's; the ROM opens the interface
    /// before it writes the cache's read, this set-up after every word.
    ///
    /// SOURCE(esp32s31): pinned rev0 ROM, Blobray function record of
    /// `SPI_init` @0x2f80eb0e (the close at 0x2f80eb22, the poll after it,
    /// the resets released at 0x2f80eb6e and 0x2f80eb74, the open at
    /// 0x2f80ec2c, `spi_cache_mode_switch` called after it).
    fn set_up_controllers<C: Clock + ?Sized>(
        &mut self,
        _: Access<'_>,
        keeper: &mut BootClocks<K>,
        idle: BootWait,
        deadline: &BootDeadline<'_, C>,
    ) -> Result<(), WaitFailure> {
        match deadline.carry(idle, self.controller.close(), Closed::drained) {
            Ok(drained) => pulse(keeper, drained),
            Err(failure) => {
                self.controller.open();
                return Err(failure);
            }
        }
        self.controller.set_up(&SET_UP);
        self.port.set_up();
        self.controller.latch_timing();
        self.controller.open();
        Ok(())
    }

    // The keeper's flash clock is the keeper's word, not a controller's:
    // it is compared and written by itself, with no reset. On every start
    // today it reads otherwise, for the vendor's loader leaves the CPLL
    // divided by four; the difference ends when the ROM loads the
    // bootstrap itself (tasks/709, PR 7, H and 8).
    fn start_clock(keeper: &BootClocks<K>, _: Access<'_>) -> Words {
        if keeper.flash_clock() == FLASH_START {
            Words::Equal
        } else {
            Words::Differs
        }
    }

    fn set_start_clock(keeper: &mut BootClocks<K>, _: Access<'_>) {
        keeper.set_flash_clock(FLASH_START);
    }

    fn select_tuning_clock(&mut self, _: Access<'_>, keeper: &mut BootClocks<K>) {
        keeper.set_flash_clock(FLASH_TUNING);
        self.controller.select_tuning_clock();
        self.port.select_tuning_clock();
        self.controller.select_dummy_input();
        self.port.select_dummy_input();
    }

    fn apply_timing(&mut self, _: Access<'_>, timing: InputTiming, reads: TimedReads) {
        self.controller.set_input_delays(timing);
        self.controller.set_timing(match reads {
            TimedReads::CommandPort => None,
            TimedReads::CommandPortAndCache => Some(timing.extra_dummy),
        });
        self.controller.latch_timing();
        self.port.set_timing(timing.extra_dummy);
        self.controller.latch_timing();
    }
}

/// The flash MMU's window: the chip facts' rendered base (`[memory]
/// flash-xip`) and page, the PAC's entries and page field.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/soc/esp32s31/include/soc/ext_mem_defs.h:19,75,85,93`
/// (`SOC_MMU_PAGE_SIZE`, `SOC_MMU_FLASH_VALID_VAL_MASK` 0x7ff,
/// `SOC_MMU_ENTRY_NUM`, `SOC_MMU_FLASH_VADDR_BASE`).
pub const WINDOW: MmuWindow = const {
    let entries = match spi0::ENTRIES.to_be_bytes() {
        [0, 0, high, low] => u16::from_be_bytes([high, low]),
        _ => panic!("the MMU's entries are a 16-bit count"),
    };
    match MmuWindow::new(
        memory::FLASH_XIP.start,
        MMU_PAGE_BYTES,
        entries,
        spi0::PHYSICAL_PAGES,
    ) {
        Some(window) => window,
        None => panic!("the flash MMU's pages fill its window"),
    }
};

/// The flash MMU's table. The window names no index past the table's
/// entries and no page past the entry's field: such an index reads as an
/// entry not to be mapped and writes nothing, such a page is written
/// invalid and reads back otherwise.
impl<P: Placement, Q: Placement> MmuRegisters for Flash<P, Q> {
    const WINDOW: MmuWindow = WINDOW;

    fn read_entry(&mut self, _: Access<'_>, index: u16) -> mmu::Entry {
        let Ok(index) = EntryIndex::new(usize::from(index)) else {
            return mmu::Entry::Foreign;
        };
        match self.controller.read_entry(index) {
            Some(page) => mmu::Entry::Page(page.get()),
            None => mmu::Entry::Free,
        }
    }

    fn write_entry(&mut self, _: Access<'_>, index: u16, page: u32) {
        let Ok(index) = EntryIndex::new(usize::from(index)) else {
            return;
        };
        self.controller.write_entry(index, U32::new(page).ok());
    }
}

/// The boot's reader of the flash through the command port at `Q`.
pub struct BootReader<Q: Placement = spi1::Placed>(PhantomData<Q>);

impl<Q: Placement> FlashReader for BootReader<Q> {
    type Block = FlashCommandPort<Q>;
    type Mode = SpiMode;
    type Port<'a, C: Clock + ?Sized + 'a>
        = BootPort<'a, Q, C>
    where
        Self: 'a;

    fn port<'a, C: Clock + ?Sized>(
        block: &'a mut FlashCommandPort<Q>,
        deadline: &'a BootDeadline<'a, C>,
    ) -> BootPort<'a, Q, C> {
        BootPort {
            port: block,
            deadline,
        }
    }

    fn read(address: u32, last_bit: Index<{ INPUT_WORDS * 32 }>) -> Transaction<SpiMode> {
        match BOOT_READ {
            BootRead::QuadIo => commands::quad_io_read(address, last_bit),
            BootRead::QuadOutput => commands::quad_output_read(address, last_bit),
            BootRead::DualIo => commands::dual_io_read(address, last_bit),
            BootRead::DualOutput => commands::dual_output_read(address, last_bit),
        }
    }
}

/// The flash's command port under the boot's deadline.
pub struct BootPort<'a, Q: Placement, C: Clock + ?Sized> {
    port: &'a mut FlashCommandPort<Q>,
    deadline: &'a BootDeadline<'a, C>,
}

/// The port after its transaction ended, as the boot reads its input.
pub struct BootInput<'a, Q: Placement>(Ended<'a, Q>);

impl<Q: Placement> Input for BootInput<'_, Q> {
    fn word(&self, index: Index<INPUT_WORDS>) -> u32 {
        self.0.word(index)
    }
}

impl<Q: Placement, C: Clock + ?Sized> CommandPort for BootPort<'_, Q, C> {
    type Mode = SpiMode;
    type Wait = BootWait;
    type Exhausted = WaitFailure;
    type Ended<'a>
        = BootInput<'a, Q>
    where
        Self: 'a;

    fn transact(
        &mut self,
        transaction: &Transaction<SpiMode>,
        wait: BootWait,
    ) -> Result<BootInput<'_, Q>, WaitFailure> {
        // No phase of a running command changes: the whole command word
        // is idle before the transaction is set up.
        let mut idle = self
            .deadline
            .carry(wait, &mut *self.port, |port| port.idle())?;
        // The flash's chip select is where the module wires it (the
        // facts' `attach`).
        idle.configure(transaction, FLASH_CHIP_SELECT);
        let running = self.deadline.carry(wait, idle, |idle| idle.start())?;
        self.deadline
            .carry(wait, running, |running| running.end())
            .map(BootInput)
    }
}
