//! The flash owner: the flash's command port (`FLASH_SPI1`), the
//! controllers' input timing words and the flash MMU (`FLASH_SPI0`).

use oer_chips_esp32s31_ip_spi1_mem_c_block::{FlashCommandPort, TimingWords};
use oer_chips_family_boot::{
    Access,
    flash::{FlashPort, FlashTimingRegisters},
    mmu::{MmuEntry, MmuRegisters, MmuTarget},
};
use oer_portable_bounded::bits::U32;
use oer_portable_mmio::{Fixed, Placement};

use oer_chips_esp32s31_pac::{
    instances,
    spi_mem_c::{self as spi0, Spi0Flash},
    spi1_mem_c::Spi1Flash,
};

/// The flash command port (`FLASH_SPI1`) and the flash cache's controller
/// (`FLASH_SPI0`).
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct FlashRegisters<
    P: Placement = Fixed<{ instances::spi0::BASE }>,
    Q: Placement = Fixed<{ instances::spi1::BASE }>,
> {
    spi0: Spi0Flash<P>,
    spi1: FlashCommandPort<Q>,
}

impl FlashRegisters {
    /// Own the bootstrap's flash parts.
    pub(crate) fn new(spi0: Spi0Flash, spi1: Spi1Flash) -> Self {
        Self {
            spi0,
            spi1: FlashCommandPort::new(spi1),
        }
    }
}

impl<P: Placement, Q: Placement> FlashRegisters<P, Q> {
    /// The cache's controller's chip-select phases and times as they read.
    pub(super) fn read_chip_select(&self) -> ChipSelectTimes {
        let user = self.spi0.read_spi_mem_user();
        let times = self.spi0.read_spi_mem_ctrl2();
        ChipSelectTimes {
            setup: user.spi_mem_cs_setup(),
            hold: user.spi_mem_cs_hold(),
            setup_time: times.spi_mem_cs_setup_time(),
            hold_time: times.spi_mem_cs_hold_time(),
        }
    }

    /// Write each of `times`' four fields to its own place.
    pub(super) fn write_chip_select(&mut self, times: ChipSelectTimes) {
        self.spi0.modify_spi_mem_ctrl2(|w| {
            w.set_spi_mem_cs_setup_time(times.setup_time)
                .set_spi_mem_cs_hold_time(times.hold_time);
        });
        self.spi0.modify_spi_mem_user(|w| {
            w.assign_spi_mem_cs_setup(times.setup)
                .assign_spi_mem_cs_hold(times.hold);
        });
    }
}

/// The flash's command port, lent to the boot's read.
impl<P: Placement, Q: Placement> FlashPort for FlashRegisters<P, Q> {
    type Block = FlashCommandPort<Q>;

    fn command_port(&mut self, _: Access<'_>) -> &mut FlashCommandPort<Q> {
        &mut self.spi1
    }
}

/// One candidate of the flash input timing: the delay mode and number of
/// every data input, and the extra dummy cycles.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlashTimingCandidate {
    pub din_mode: U32<3>,
    pub din_num: U32<2>,
    pub extra_dummy: U32<3>,
}

/// The timing words as the bootloader left them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlashTimingWords {
    spi0_clock: spi0::spi_mem_clock::R,
    spi0_fdummy_rin: bool,
    din_mode: spi0::spi_mem_din_mode::R,
    din_num: spi0::spi_mem_din_num::R,
    spi0_timing: spi0::spi_mem_timing_cali::R,
    spi1: TimingWords,
}

/// The cache's controller's chip-select setup and hold: each phase's
/// enable and its length in SPI clocks less one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChipSelectTimes {
    pub(super) setup: bool,
    pub(super) hold: bool,
    pub(super) setup_time: U32<5>,
    pub(super) hold_time: U32<5>,
}

/// The chip-select times the vendor runs the flash with at its final
/// rate: both phases on, each one SPI clock long.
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
const START_CHIP_SELECT: ChipSelectTimes = ChipSelectTimes {
    setup: true,
    hold: true,
    setup_time: U32::constant::<0>(),
    hold_time: U32::constant::<0>(),
};

/// The controllers' input timing at the sweep's clock: both controllers on
/// the undivided system clock with dummy input on it; the shared delay
/// words latched by `FLASH_SPI0`'s update, the cache's extra dummy changed
/// only for a cache candidate.
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/flash/timing.rs:73-152`
/// (`set_flash_clock_120mhz`, `set_flash_timing`) and `:322-336` (the
/// rollback, `FLASH_SPI0`'s update last).
impl<P: Placement, Q: Placement> FlashTimingRegisters for FlashRegisters<P, Q> {
    type ChipSelect = ChipSelectTimes;
    const START_CHIP_SELECT: ChipSelectTimes = START_CHIP_SELECT;

    fn chip_select(&self, _: Access<'_>) -> ChipSelectTimes {
        self.read_chip_select()
    }

    fn set_chip_select(&mut self, _: Access<'_>, times: ChipSelectTimes) {
        self.write_chip_select(times);
    }

    type Timing = FlashTimingCandidate;
    type Saved = FlashTimingWords;

    fn save_timing(&self, _: Access<'_>) -> FlashTimingWords {
        FlashTimingWords {
            spi0_clock: self.spi0.read_spi_mem_clock(),
            spi0_fdummy_rin: self.spi0.read_spi_mem_ctrl().spi_mem_fdummy_rin(),
            din_mode: self.spi0.read_spi_mem_din_mode(),
            din_num: self.spi0.read_spi_mem_din_num(),
            spi0_timing: self.spi0.read_spi_mem_timing_cali(),
            spi1: self.spi1.timing_words(),
        }
    }

    fn select_tuning_input(&mut self, _: Access<'_>) {
        self.spi0.modify_spi_mem_clock(|w| {
            w.set_spi_mem_clk_equ_sysclk(
                oer_chips_esp32s31_pac::dictionaries::MspiClockDivision::Undivided,
            )
            .set_spi_mem_clkcnt_n(0)
            .set_spi_mem_clkcnt_h(0)
            .set_spi_mem_clkcnt_l(0);
        });
        self.spi1.select_tuning_clock();
        self.spi0.modify_spi_mem_ctrl(|w| {
            w.set_spi_mem_fdummy_rin();
        });
        self.spi1.select_dummy_input();
    }

    fn apply_timing(&mut self, _: Access<'_>, timing: FlashTimingCandidate, cache: bool) {
        let mode = timing.din_mode;
        self.spi0.modify_spi_mem_din_mode(|w| {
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
        self.spi0.modify_spi_mem_din_num(|w| {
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
        let calibrated = timing.extra_dummy.get() != 0;
        self.spi0.modify_spi_mem_timing_cali(|w| {
            w.set_spi_mem_timing_clk_ena();
            if cache {
                w.assign_spi_mem_timing_cali(calibrated)
                    .set_spi_mem_extra_dummy_cyclelen(timing.extra_dummy);
            }
        });
        self.spi0.trigger_spi_mem_timing_cali_update();
        self.spi1.set_timing(timing.extra_dummy);
        // SPI1 has no update: FLASH_SPI0's latches the shared delay path.
        self.spi0.trigger_spi_mem_timing_cali_update();
    }

    fn restore_timing(&mut self, _: Access<'_>, saved: FlashTimingWords) {
        let clock = saved.spi0_clock;
        self.spi0.modify_spi_mem_clock(|w| {
            w.set_spi_mem_clk_equ_sysclk(clock.spi_mem_clk_equ_sysclk())
                .set_spi_mem_clkcnt_n(clock.spi_mem_clkcnt_n())
                .set_spi_mem_clkcnt_h(clock.spi_mem_clkcnt_h())
                .set_spi_mem_clkcnt_l(clock.spi_mem_clkcnt_l());
        });
        self.spi1.restore_clock(saved.spi1);
        self.spi0.modify_spi_mem_ctrl(|w| {
            w.assign_spi_mem_fdummy_rin(saved.spi0_fdummy_rin);
        });
        self.spi1.restore_dummy_input(saved.spi1);
        let mode = saved.din_mode;
        self.spi0.modify_spi_mem_din_mode(|w| {
            w.set_spi_mem_din0_mode(mode.spi_mem_din0_mode())
                .set_spi_mem_din1_mode(mode.spi_mem_din1_mode())
                .set_spi_mem_din2_mode(mode.spi_mem_din2_mode())
                .set_spi_mem_din3_mode(mode.spi_mem_din3_mode())
                .set_spi_mem_din4_mode(mode.spi_mem_din4_mode())
                .set_spi_mem_din5_mode(mode.spi_mem_din5_mode())
                .set_spi_mem_din6_mode(mode.spi_mem_din6_mode())
                .set_spi_mem_din7_mode(mode.spi_mem_din7_mode())
                .set_spi_mem_dins_mode(mode.spi_mem_dins_mode());
        });
        let num = saved.din_num;
        self.spi0.modify_spi_mem_din_num(|w| {
            w.set_spi_mem_din0_num(num.spi_mem_din0_num())
                .set_spi_mem_din1_num(num.spi_mem_din1_num())
                .set_spi_mem_din2_num(num.spi_mem_din2_num())
                .set_spi_mem_din3_num(num.spi_mem_din3_num())
                .set_spi_mem_din4_num(num.spi_mem_din4_num())
                .set_spi_mem_din5_num(num.spi_mem_din5_num())
                .set_spi_mem_din6_num(num.spi_mem_din6_num())
                .set_spi_mem_din7_num(num.spi_mem_din7_num())
                .set_spi_mem_dins_num(num.spi_mem_dins_num());
        });
        self.spi1.restore_timing(saved.spi1);
        let timing = saved.spi0_timing;
        self.spi0.modify_spi_mem_timing_cali(|w| {
            w.assign_spi_mem_timing_clk_ena(timing.spi_mem_timing_clk_ena())
                .assign_spi_mem_timing_cali(timing.spi_mem_timing_cali())
                .set_spi_mem_extra_dummy_cyclelen(timing.spi_mem_extra_dummy_cyclelen());
        });
        self.spi0.trigger_spi_mem_timing_cali_update();
    }
}

/// The flash MMU (`FLASH_SPI0`): an entry's index, then its content: the
/// physical page and the valid flag; a flash entry maps flash alone, so a
/// PSRAM target is written invalid and reads back otherwise.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_cache/esp32s31/include/hal/mmu_ll.h:309-366` (index,
/// then content) and `components/soc/esp32s31/include/soc/ext_mem_defs.h:57,75`
/// (the valid flag, 11 page bits); plaintext flash: `SENSITIVE` stays clear.
impl<P: Placement, Q: Placement> MmuRegisters for FlashRegisters<P, Q> {
    fn read_entry(&mut self, _: Access<'_>, index: u16) -> Option<MmuEntry> {
        self.spi0.modify_spi_mem_mmu_item_index(|w| {
            w.set_spi_mmu_item_index(u32::from(index));
        });
        let content = self.spi0.read_mmu_item_content();
        content.valid().then(|| MmuEntry {
            target: MmuTarget::Flash,
            page: content.paddr().get(),
        })
    }

    fn write_entry(&mut self, _: Access<'_>, index: u16, entry: MmuEntry) {
        let page = match entry.target {
            MmuTarget::Flash => U32::new(entry.page).ok(),
            MmuTarget::Psram => None,
        };
        self.spi0.modify_spi_mem_mmu_item_index(|w| {
            w.set_spi_mmu_item_index(u32::from(index));
        });
        self.spi0.modify_mmu_item_content(|w| {
            w.set_paddr(page.unwrap_or(U32::constant::<0>()))
                .assign_valid(page.is_some())
                .clear_sensitive();
        });
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<'a, 'b> FlashRegisters<oer_portable_mmio::Host<'a>, oer_portable_mmio::Host<'b>> {
    /// The flash owner over host memory from each instance's base.
    pub fn host(
        spi0: &'a mut [u32],
        spi1: &'b mut [u32],
    ) -> Result<Self, oer_portable_mmio::HostTooSmall> {
        Ok(Self {
            spi0: Spi0Flash::host(spi0)?,
            spi1: FlashCommandPort::new(Spi1Flash::host(spi1)?),
        })
    }
}
