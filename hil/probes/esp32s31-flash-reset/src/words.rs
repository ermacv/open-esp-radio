//! The words the probe keeps, each whole as the hardware has it
//! (`record-words` in the register model's policy), the
//! reset's pulse and the flash driver's take.

use oer_hil_services_flash_reset::{
    Controller, Ctrl1, Ctrl2, Found, MMU_CHUNK, RECORD_CHUNK, ResetLine, ResetState, Resets, Start,
    TimingCali, Words,
};
use oer_portable_machine_riscv::HartCycles;
use oer_portable_time_values::{CounterRate, Deadlines, DomainInstant, Duration};
use oer_portable_values_bounded::Index;
use oer_portable_values_counter::{Reading, Ticks};
use oer_soc_espressif_esp32s31_drivers_cache::{self as cache, CORE_0, L1Cache, Suspended};
use oer_soc_espressif_esp32s31_drivers_flash::{Flash, Found as Compared, IDLE_WAIT};
use oer_soc_espressif_esp32s31_hal::system::boot::CPLL;
use oer_soc_espressif_esp32s31_hal::system::root::FlashParts;
use oer_soc_espressif_esp32s31_ip_cache_block::Placed;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{BootClocks, Reset};
use oer_soc_espressif_esp32s31_ip_spi_mem_c_block::{EntryIndex, FlashController};
use oer_soc_espressif_esp32s31_ip_spi1_mem_c_block::FlashCommandPort;
use oer_soc_espressif_family_boot::flash::{self, FlashStart};
use oer_soc_espressif_family_boot::wait::{BootBudget, BootDeadline};

/// A reset as the service carries it.
#[inline(always)]
fn line(line: oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::ResetLine) -> ResetLine {
    ResetLine {
        state: match line.state {
            Reset::Asserted => ResetState::Asserted,
            Reset::Released => ResetState::Released,
        },
        held_out: line.held_out,
    }
}

/// The words as they read now. Inlined, so that the pulse's copy lies in
/// SRAM with it (the image's hot-reach report).
#[inline(always)]
pub fn read(flash: &FlashParts, clocks: &BootClocks) -> Words {
    let spi0 = &flash.cache_side;
    let spi1 = &flash.command_port;
    let resets = clocks.flash_controller_resets();
    let ctrl1 = spi0.read_spi_mem_ctrl1();
    let ctrl2 = spi0.read_spi_mem_ctrl2();
    let timing = spi0.read_spi_mem_timing_cali();
    Words {
        cache_side: [
            spi0.read_spi_mem_ctrl().record_word(),
            spi0.read_spi_mem_user().record_word(),
            spi0.read_spi_mem_user1().record_word(),
            spi0.read_spi_mem_user2().record_word(),
            spi0.read_spi_mem_rd_status().record_word(),
            spi0.read_spi_mem_clock().record_word(),
            spi0.read_spi_mem_din_mode().record_word(),
            spi0.read_spi_mem_din_num().record_word(),
        ],
        cache_side_ctrl1: Ctrl1([
            ctrl1.spi_mem_clk_mode().get(),
            u32::from(ctrl1.spi_ar_size0_1_support_en()),
            u32::from(ctrl1.spi_aw_size0_1_support_en()),
            u32::from(ctrl1.spi_mem_rresp_ecc_err_en()),
            u32::from(ctrl1.spi_mem_ar_splice_en()),
            u32::from(ctrl1.spi_mem_aw_splice_en()),
            u32::from(ctrl1.spi_mem_ram0_en()),
            u32::from(ctrl1.spi_mem_dual_ram_en()),
            u32::from(ctrl1.spi_mem_fast_write_en()),
        ]),
        cache_side_ctrl2: Ctrl2([
            ctrl2.spi_mem_cs_setup_time().get(),
            ctrl2.spi_mem_cs_hold_time().get(),
            ctrl2.spi_mem_ecc_cs_hold_time().get(),
            u32::from(ctrl2.spi_mem_ecc_skip_page_corner()),
            u32::from(ctrl2.spi_mem_ecc_16to18_byte_en()),
            u32::from(ctrl2.spi_mem_split_trans_en()),
            ctrl2.spi_mem_cs_hold_delay().get(),
        ]),
        cache_side_timing: TimingCali([
            u32::from(timing.spi_mem_timing_clk_ena()),
            u32::from(timing.spi_mem_timing_cali()),
            timing.spi_mem_extra_dummy_cyclelen().get(),
            u32::from(timing.spi_mem_dll_timing_cali()),
        ]),
        command_port: [
            spi1.read_ctrl().record_word(),
            spi1.read_clock().record_word(),
            spi1.read_user().record_word(),
            spi1.read_user1().record_word(),
            spi1.read_user2().record_word(),
            spi1.read_timing_cali().record_word(),
        ],
        resets: Resets {
            axi: line(resets.axi),
            apb: line(resets.apb),
        },
    }
}

/// [`RECORD_CHUNK`] recorded words of `controller` from `first`, by the
/// service's list; `None` past its end. Every word of the list is read, and
/// the chunk answered: no word of it reads with a side effect
/// (`record-words`).
pub fn record(
    flash: &FlashParts,
    controller: Controller,
    first: u16,
) -> Option<[u32; RECORD_CHUNK]> {
    macro_rules! values {
        ($($reader:ident($($index:literal)?);)*) => {
            [$(part!().$reader($(Index::constant::<$index>())?).record_word()),*]
        };
    }
    match controller {
        Controller::CacheSide => {
            macro_rules! part {
                () => {
                    flash.cache_side
                };
            }
            chunk(
                &oer_hil_services_flash_reset::cache_side_words!(values),
                first,
            )
        }
        Controller::CommandPort => {
            macro_rules! part {
                () => {
                    flash.command_port
                };
            }
            chunk(
                &oer_hil_services_flash_reset::command_port_words!(values),
                first,
            )
        }
    }
}

/// The words of `list` from `first`, zeros past its end; `None` if `first`
/// is no index of it.
fn chunk(list: &[u32], first: u16) -> Option<[u32; RECORD_CHUNK]> {
    let from = list
        .get(usize::from(first)..)
        .filter(|from| !from.is_empty())?;
    let mut values = [0; RECORD_CHUNK];
    for (slot, value) in values.iter_mut().zip(from) {
        *slot = *value;
    }
    Some(values)
}

/// Pulse the flash controller's reset, both resets asserted and then both
/// released, and read the words, with this hart's interrupts masked from
/// before the first write to after the last read. Its code lies in SRAM
/// and reaches nothing outside it (the image's hot-reach report); its
/// stack and the words it returns lie in PSRAM, which the cache keeps
/// reaching (the flash controller's reset is not the PSRAM's). Nothing it
/// runs reads the flash's window. The stretch is 101 instructions (the
/// image's stretch report): 2 writes and 19 reads of registers over the
/// peripheral bus; the cycles it took are its answer, measured from the
/// mask to the last read.
#[oer_portable_memory_hot::hot(1)]
pub fn pulse(flash: &FlashParts, clocks: &mut BootClocks) -> (Words, Ticks<HartCycles>) {
    oer_portable_machine_riscv::interrupt_free(|| {
        let start = oer_portable_machine_riscv::cycle32();
        clocks.reset_flash_controller(Reset::Asserted);
        clocks.reset_flash_controller(Reset::Released);
        let words = read(flash, clocks);
        (words, oer_portable_machine_riscv::cycle32().since(start))
    })
}

/// The time of the take's waits: this hart's cycles since the count
/// `begun`, at the CPU PLL's rate the bootstrap leaves. The counter wraps
/// after 13 s, far past [`BUDGET`]. The controllers' wait before their
/// reset is a wait for the hardware and ends by it.
pub struct Cycles {
    begun: Reading<HartCycles>,
}

impl Cycles {
    /// The time from the reading `begun`.
    pub const fn since(begun: Reading<HartCycles>) -> Self {
        Self { begun }
    }
}

/// The time of [`Cycles`]: from its own beginning, which is not the boot's.
#[derive(Debug)]
pub enum SinceBegun {}

impl Deadlines for SinceBegun {}

/// The CPU's cycles in a microsecond, at the CPU PLL's rate.
pub const MICROSECOND: Ticks<HartCycles> = CounterRate::new(CPLL).micro_up();

impl oer_portable_time_contracts_clock::Clock<SinceBegun> for Cycles {
    #[inline(always)]
    fn now(&self) -> DomainInstant<SinceBegun> {
        let passed = oer_portable_machine_riscv::cycle32().since(self.begun);
        // By the cycles of a microsecond and not by the rate, whose division is of 64
        // bits: this code runs from SRAM with the flash away.
        DomainInstant::from_micros(passed.whole(MICROSECOND).map_or(0, u64::from))
    }
}

/// The two takes' budget: above each of their waits' bounds, below a watchdog
/// nothing here arms anew.
const BUDGET: BootBudget = const {
    match BootBudget::below(Duration::from_millis(100), Duration::from_secs(1)) {
        Some(budget) => budget,
        None => panic!("the budget is below its watchdog"),
    }
};

/// What a take found, as the service carries it.
#[inline(always)]
fn start(start: FlashStart) -> Start {
    let found = |words| match words {
        flash::Words::Equal => Found::Equal,
        flash::Words::Differs => Found::Differs,
    };
    Start {
        controllers: found(start.controllers),
        clock: found(start.clock),
    }
}

/// Core 0's instruction fetch suspended by the bootstrap's own suspension
/// and waits; `None` if one of them failed. This image's code runs from
/// PSRAM, through the bus the suspension shuts, so all of it lies in SRAM:
/// this function's own body, and the suspension's, which has no other
/// caller here and is inlined into it. The image's hot-reach report shows
/// it (`runtime-hot-reach.txt`: no hot function reaches code outside SRAM).
#[oer_portable_memory_hot::hot(1)]
pub fn suspend<'a>(
    caches: &'a mut L1Cache,
    deadline: &BootDeadline<'_, Cycles, SinceBegun>,
) -> Option<Suspended<'a, CORE_0, Placed>> {
    cache::suspend(
        caches.instruction_cache::<CORE_0>(),
        &cache::SUSPEND,
        deadline,
    )
    .ok()
}

/// One take of the flash driver, as the bootstrap runs it before the
/// tuning: the compare, and where it found a difference the set-up with
/// core 0's fetch suspended. `None` if a wait of it failed. A function of
/// its own in SRAM, so that the driver's reset and set-ups, inlined into
/// it, run from there as the pulse does.
#[oer_portable_memory_hot::hot(1)]
fn once(
    driver: &mut Flash,
    clocks: &mut BootClocks,
    caches: &mut L1Cache,
    deadline: &BootDeadline<'_, Cycles, SinceBegun>,
) -> Option<Start> {
    let found = match driver.compare(clocks) {
        Compared::AsWanted(found) => found,
        Compared::Differs(difference) => {
            let suspended = suspend(caches, deadline)?;
            difference.set_up(&suspended, IDLE_WAIT, deadline).ok()?
        }
    };
    Some(start(found))
}

/// The flash driver's take and then the same take once more, with this
/// hart's interrupts masked from before the first to after the second.
/// The driver is made of the controllers' parts and keeps them: nothing
/// gives a block's part back. `None` is a take whose wait failed.
///
/// After the probe's pulse the first take finds the controllers' words at
/// their reset values and resets them itself before both set-ups; the
/// second shows what the first left.
#[oer_portable_memory_hot::hot(1)]
pub fn take(
    parts: FlashParts,
    clocks: &mut BootClocks,
    caches: &mut L1Cache,
) -> Option<(Start, Start, Ticks<HartCycles>)> {
    let mut driver = Flash::new(
        FlashController::new(parts.cache_side),
        FlashCommandPort::new(parts.command_port),
    );
    oer_portable_machine_riscv::interrupt_free(|| {
        let begun = oer_portable_machine_riscv::cycle32();
        let clock = Cycles::since(begun);
        let deadline = BootDeadline::start(&clock, BUDGET);
        let first = once(&mut driver, clocks, caches, &deadline)?;
        let second = once(&mut driver, clocks, caches, &deadline)?;
        Some((
            first,
            second,
            oer_portable_machine_riscv::cycle32().since(begun),
        ))
    })
}

/// [`MMU_CHUNK`] entries of the flash MMU from `first`, each read through
/// `MMU_ITEM_INDEX` and `MMU_ITEM_CONTENT`; `None` past the window.
pub fn mmu(flash: &mut FlashParts, first: u16) -> Option<[u32; MMU_CHUNK]> {
    let mut read = [0; MMU_CHUNK];
    let mut next = EntryIndex::new(usize::from(first)).ok();
    for slot in &mut read {
        let index = next?;
        next = index.next();
        flash.cache_side.modify_spi_mem_mmu_item_index(|w| {
            w.set_spi_mmu_item_index(index.to_u32());
        });
        *slot = flash.cache_side.read_mmu_item_content().record_word();
    }
    Some(read)
}
