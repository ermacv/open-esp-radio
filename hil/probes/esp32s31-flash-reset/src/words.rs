//! The words the probe keeps, each whole as the hardware has it
//! (`record-words` in the register model's policy, tasks/711 Q-C3), the
//! reset's pulse and the flash driver's take.

use oer_chips_esp32s31_drivers_flash::Flash;
use oer_chips_esp32s31_hal::system::boot::CPLL_HZ;
use oer_chips_esp32s31_hal::system::root::FlashParts;
use oer_chips_esp32s31_ip_hp_sys_clkrst_block::{BootClocks, Reset};
use oer_chips_esp32s31_ip_spi_mem_c_block::FlashController;
use oer_chips_esp32s31_ip_spi1_mem_c_block::FlashCommandPort;
use oer_chips_family_boot::Access;
use oer_chips_family_boot::cache::{FetchSuspendRegisters, SuspendWaits};
use oer_chips_family_boot::flash::{self, FlashStart, StartOwners, TakeWaits};
use oer_chips_family_boot::wait::{BootBudget, BootDeadline, BootWait};
use oer_hil_services_flash_reset::{
    Controller, Ctrl1, Ctrl2, Found, MMU_CHUNK, RECORD_CHUNK, ResetLine, ResetState, Resets, Start,
    TimingCali, Words,
};
use oer_portable_bounded::Index;
use oer_portable_time::{Duration, Instant};

/// A reset as the service carries it.
#[inline(always)]
fn line(line: oer_chips_esp32s31_ip_hp_sys_clkrst_block::ResetLine) -> ResetLine {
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
#[oer_portable_hot::hot(1)]
pub fn pulse(flash: &FlashParts, clocks: &mut BootClocks) -> (Words, u32) {
    oer_portable_riscv::interrupt_free(|| {
        let start = oer_portable_riscv::cycle32();
        clocks.reset_flash_controller(Reset::Asserted);
        clocks.reset_flash_controller(Reset::Released);
        let words = read(flash, clocks);
        (words, oer_portable_riscv::cycle32().wrapping_sub(start))
    })
}

/// The fetch the take suspends, in this image: nothing fetches from the
/// flash. The runtime's code lies in PSRAM and the take's in SRAM, the
/// hart's interrupts are masked for the stretch, and the reset run showed
/// the flash controller's reset leaves the PSRAM's reads as they were
/// (research/711-spi0-reset-run §10: the image answered after it). So the
/// suspension has nothing to stop: its words are not written, every engine
/// reads idle, and a freeze is done as soon as it is asked.
struct NoFlashFetch {
    freeze: Freeze,
}

/// What the take's suspension last asked of the cache's freeze.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Freeze {
    Thawed,
    Frozen,
}

impl FetchSuspendRegisters for NoFlashFetch {
    #[inline(always)]
    fn shut_fetch(&mut self, _: Access<'_>, _: bool) {}

    #[inline(always)]
    fn autoload_enabled(&self, _: Access<'_>) -> bool {
        false
    }

    #[inline(always)]
    fn set_autoload(&mut self, _: Access<'_>, _: bool) {}

    #[inline(always)]
    fn autoload_done(&self, _: Access<'_>) -> bool {
        true
    }

    #[inline(always)]
    fn preload_done(&self, _: Access<'_>) -> bool {
        true
    }

    #[inline(always)]
    fn sync_done(&self, _: Access<'_>) -> bool {
        true
    }

    #[inline(always)]
    fn lock_done(&self, _: Access<'_>) -> bool {
        true
    }

    #[inline(always)]
    fn select_freeze_mode_zero(&mut self, _: Access<'_>) {}

    #[inline(always)]
    fn set_freeze(&mut self, _: Access<'_>, frozen: bool) {
        self.freeze = if frozen {
            Freeze::Frozen
        } else {
            Freeze::Thawed
        };
    }

    #[inline(always)]
    fn freeze_done(&self, _: Access<'_>) -> bool {
        self.freeze == Freeze::Frozen
    }
}

/// The time of the take's waits: this hart's cycles since the count
/// `begun`, at the CPU PLL's rate the bootstrap leaves. The counter wraps
/// after 13 s, far past [`BUDGET`]. The controllers' wait before their
/// reset is a wait for the hardware and ends by it.
pub struct Cycles {
    begun: u32,
}

impl Cycles {
    /// The time from the count `begun`.
    pub const fn since(begun: u32) -> Self {
        Self { begun }
    }
}

/// The CPU's cycles in a microsecond.
pub const CYCLES_A_MICROSECOND: u32 = CPLL_HZ / 1_000_000;

impl oer_portable_clock::Clock for Cycles {
    #[inline(always)]
    fn now(&self) -> Instant {
        let passed = oer_portable_riscv::cycle32().wrapping_sub(self.begun);
        Instant::from_micros(u64::from(passed / CYCLES_A_MICROSECOND))
    }
}

/// The bound of each wait of the suspension, none of which waits.
const WAIT: Duration = Duration::from_micros(1);

/// A wait of the suspension, by its name, made as the build runs.
macro_rules! wait {
    ($name:literal) => {
        const {
            match BootWait::new($name, WAIT) {
                Ok(wait) => wait,
                Err(_) => panic!("a wait's bound is not zero"),
            }
        }
    };
}

/// The take's waits: the stand-in's suspension, and the bootstrap's own
/// wait for the controllers at rest.
const WAITS: TakeWaits = TakeWaits {
    suspend: SuspendWaits {
        autoload: wait!("autoload"),
        preload: wait!("preload"),
        sync: wait!("sync"),
        lock: wait!("lock"),
        freeze: wait!("freeze"),
        thaw: wait!("thaw"),
    },
    idle: oer_chips_esp32s31_drivers_flash::IDLE_WAIT,
};

/// The two takes' budget: above their waits' bounds, below a watchdog
/// nothing here arms anew.
const BUDGET: BootBudget = const {
    match BootBudget::below(Duration::from_millis(5), Duration::from_secs(1)) {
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

/// One take of the flash driver (`oer_chips_family_boot::flash::take`, the
/// one the bootstrap runs before the tuning): `None` if a wait of it
/// failed. A function of its own in SRAM, so that the driver's reset and
/// set-ups, inlined into it, run from there as the pulse does.
#[oer_portable_hot::hot(1)]
fn once(
    driver: &mut Flash,
    clocks: &mut BootClocks,
    fetch: &mut NoFlashFetch,
    deadline: &BootDeadline<'_, Cycles>,
) -> Option<Start> {
    flash::take(
        StartOwners {
            flash: driver,
            keeper: clocks,
            cache: fetch,
        },
        WAITS,
        deadline,
    )
    .ok()
    .map(start)
}

/// The flash driver's take and then the same take once more, with this
/// hart's interrupts masked from before the first to after the second.
/// The driver is made of the controllers' parts and keeps them: nothing
/// gives a block's part back. `None` is a take whose wait failed.
///
/// After the probe's pulse the first take finds the controllers' words at
/// their reset values and resets them itself before both set-ups; the
/// second shows what the first left.
#[oer_portable_hot::hot(1)]
pub fn take(parts: FlashParts, clocks: &mut BootClocks) -> Option<(Start, Start, u32)> {
    let mut driver = Flash::new(
        FlashController::new(parts.cache_side),
        FlashCommandPort::new(parts.command_port),
    );
    let mut fetch = NoFlashFetch {
        freeze: Freeze::Thawed,
    };
    oer_portable_riscv::interrupt_free(|| {
        let begun = oer_portable_riscv::cycle32();
        let clock = Cycles::since(begun);
        let deadline = BootDeadline::start(&clock, BUDGET);
        let first = once(&mut driver, clocks, &mut fetch, &deadline)?;
        let second = once(&mut driver, clocks, &mut fetch, &deadline)?;
        Some((
            first,
            second,
            oer_portable_riscv::cycle32().wrapping_sub(begun),
        ))
    })
}

/// [`MMU_CHUNK`] entries of the flash MMU from `first`, each read through
/// `MMU_ITEM_INDEX` and `MMU_ITEM_CONTENT`; `None` past the window.
pub fn mmu(flash: &mut FlashParts, first: u16, entries: u16) -> Option<[u32; MMU_CHUNK]> {
    let chunk = u16::try_from(MMU_CHUNK).ok()?;
    let end = first.checked_add(chunk)?;
    if end > entries {
        return None;
    }
    let mut read = [0; MMU_CHUNK];
    for (slot, index) in read.iter_mut().zip(first..end) {
        flash.cache_side.modify_spi_mem_mmu_item_index(|w| {
            w.set_spi_mmu_item_index(u32::from(index));
        });
        *slot = flash.cache_side.read_mmu_item_content().record_word();
    }
    Some(read)
}
