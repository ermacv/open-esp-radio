//! The bring-up's steps, its constants and the MMU's table: built for
//! the chip, where [`bring_up`] runs them, and for the tests, which run
//! [`start`] over the register journal.

use core::num::NonZero;

use oer_ip_ap_memory_octal_psram_block::{
    CHIP_SELECT, Placed, density, density_bytes, mapped, read_pair,
    registers::{mr0, mr2, mr4, mr8},
    speeds::{self, Speed},
    write_pair,
};
use oer_ip_espressif_cache_block::{Discarded, Line, SyncEngine};
use oer_ip_espressif_i2c_ana_mst_block::{Master, write_field};
use oer_ip_espressif_spi_mem_s_block::{self as controller, EntryIndex, PsramMmu};
use oer_ip_espressif_spi1_mem_s_block::{self as memspi3, Ended, PsramCommandPort};
use oer_portable_bus_contracts_command_port::{
    CommandPort, INPUT_WORDS, Input, MappedAccess, MappedCommand, MappedWrite, OUTPUT_WORDS,
    OctalDdr, Transaction,
};
use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_values_address_space::{Address, Offset};
use oer_portable_values_bounded::{Index, bits::U32};
use oer_soc_espressif_esp32s31_ip_hp_alive_sys_block::PllGates;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    BootClocks, Divider, ReferenceDividers, Reset,
};
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::MemoryPllDivider;
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, BootPower, CurrentLimit, Plls};
use oer_soc_espressif_esp32s31_knowledge::{devices::PSRAM_CHIP_SELECT, memory};
use oer_soc_espressif_family_boot::{
    mmu::{self, MappedRange, MmuRegisters, MmuWindow, Psram},
    wait::{Boot, BootDeadline, BootWait, WaitFailure},
};

use oer_soc_espressif_esp32s31_ip_iomux_mspi_pin_block::{PsramPads, ReadPoint};

use crate::{
    MEMORY_PLL, MemoryPllAnalog, NotMapped, PSRAM_CLOCK, PsramDevices, PsramProfile,
    PsramStartFailure, PsramWaits, Size, WINDOW_BASE,
    read_point::{BLOCK_BYTES, ReadPointTaken, ReadSearch, data, longest},
    rest::Mapped,
};

/// The divisor from the memory PLL to the PSRAM's clock: the PLL's rate a
/// whole multiple of the PSRAM's, or the build refuses.
const DIVISOR: u32 = const {
    let (pll, psram) = (MEMORY_PLL.get(), PSRAM_CLOCK.get());
    match (pll.checked_rem(psram), pll.checked_div(psram)) {
        (Some(0), Some(divisor)) => divisor,
        _ => panic!("the PSRAM's clock divides the memory PLL's"),
    }
};

/// The controller's bus clock from [`DIVISOR`].
pub(crate) const CONTROLLER_CLOCK: controller::ClockDivider = const {
    match controller::ClockDivider::new(DIVISOR) {
        Some(divider) => divider,
        None => panic!("the controller's clock word holds the divisor"),
    }
};

/// The command port's bus clock from [`DIVISOR`].
pub(crate) const PORT_CLOCK: memspi3::ClockDivider = const {
    match memspi3::ClockDivider::new(DIVISOR) {
        Some(divider) => divider,
        None => panic!("the port's clock word holds the divisor"),
    }
};

/// The die's row for the driver's clock: its mode registers' latency
/// codes and the dummy cycles that agree with them, of the mode register
/// read and of the cache's mapped read and write. The row is the die's
/// facts' (`ip/ap-memory/octal-psram/facts/type.toml`, `[[speeds]]`); the
/// driver chooses it by its clock.
pub(crate) const SPEED: Speed = const {
    if PSRAM_CLOCK.get() != 250_000_000 {
        panic!("the die's row is the 250-MHz clock's");
    }
    speeds::MHZ_250
};

/// The cache's access to the die at the driver's clock.
const ACCESS: MappedAccess<OctalDdr> = mapped::access(SPEED.sync_read, SPEED.sync_write);

/// MR0's drive strength: code 0.
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/psram/oct_hex.rs:189-253` (MR0's
/// drive strength, read latency and latency type cleared, then the read
/// latency and the fixed type set); ESP-IDF 4d80c1b2
/// `components/esp_psram/device/esp_psram_impl_ap_oct.c:70-131` (the
/// fields).
const DRIVE_STRENGTH: Placed = const {
    match mr0::DRIVE_STRENGTH.place(0) {
        Some(value) => value,
        None => panic!("0 fits the drive strength"),
    }
};

/// MR0's latency type: fixed (same source as [`DRIVE_STRENGTH`]).
const FIXED_LATENCY: Placed = mr0::LATENCY_TYPE.place(mr0::LatencyType::Fixed.code());

/// MR8's burst length: code 3.
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/psram/oct_hex.rs:189-253` (MR8's
/// burst length, burst type, row-boundary crossing and x16 cleared, then
/// the burst length 3 and the row-boundary crossing set); ESP-IDF 4d80c1b2
/// `components/esp_psram/device/esp_psram_impl_ap_oct.c:70-131` (the
/// fields).
const BURST_LENGTH: Placed = const {
    match mr8::BURST_LENGTH.place(0b11) {
        Some(value) => value,
        None => panic!("3 fits the burst length"),
    }
};

/// MR8's burst type: code 0 (same source as [`BURST_LENGTH`]).
const BURST_TYPE: Placed = const {
    match mr8::BURST_TYPE.place(0) {
        Some(value) => value,
        None => panic!("0 fits the burst type"),
    }
};

/// MR8's row-boundary crossing: on (same source as [`BURST_LENGTH`]).
const ROW_BOUNDARY_CROSSING: Placed = const {
    match mr8::ROW_BOUNDARY_CROSSING.place(1) {
        Some(value) => value,
        None => panic!("1 fits the row-boundary crossing"),
    }
};

/// MR8's width: x8 (same source as [`BURST_LENGTH`]).
const X8: Placed = mr8::X16.place(mr8::X16::X8.code());

/// The code of the memory PLL's feedback divider while its analog values change.
///
/// SOURCE: ESP-IDF b30ad8ba
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:541`.
const FEEDBACK_AT_SET_UP: U32<5> = U32::constant::<9>();

/// The code of the memory PLL's feedback divider for [`MEMORY_PLL`]: the crystal's
/// 40 MHz times the code and one, halved by the reference divider's reset.
///
/// SOURCE: ESP-IDF b30ad8ba
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:547-549`.
const FEEDBACK: U32<5> = const {
    const CRYSTAL: u32 =
        oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::clock_sources::XTAL.get();
    const REFERENCE: u32 = 2;
    const TIMES: u32 = match MEMORY_PLL.get().checked_mul(REFERENCE) {
        Some(scaled) => match (scaled.checked_rem(CRYSTAL), scaled.checked_div(CRYSTAL)) {
            (Some(0), Some(times)) => times,
            _ => panic!("the memory PLL's rate is a multiple of the crystal's half"),
        },
        None => panic!("the scaled rate fits a word"),
    };
    match TIMES.checked_sub(1) {
        Some(code) => match U32::new(code) {
            Ok(code) => code,
            Err(_) => panic!("the divider's field holds the code"),
        },
        None => panic!("a rate is nonzero"),
    }
};

/// The memory PLL's 25-MHz and 50-MHz reference dividers (codes 19 and 9:
/// divisors 20 and 10).
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/soc/esp32s31/clocks.rs:283-351`.
const REFERENCE_DIVIDERS: ReferenceDividers = ReferenceDividers {
    reference_25m: Divider::by::<20>(),
    reference_50m: Divider::by::<10>(),
};

/// The PSRAM MMU's window: the chip facts' rendered base
/// ([`WINDOW_BASE`]) and page, the unit's entries and page field.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/soc/esp32s31/include/soc/ext_mem_defs.h:19,76,85,94`
/// (`SOC_MMU_PAGE_SIZE`, `SOC_MMU_PSRAM_VALID_VAL_MASK` 0x3ff,
/// `SOC_MMU_ENTRY_NUM`, `SOC_MMU_PSRAM_VADDR_BASE`).
pub(crate) const WINDOW: MmuWindow<{ controller::ENTRIES }, { controller::PAGE_BITS }> = const {
    match MmuWindow::new(WINDOW_BASE, Offset::new(memory::MMU_PAGE_BYTES)) {
        Some(window) => window,
        None => panic!("the PSRAM MMU's pages fill its window"),
    }
};

/// The PSRAM MMU's table, lent to the family's mapping.
pub(crate) struct Mmu<'a, P: Placement>(pub(crate) &'a mut PsramMmu<P>);

impl<P: Placement> MmuRegisters<{ controller::ENTRIES }, { controller::PAGE_BITS }> for Mmu<'_, P> {
    type Memory = Psram;
    const WINDOW: MmuWindow<{ controller::ENTRIES }, { controller::PAGE_BITS }> = WINDOW;

    fn read_entry(&mut self, index: EntryIndex) -> mmu::Entry<{ controller::PAGE_BITS }> {
        match self.0.read_entry(index) {
            controller::Entry::Free => mmu::Entry::Free,
            controller::Entry::Page(page) => mmu::Entry::Page(page),
            controller::Entry::Foreign => mmu::Entry::Foreign,
        }
    }

    fn write_entry(&mut self, index: EntryIndex, page: controller::Page) {
        self.0.write_entry(index, page);
    }
}

/// Bring the board's octal PSRAM up cold, map it into its window from its
/// first page: [`Mapped`] has its bytes and `mmu`, which ends as the bytes are lent for good. It
/// takes the chip's own devices alone, never one placed elsewhere: the loan
/// rests on what they did.
///
/// # Errors
///
/// A step before the loan failed: the MMU's owner, kept, with the failure
/// ([`NotMapped`]). A failure of the mapping itself keeps the owner too; no
/// byte is lent.
#[cfg(target_arch = "riscv32")]
pub fn bring_up<K: Clock<Boot> + ?Sized>(
    devices: PsramDevices<'_>,
    mmu: PsramMmu<oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::PsramControllerPlaced>,
    cache: SyncEngine<'_, oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::CachesPlaced>,
    profile: PsramProfile,
    waits: PsramWaits,
    deadline: &BootDeadline<'_, K>,
) -> Result<Mapped, NotMapped> {
    start(devices, mmu, cache, profile, waits, deadline, |range| {
        #[expect(
            unsafe_code,
            reason = "the PSRAM's driver lends the bytes it mapped, once"
        )]
        // SAFETY: the devices are the chip's own by their types (their blocks
        // at their fixed places), so `start` brought the PSRAM up, read MR2
        // and checked that its density is the profile's size before it
        // mapped `range`: `range.len` bytes from the PSRAM's first page into
        // the MMU's window at `range.virtual_start`, every entry read back.
        // The window's base is a page's, so a line's, and the count is rounded
        // down to whole lines. `start` calls this once and holds the PSRAM
        // MMU's one owner (the PAC's single claim issues its words once, and
        // this function takes the concrete fixed-place type by value): it
        // maps nothing after this call, and the owner goes into `Mapped` with the
        // memory, whose fields are this crate's. Out of it comes the memory for
        // good, and the owner ends (`lend`), or the owner, and the memory ends
        // (`take_down`); where `start` fails the memory is gone before the owner
        // comes back. So of two calls the first's memory is gone. No reference into the window was made before this one.
        // Every `Line` bit pattern is valid. The data cache may still answer
        // for the window with lines from before the mapping: `start` gives
        // the memory to the cache's engine, and nobody reads it before its
        // lines are dropped. The mapping lives through the hand-over.
        unsafe {
            core::slice::from_raw_parts_mut(
                range.virtual_start.get() as *mut Line,
                whole_lines(range),
            )
        }
    })
}

/// The whole lines of the bytes `range` shows.
pub(crate) fn whole_lines(range: MappedRange) -> usize {
    const LINE: NonZero<usize> = match NonZero::new(size_of::<Line>()) {
        Some(bytes) => bytes,
        None => panic!("a line has bytes"),
    };
    range.len.get() as usize / LINE
}

/// What [`start`] ends with: the PSRAM's memory and the point it is read at, or the failure with the
/// MMU's owner given back.
pub(crate) type Started<P> = Result<Mapped<P>, NotMapped<PsramMmu<P>>>;

/// Steps 1 to 8: the PSRAM up and mapped, its memory made by `lend` from what
/// the window shows and its lines dropped from the data cache, the MMU's
/// owner beside it.
pub(crate) fn start<A, B, C, D, E, F, G, N, Q, S, K, P>(
    devices: PsramDevices<'_, A, B, C, D, E, F, G, N, Q>,
    mmu: PsramMmu<P>,
    cache: SyncEngine<'_, S>,
    profile: PsramProfile,
    waits: PsramWaits,
    deadline: &BootDeadline<'_, K>,
    lend: impl FnOnce(MappedRange) -> &'static mut [Line],
) -> Started<P>
where
    A: Placement,
    B: Placement,
    C: Placement,
    D: Placement,
    E: Placement,
    F: Placement,
    G: Placement,
    N: Placement,
    Q: Placement,
    S: Placement,
    K: Clock<Boot> + ?Sized,
    P: Placement,
{
    let mut mmu = mmu;
    let memory = initialize(devices, profile, waits, deadline).and_then(|taken| {
        let range = mmu::map(
            &mut Mmu(&mut mmu),
            WINDOW.virtual_base(),
            Address::new(0),
            Offset::new(profile.size().to_u32()),
        )
        .map_err(PsramStartFailure::Mapping)?;
        let memory = drop_lines(cache, lend(range), waits.cache_sync, deadline)?;
        Ok((memory, taken))
    });
    match memory {
        // The MMU's one owner goes with the loan: nothing maps the window again while
        // the slice lives.
        Ok((memory, taken)) => Ok(Mapped { memory, mmu, taken }),
        Err(failure) => Err(NotMapped { mmu, failure }),
    }
}

/// The end of step 7: the lines of `memory` dropped from the data cache, which
/// served the window before the mapping.
///
/// A wait that runs out ends the start, and the memory with the engine's state: the engine may
/// still drop its lines. The reset gives it to the next start.
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/psram/esp32s31.rs:136-187` (the
/// mapping after the density, then the cache's invalidation).
pub(crate) fn drop_lines<S, K>(
    cache: SyncEngine<'_, S>,
    memory: &'static mut [Line],
    wait: BootWait,
    deadline: &BootDeadline<'_, K>,
) -> Result<&'static mut [Line], PsramStartFailure>
where
    S: Placement,
    K: Clock<Boot> + ?Sized,
{
    let memory = Discarded::new(memory)
        .map_err(|not_discarded| PsramStartFailure::NotDropped(not_discarded.refused))?;
    let idle = deadline.carry(wait, cache, |engine| engine.idle())?;
    let running = deadline.carry(wait, idle.over(memory), |ready| ready.start())?;
    let memory = deadline.carry(wait, running, |running| running.ended())?;
    Ok(memory.into_memory())
}

/// The size of a die of `density`: every density the model names fits the window.
const fn size_of_die(density: mr2::Density) -> Size {
    macro_rules! size {
        ($density:ident) => {
            const {
                match Size::new(density_bytes(mr2::Density::$density).get() as usize) {
                    Ok(size) => size,
                    Err(_) => panic!("a die's bytes fit the window"),
                }
            }
        };
    }
    match density {
        mr2::Density::Mib4 => size!(Mib4),
        mr2::Density::Mib8 => size!(Mib8),
        mr2::Density::Mib16 => size!(Mib16),
        mr2::Density::Mib32 => size!(Mib32),
        mr2::Density::Mib64 => size!(Mib64),
    }
}

/// Steps 1 to 6, and the cache's access to the die.
fn initialize<A, B, C, D, E, F, G, N, Q, K>(
    devices: PsramDevices<'_, A, B, C, D, E, F, G, N, Q>,
    profile: PsramProfile,
    waits: PsramWaits,
    deadline: &BootDeadline<'_, K>,
) -> Result<ReadPointTaken, PsramStartFailure>
where
    A: Placement,
    B: Placement,
    C: Placement,
    D: Placement,
    E: Placement,
    F: Placement,
    G: Placement,
    N: Placement,
    Q: Placement,
    K: Clock<Boot> + ?Sized,
{
    let PsramDevices {
        clocks,
        clock,
        power,
        gates,
        divider,
        active,
        analog,
        controller,
        port,
        pads,
    } = devices;

    clock.open_bus();
    clock.reset_controller(Reset::Asserted);
    clock.reset_controller(Reset::Released);
    clock.select_memory_pll();

    power.limit_psram_supply_current(CurrentLimit::Limited);
    power.set_psram_supply_level(profile.supply());
    power.suppress_psram_supply_ripple();
    power.power_psram_supply();
    power.limit_psram_supply_current(CurrentLimit::Unlimited);
    deadline.hold(waits.supply_settle)?;

    memory_pll_on(
        MemoryPll {
            clocks,
            power,
            gates,
            divider,
            active,
            analog,
        },
        profile.memory_pll_analog(),
        waits,
        deadline,
    )?;
    clock.open_function();

    controller.set_clock(CONTROLLER_CLOCK);
    port.set_clock(PORT_CLOCK);
    controller.enable_dll();
    pads.configure();
    let wait = waits.transaction;
    let port = &mut Port { port, deadline };
    controller.set_chip_select_timing(CHIP_SELECT);
    // An earlier start may have left another: the mode registers are read here, as the
    // vendor reads them.
    change_point(port, pads, ReadPoint::UNDELAYED, wait)?;

    let [mr0, mr1] = read_pair(port, mr0::ADDRESS, SPEED.mode_register_read, wait)?;
    let mr0 = [DRIVE_STRENGTH, SPEED.mr0_read_latency, FIXED_LATENCY]
        .into_iter()
        .fold(mr0, |byte, value| value.apply(byte));
    write_pair(port, mr0::ADDRESS, [mr0, mr1], wait)?;
    let [mr4, mr5] = read_pair(port, mr4::ADDRESS, SPEED.mode_register_read, wait)?;
    write_pair(
        port,
        mr4::ADDRESS,
        [SPEED.mr4_write_latency.apply(mr4), mr5],
        wait,
    )?;
    let [mr8, mr9] = read_pair(port, mr8::ADDRESS, SPEED.mode_register_read, wait)?;
    let mr8 = [BURST_LENGTH, BURST_TYPE, ROW_BOUNDARY_CROSSING, X8]
        .into_iter()
        .fold(mr8, |byte, value| value.apply(byte));
    write_pair(port, mr8::ADDRESS, [mr8, mr9], wait)?;

    let [mr2, _] = read_pair(port, mr2::ADDRESS, SPEED.mode_register_read, wait)?;
    let code = mr2::DENSITY.extract(mr2);
    let found = density(code).ok_or(PsramStartFailure::UnsupportedDensity(code))?;
    let found = size_of_die(found);
    if found != profile.size() {
        return Err(PsramStartFailure::DensityMismatch { found });
    }

    let taken = search(port, pads, profile.search(), wait)?;
    controller.configure_cache_access(&ACCESS);
    Ok(taken)
}

/// The devices of the memory PLL.
pub(crate) struct MemoryPll<
    'a,
    'b,
    A: Placement,
    B: Placement,
    C: Placement,
    D: Placement,
    N: Placement,
    Q: Placement,
> {
    pub(crate) clocks: &'a mut BootClocks<A>,
    pub(crate) power: &'a mut BootPower<B>,
    pub(crate) gates: &'a mut PllGates<C>,
    pub(crate) divider: &'a mut MemoryPllDivider<Q>,
    pub(crate) active: &'a mut ActivePower<Plls, D>,
    pub(crate) analog: Master<'b, N>,
}

/// Step 3: the memory PLL on, at its rate. Its supply has settled.
pub(crate) fn memory_pll_on<A, B, C, D, N, Q, K>(
    pll: MemoryPll<'_, '_, A, B, C, D, N, Q>,
    values: MemoryPllAnalog,
    waits: PsramWaits,
    deadline: &BootDeadline<'_, K>,
) -> Result<(), PsramStartFailure>
where
    A: Placement,
    B: Placement,
    C: Placement,
    D: Placement,
    N: Placement,
    Q: Placement,
    K: Clock<Boot> + ?Sized,
{
    let MemoryPll {
        clocks,
        power,
        gates,
        divider,
        active,
        mut analog,
    } = pll;
    clocks.set_memory_pll_references(REFERENCE_DIVIDERS);
    // The calibration let run before the PLL has its power: the stop below outlives a
    // reset of the harts alone, and would hold the next start's first calibration.
    clocks.start_memory_pll_calibration();
    power.tie_memory_pll();
    gates.open_mpll_500m();
    active.keep_memory_pll();
    // The first calibration, which the PLL makes by itself as it gets its power. That it
    // does not end stops nothing: the values that follow are the vendor's cure for a PLL
    // that does not calibrate from the cold, and whether it did is asked after them.
    match deadline.poll(waits.memory_pll_calibration, || {
        clocks.memory_pll_calibrated().then_some(())
    }) {
        Ok(()) | Err(WaitFailure::TimedOut(_)) => {}
        Err(past) => return Err(past.into()),
    }
    let mut set = |value| {
        write_field(
            analog.renew(),
            value,
            deadline.bounded(waits.memory_pll_transaction),
        )
        .map_err(PsramStartFailure::Analog)
    };
    set(values.capacitor)?;
    set(values.enable)?;
    divider.set_feedback(FEEDBACK_AT_SET_UP);
    set(values.reference)?;
    set(values.disable)?;
    clocks.start_memory_pll_calibration();
    divider.set_feedback(FEEDBACK);
    // Once it stands, "calibrated" stands through all that is written here, so whether the
    // PLL calibrates again it does not say (HW_S31_MPLL_START_20261224).
    deadline.poll(waits.memory_pll_calibration, || {
        clocks.memory_pll_calibrated().then_some(())
    })?;
    clocks.stop_memory_pll_calibration();
    // The divider went from 24 to 9 and back, and no word says when the PLL is at its rate
    // again.
    deadline.hold(waits.memory_pll_rate)?;
    Ok(())
}

/// The mapped write of [`ACCESS`].
const WRITE: MappedCommand = match ACCESS.write {
    MappedWrite::Command(command) => command,
    MappedWrite::None => panic!("the die takes writes"),
};

/// The words of one transaction of the search.
const HALF_WORDS: u32 = 16;

/// Its octets.
const HALF_BYTES: u32 = HALF_WORDS * 4;

/// The transactions of a block.
const HALVES: u32 = BLOCK_BYTES / HALF_BYTES;

const _: () = {
    if INPUT_WORDS != HALF_WORDS as usize
        || OUTPUT_WORDS != HALF_WORDS as usize
        || HALVES * HALF_BYTES != BLOCK_BYTES
    {
        panic!("a block is whole transactions, sent and read alike");
    }
};

/// The words of the search's data in its transaction `number`.
fn half(number: u32) -> [u32; OUTPUT_WORDS] {
    let first = number.wrapping_mul(HALF_WORDS);
    Index::<OUTPUT_WORDS>::array().map(|index| data(first.wrapping_add(index.to_u32())))
}

/// Read at `point` from here on: the pads changed, and one read of the die behind it for
/// nothing. Nothing else changes them ([`PsramPads::read_at`]).
///
/// The first read behind a change of the strobe's delay may be wrong, whoever makes it, the
/// cache among them, and the one after it is not; a wait in place of the read does not help.
/// So a point is judged by reads behind that one, and the program's first access of the
/// memory is none of them.
///
/// The vendor's walk has no such read, and behind its last change he reads nothing before the
/// program does.
///
/// SOURCE: HW_S31_PSRAM_READ_BEHIND_A_CHANGE_20261227; ESP-IDF b30ad8ba
/// `components/esp_mspi/mspi_timing_tuning/mspi_timing_tuning.c:401-472` and
/// `components/esp_psram/device/esp_psram_impl_ap_oct.c:477-483`.
///
/// # Errors
///
/// The read did not end: the pads stand at `point`.
fn change_point<F: Placement, G: Placement, K: Clock<Boot> + ?Sized>(
    port: &mut Port<'_, '_, '_, F, K>,
    pads: &mut PsramPads<G>,
    point: ReadPoint,
    wait: BootWait,
) -> Result<(), WaitFailure> {
    pads.read_at(point);
    port.transact(&ACCESS.read_block(0), wait).map(drop)
}

/// The read point: the search's blocks written at the point without a delay, read
/// back at each point until the first that is wrong, and the middle of the longest
/// run taken. The pads are left at it, or without a delay where the window is
/// refused. The blocks lie from the die's first octet on, in the page that no program
/// is given (`[staged] bootstrap-psram-bytes`).
///
/// The write is made at the clock of the reads. The vendor makes his at 20 MHz: a
/// program writes at this clock from its first page on, so a test that wrote slower
/// would ask less than the program does; and a write does not take the point, on
/// three boards.
///
/// SOURCE: ESP_IDF_B30AD8BA_S31_PSRAM_READ_POINT; HW_S31_PSRAM_READ_WINDOW_20261225.
fn search<F, G, K>(
    port: &mut Port<'_, '_, '_, F, K>,
    pads: &mut PsramPads<G>,
    search: ReadSearch,
    wait: BootWait,
) -> Result<ReadPointTaken, PsramStartFailure>
where
    F: Placement,
    G: Placement,
    K: Clock<Boot> + ?Sized,
{
    let halves = search.blocks().saturating_mul(HALVES);
    let address = |number: u32| number.wrapping_mul(HALF_BYTES);
    for number in 0..halves {
        port.transact(
            &ACCESS.write_block(WRITE, address(number), half(number)),
            wait,
        )?;
    }
    let found = longest(|point| {
        change_point(port, pads, point, wait)?;
        for number in 0..halves {
            let read = port.transact(&ACCESS.read_block(address(number)), wait)?;
            let right = Index::<INPUT_WORDS>::every()
                .zip(half(number))
                .all(|(index, word)| read.word(index) == word);
            if !right {
                return Ok(false);
            }
        }
        Ok::<_, WaitFailure>(true)
    })?;
    match found {
        Some(window) if window.width() >= search.least() => {
            let point = window.middle();
            change_point(port, pads, point, wait)?;
            Ok(ReadPointTaken { window, point })
        }
        found => {
            change_point(port, pads, ReadPoint::UNDELAYED, wait)?;
            Err(PsramStartFailure::ReadWindow { found })
        }
    }
}

/// The command port and the boot's deadline, as the die's operations take
/// a port: each transaction's polls (the port idle, its end) run under
/// one named wait, each from its own start.
pub(crate) struct Port<'p, 'd, 'c, F: Placement, K: Clock<Boot> + ?Sized> {
    pub(crate) port: &'p mut PsramCommandPort<F>,
    pub(crate) deadline: &'d BootDeadline<'c, K>,
}

/// The port after its transaction ended, as the die reads its input.
pub(crate) struct Read<'p, F: Placement>(Ended<'p, F>);

impl<F: Placement> Input for Read<'_, F> {
    fn word(&self, index: Index<INPUT_WORDS>) -> u32 {
        self.0.word(index)
    }
}

impl<F: Placement, K: Clock<Boot> + ?Sized> CommandPort for Port<'_, '_, '_, F, K> {
    type Mode = OctalDdr;
    type Wait = BootWait;
    type Exhausted = WaitFailure;
    type Ended<'a>
        = Read<'a, F>
    where
        Self: 'a;

    fn transact(
        &mut self,
        transaction: &Transaction<OctalDdr>,
        wait: BootWait,
    ) -> Result<Read<'_, F>, WaitFailure> {
        // Each poll runs under `wait` from its own start, and counts the
        // hardware's time alone: what ran before ends within the longest
        // transaction, and so does this one after its start bit. The
        // set-up between them is the CPU's time, of no wait.
        let mut idle = self
            .deadline
            .carry(wait, &mut *self.port, |port| port.idle())?;
        // The die's chip select is where the part wires it (the facts'
        // `attach`): the adapter, which joins the die to the port, gives it.
        idle.configure(transaction, PSRAM_CHIP_SELECT);
        // The start's first attempt writes the start bit; another command's
        // bit refuses it, and is waited out as the port's idle is.
        let running = self.deadline.carry(wait, idle, |idle| idle.start())?;
        self.deadline
            .carry(wait, running, |running| running.end())
            .map(Read)
    }
}
