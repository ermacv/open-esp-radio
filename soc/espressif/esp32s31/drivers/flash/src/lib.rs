//! The flash driver: the owner of the flash's two controllers, the
//! cache-side one (`SPI0`, the block
//! `oer-ip-espressif-spi-mem-c-block`) and the command port (`SPI1`,
//! `oer-ip-espressif-spi1-mem-c-block`), which it joins to the
//! module's flash (`ip/jedec/spi-nor`) where the chip's facts wire
//! it.
//!
//! - **The take** ([`Flash::compare`], [`Difference::set_up`]): one reset reaches both controllers, a
//!   word of the clocks' block, which holds the flash clock too, so one owner
//!   holds the three. Each block answers whether its words read as its set-up
//!   writes them; equal in both and the clock the start's, the driver
//!   writes nothing. The set-up holds no input timing: one an earlier
//!   stage left is a difference, the sweep follows the take, and nothing
//!   of it is kept to be written back. The flash MMU's entries are not
//!   written: the reset keeps them, and changes the bytes an entry maps,
//!   which the set-up writes.
//! - **At rest** ([`rest::AtRest`]): the reset, a set-up, the flash clock,
//!   a controller's clock and the delay path are written only while no
//!   transfer runs. The cache's interface is closed, the cache-side
//!   controller awaited until it is idle, and the interface opened by the
//!   guard's end.
//! - **The map** ([`Flash::map_image`]): the image's pages in the flash
//!   MMU's free entries, through the family's mapping.
//! - **The sweep** ([`Flash::tune`]): the flash clock at 120 MHz and the
//!   timing of the flash's inputs found for it.
//! - **The read** ([`read`]) is the flash's read in the mode the ROM reads
//!   the first image in (`[rom.boot] first-image-mode`, rendered as
//!   `FLASH_BOOT_MODE`), which the stages after it keep: chosen at compile
//!   time, for the command port's transactions and for the cache's access
//!   alike.
//! - The chip select is the module's (`FLASH_CHIP_SELECT`).
//! - Each transaction's polls (the port idle, its start, its end) run
//!   under the boot's one named wait, each from its own start.
//!
//! SOURCE(esp32s31): HW_S31_FLASH_RESET_WORDS_20261221: the flash
//! controller's reset returns both controllers' words to their reset values
//! and keeps the MMU; a read through the window after it, with no set-up,
//! takes a load access fault.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

use oer_ip_espressif_cache_block::{CORE_0, Suspended};
use oer_ip_espressif_spi_mem_c_block::{
    self as spi0, ChipSelectAround, FlashController, FlashMmuPage, SetUp,
};
use oer_ip_espressif_spi1_mem_c_block::{self as spi1, FlashCommandPort};
use oer_ip_jedec_spi_nor_block::mapped;
use oer_portable_bus_contracts_command_port::{MappedAccess, SpiMode};
use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::{Deadlines, Duration};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block as clkrst;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    ClockGate, FlashClock, FlashControllerClock,
};
use oer_soc_espressif_esp32s31_knowledge::{devices::FLASH_BOOT_MODE, memory::MMU_PAGE_BYTES};
use oer_soc_espressif_family_boot::{
    WaitFailure,
    flash::{FlashStart, Words},
    wait::{BootDeadline, BootWait},
};

mod mmu;
mod read;
mod rest;
#[cfg(test)]
mod tests;
mod tuning;

pub use mmu::WINDOW;
pub use read::{FlashGeometry, read};
pub use spi0::InputTiming;
pub use tuning::{
    TIMING_CANDIDATES, TUNING_PAGE_BYTES, TuningPage, TuningProfile, TuningRegion, TuningWaits,
};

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
/// both phases on, each one clock long (a field of 0).
///
/// SOURCE: ESP-IDF 9a97f6c5
/// `components/bootloader_support/bootloader_flash/src/bootloader_flash_config_esp32s31.c:40-45`
/// (`bootloader_flash_cs_timing_config`: `USER.CS_HOLD` and `USER.CS_SETUP`
/// set, `CTRL2.CS_HOLD_TIME` and `CTRL2.CS_SETUP_TIME` 0), called by
/// `bootloader_init_flash_configure` (`:218-222`). The application does not
/// write them again: `components/esp_system/port/cpu_start.c:679` calls it only
/// under `CONFIG_IDF_TARGET_ESP32`, and the S31 timing tuning
/// (`components/esp_hw_support/mspi/mspi_timing_tuning/port/esp32s31/mspi_timing_config.c`)
/// writes no chip-select word. HW_S31_FLASH_WORDS_AT_BOOT_20261220: the loader
/// leaves `CTRL2` 0x2c00 and `USER` 0x200000c0 on all three boards; the ROM
/// leaves setup 1 and hold 2, which the take does not keep.
const SET_UP: SetUp = SetUp {
    access: CACHE_ACCESS,
    chip_select: ChipSelectAround::constant::<1, 1>(),
    page: PAGE,
};

/// The crystal undivided, every gate open: the flash clock the take wants.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_mspi/esp32s31/include/hal/mspi_ll.h:256-265`
/// (`FLASH_CLK_SRC_SEL`: 0 XTAL, 1 BBPLL, 2 CPLL);
/// HW_S31_FLASH_WORDS_AT_BOOT_20261220 (the ROM leaves 0 with divider 0
/// after a DIO/80-MHz header, all three boards). It depends on no PLL: the
/// ROM leaves it, and the vendor's loader leaves the CPLL / 4, which the
/// CPU clock's set-up calibrates again.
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
/// the flash MMU, the command port, and the word of their clock and reset.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Flash<
    P: Placement = clkrst::FlashControllerPlaced,
    Q: Placement = clkrst::FlashPortPlaced,
    K: Placement = clkrst::Placed,
> {
    controller: FlashController<P>,
    port: FlashCommandPort<Q>,
    clock: FlashControllerClock<K>,
}

impl<P: Placement, Q: Placement, K: Placement> Flash<P, Q, K> {
    /// The owner of both controllers and their clock, untouched.
    pub const fn new(
        controller: FlashController<P>,
        port: FlashCommandPort<Q>,
        clock: FlashControllerClock<K>,
    ) -> Self {
        Self {
            controller,
            port,
            clock,
        }
    }
}

/// The wait for the cache-side controller at rest: its interface to the
/// cache closed, every transfer inside ended. The longest of them, one
/// 64-byte line on two lines at the crystal's 40 MHz, takes under 10 us,
/// and the queues hold a few: 22.5 us at the longest were seen behind a
/// close inside a preload (HW_S31_SPI0_BEHIND_A_CLOSE_20261230). The ROM's `SPI_init` polls the same bit
/// without a limit (`ip/spi-mem-c/block`); this bound is this driver's.
pub const IDLE_WAIT: BootWait = const {
    match BootWait::new("flash-idle", Duration::from_millis(1)) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
};

/// One user command of the flash's command port: 64 bytes at the
/// bootloader's 80 MHz take microseconds. The
/// ROM's `Wait_SPI_Idle` and `SPI_read_data` poll `CMD.USR` without a
/// time limit; this bound is this driver's.
pub const COMMAND_WAIT: BootWait = const {
    match BootWait::new("spi-command", Duration::from_millis(1)) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
};

/// A core 0 whose instruction fetch is suspended, as the operations that
/// write the controllers require it: the flash may answer otherwise than
/// the cache expects until its words hold again.
pub type FetchSuspended<'a, S> = Suspended<'a, CORE_0, S>;

/// How [`Flash::compare`] found the controllers.
#[must_use = "a difference is set up"]
pub enum Found<'a, P: Placement, Q: Placement, K: Placement> {
    /// Every word as the take wants it: nothing is to do.
    AsWanted(FlashStart),
    /// Something differs, and must be set up.
    Differs(Difference<'a, P, Q, K>),
}

/// What of the controllers and the flash clock differs from the take's
/// set-up, with what writes it.
#[must_use = "a difference is set up"]
pub struct Difference<'a, P: Placement, Q: Placement, K: Placement> {
    flash: &'a mut Flash<P, Q, K>,
    /// What was found, one of the two at least different.
    start: FlashStart,
}

impl<P: Placement, Q: Placement, K: Placement> Flash<P, Q, K> {
    /// Compare the controllers as an earlier stage left them running, the
    /// cache fetching this image's code through them, with their set-up,
    /// and the flash clock with the start's. It writes nothing.
    ///
    /// On every start today the clock reads otherwise, for the vendor's
    /// loader leaves the CPLL divided by four; the difference ends when the
    /// ROM loads the bootstrap itself.
    pub fn compare(&mut self) -> Found<'_, P, Q, K> {
        let start = FlashStart {
            controllers: match (self.controller.compare(&SET_UP), self.port.compare()) {
                (spi0::Words::Equal, spi1::Words::Equal) => Words::Equal,
                _ => Words::Differs,
            },
            clock: if self.clock.read() == FLASH_START {
                Words::Equal
            } else {
                Words::Differs
            },
        };
        match (start.controllers, start.clock) {
            (Words::Equal, Words::Equal) => Found::AsWanted(start),
            _ => Found::Differs(Difference { flash: self, start }),
        }
    }
}

impl<P: Placement, Q: Placement, K: Placement> Difference<'_, P, Q, K> {
    /// Bring the controllers to rest, once, and there set both up (their
    /// reset first) where they differed and write the clock where it
    /// differed; what was found.
    ///
    /// The caller runs from internal SRAM, before any owner sets up a PLL
    /// the flash clock may come from.
    ///
    /// # Errors
    ///
    /// The controllers did not come to rest within `idle`. Then nothing is
    /// reset, neither a set-up nor the clock is written, and the interface
    /// is open.
    pub fn set_up<S, C, D>(
        self,
        suspended: &FetchSuspended<'_, S>,
        idle: BootWait,
        deadline: &BootDeadline<'_, C, D>,
    ) -> Result<FlashStart, WaitFailure>
    where
        S: Placement,
        C: Clock<D> + ?Sized,
        D: Deadlines,
    {
        let Self { flash, start } = self;
        let mut rest = flash.at_rest(suspended, idle, deadline)?;
        if start.controllers == Words::Differs {
            rest.set_up();
        }
        if start.clock == Words::Differs {
            rest.set_clock(FLASH_START);
        }
        Ok(start)
    }
}
