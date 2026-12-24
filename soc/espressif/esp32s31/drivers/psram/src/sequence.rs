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
use oer_portable_bus_contracts_command_port::{
    CommandPort, INPUT_WORDS, Input, MappedAccess, OctalDdr, Transaction,
};
use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_values_bounded::{Index, bits::U32};
use oer_soc_espressif_esp32s31_ip_cache_block::{Discarded, Line, SyncEngine};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    ReferenceDivider, ReferenceDividers, Reset,
};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::write_field;
use oer_soc_espressif_esp32s31_ip_memspi2_block::{self as memspi2, EntryIndex, PsramMmu};
use oer_soc_espressif_esp32s31_ip_memspi3_block::{self as memspi3, Ended, PsramCommandPort};
use oer_soc_espressif_esp32s31_ip_pmu_block::{CurrentLimit, PsramSupplyLevel};
use oer_soc_espressif_esp32s31_knowledge::devices::PSRAM_CHIP_SELECT;
use oer_soc_espressif_family_boot::{
    mmu::{self, MappedRange, MmuRegisters, MmuWindow},
    wait::{Boot, BootDeadline, BootWait, WaitFailure},
};

use crate::{
    MEMORY_PLL, NotMapped, PSRAM_CLOCK, PsramDevices, PsramProfile, PsramStartFailure, PsramWaits,
    Size,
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
pub(crate) const CONTROLLER_CLOCK: memspi2::ClockDivider = const {
    match memspi2::ClockDivider::new(DIVISOR) {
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
const SPEED: Speed = const {
    if PSRAM_CLOCK.get() != 250_000_000 {
        panic!("the die's row is the 250-MHz clock's");
    }
    speeds::MHZ_250
};

/// The cache's access to the die at the driver's clock.
const ACCESS: MappedAccess<OctalDdr> = mapped::access(SPEED.sync_read, SPEED.sync_write);

/// The PSRAM PHY supply's level, in millivolts: read by [`SUPPLY`] alone.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hw_support/port/esp32s31/Kconfig.ldo:21-33`
/// (`ESP_LDO_VOLTAGE_PSRAM_DOMAIN`, default 1800 mV).
const SUPPLY_MV: u32 = 1800;

/// The external LDO's reference and multiplier codes nearest
/// [`SUPPLY_MV`]: `vout = vref × (4 + mul) / 4 × 50` mV, `vref` in twentieths
/// of a volt: 10 + dref below 9, else 20 + 2 × (dref − 9); the first closest
/// pair in order.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_pmu/esp32s31/include/hal/ldo_ll.h:61-94`
/// (`ldo_ll_voltage_to_dref_mul`, before it asks the eFuse).
pub(crate) const SUPPLY: PsramSupplyLevel = const {
    let mut best = u32::MAX;
    let mut level = (Index::<16>::constant::<0>(), Index::<8>::constant::<0>());
    // Each loop runs while its counter is a code of its field: the bound is
    // the loop's own condition.
    let mut code: u32 = 0;
    while let Ok(dref) = Index::<16>::new(code as usize) {
        let vref_20 = if code < 9 {
            10 + code
        } else {
            20 + (code - 9) * 2
        };
        let mut step: u32 = 0;
        while let Ok(mul) = Index::<8>::new(step as usize) {
            let vout = vref_20 * 1000 * (4000 + step * 1000);
            let diff = (SUPPLY_MV * 80_000).abs_diff(vout);
            if diff < best {
                best = diff;
                level = (dref, mul);
            }
            step += 1;
        }
        code += 1;
    }
    PsramSupplyLevel {
        dref: U32::affine::<1, 0, 16>(level.0),
        mul: U32::affine::<1, 0, 8>(level.1),
    }
};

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
    const CRYSTAL: u32 = 40_000_000;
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
    reference_25m: ReferenceDivider::from_code(19),
    reference_50m: ReferenceDivider::from_code(9),
};

/// The PSRAM MMU's window: the chip facts' rendered base
/// ([`memspi2::WINDOW_BASE`]) and page, the PAC's entries and page field.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/soc/esp32s31/include/soc/ext_mem_defs.h:19,76,85,94`
/// (`SOC_MMU_PAGE_SIZE`, `SOC_MMU_PSRAM_VALID_VAL_MASK` 0x3ff,
/// `SOC_MMU_ENTRY_NUM`, `SOC_MMU_PSRAM_VADDR_BASE`).
pub(crate) const WINDOW: MmuWindow<{ memspi2::ENTRIES }, { memspi2::PAGE_BITS }> = const {
    match MmuWindow::new(memspi2::WINDOW_BASE, memspi2::PAGE_BYTES) {
        Some(window) => window,
        None => panic!("the PSRAM MMU's pages fill its window"),
    }
};

/// The PSRAM MMU's table, lent to the family's mapping.
pub(crate) struct Mmu<'a, P: Placement>(pub(crate) &'a mut PsramMmu<P>);

impl<P: Placement> MmuRegisters<{ memspi2::ENTRIES }, { memspi2::PAGE_BITS }> for Mmu<'_, P> {
    const WINDOW: MmuWindow<{ memspi2::ENTRIES }, { memspi2::PAGE_BITS }> = WINDOW;

    fn read_entry(&mut self, index: EntryIndex) -> mmu::Entry<{ memspi2::PAGE_BITS }> {
        match self.0.read_entry(index) {
            memspi2::Entry::Free => mmu::Entry::Free,
            memspi2::Entry::Page(page) => mmu::Entry::Page(page),
            memspi2::Entry::Foreign => mmu::Entry::Foreign,
        }
    }

    fn write_entry(&mut self, index: EntryIndex, page: memspi2::Page) {
        self.0.write_entry(index, page);
    }
}

/// Bring the board's octal PSRAM up cold, map it into its window from its
/// first page and lend its bytes, once: `mmu` is retired with the loan. It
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
    mmu: PsramMmu,
    cache: SyncEngine<'_>,
    profile: PsramProfile,
    waits: PsramWaits,
    deadline: &BootDeadline<'_, K>,
) -> Result<&'static mut [u8], NotMapped> {
    let memory = start(devices, mmu, cache, profile, waits, deadline, |range| {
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
        // maps nothing after this call and ends the owner before it gives the
        // memory out; where it fails the memory is gone before the owner
        // comes back. No reference into the window was made before this one.
        // Every `Line` bit pattern is valid. The data cache may still answer
        // for the window with lines from before the mapping: `start` gives
        // the memory to the cache's engine, and nobody reads it before its
        // lines are dropped. The mapping lives through the hand-over.
        unsafe {
            core::slice::from_raw_parts_mut(range.virtual_start as *mut Line, whole_lines(range))
        }
    })?;
    Ok(bytemuck::must_cast_slice_mut(memory))
}

/// The whole lines of the bytes `range` shows.
pub(crate) fn whole_lines(range: MappedRange) -> usize {
    const LINE: NonZero<usize> = match NonZero::new(size_of::<Line>()) {
        Some(bytes) => bytes,
        None => panic!("a line has bytes"),
    };
    range.len as usize / LINE
}

/// What [`start`] ends with: the PSRAM's memory, or the failure with the
/// MMU's owner given back.
pub(crate) type Started<P> = Result<&'static mut [Line], NotMapped<PsramMmu<P>>>;

/// Steps 1 to 8: the PSRAM up and mapped, its memory made by `lend` from what
/// the window shows and its lines dropped from the data cache, the MMU's
/// owner ended.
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
    let memory = initialize(devices, profile, waits, deadline).and_then(|()| {
        let range = mmu::map(
            &mut Mmu(&mut mmu),
            WINDOW.virtual_base(),
            0,
            profile.size().to_u32(),
        )
        .map_err(PsramStartFailure::Mapping)?;
        drop_lines(cache, lend(range), waits.cache_sync, deadline)
    });
    match memory {
        Ok(memory) => {
            // The MMU's one owner ends before the loan: nothing maps the
            // window again while the slice lives.
            drop(mmu);
            Ok(memory)
        }
        Err(failure) => Err(NotMapped { mmu, failure }),
    }
}

/// The end of step 7: the lines of `memory` dropped from the data cache, which
/// served the window before the mapping.
///
/// A wait that runs out keeps the memory: it ends with the engine's state,
/// since the engine may still drop its lines, and the boot fails.
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/psram/esp32s31.rs:136-187` (the
/// mapping after the density, then the cache's invalidation).
fn drop_lines<S, K>(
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
                match Size::new(density_bytes(mr2::Density::$density) as usize) {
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

/// Steps 1 to 6.
fn initialize<A, B, C, D, E, F, G, N, Q, K>(
    devices: PsramDevices<'_, A, B, C, D, E, F, G, N, Q>,
    profile: PsramProfile,
    waits: PsramWaits,
    deadline: &BootDeadline<'_, K>,
) -> Result<(), PsramStartFailure>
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
        power,
        gates,
        divider,
        active,
        analog,
        controller,
        port,
        pads,
    } = devices;

    clocks.open_psram_bus_clock();
    clocks.reset_psram_controller(Reset::Asserted);
    clocks.reset_psram_controller(Reset::Released);
    clocks.select_psram_memory_pll();

    power.limit_psram_supply_current(CurrentLimit::Limited);
    power.set_psram_supply_level(SUPPLY);
    power.enable_psram_supply_detector();
    power.power_psram_supply();
    power.limit_psram_supply_current(CurrentLimit::Unlimited);
    deadline.hold(waits.supply_settle)?;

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
    let mut analog = analog;
    let values = profile.memory_pll_analog();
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
    clocks.open_psram_function_clock();

    controller.set_clock(CONTROLLER_CLOCK);
    port.set_clock(PORT_CLOCK);
    controller.enable_dll();
    pads.configure();
    controller.set_chip_select_timing(CHIP_SELECT);

    let wait = waits.transaction;
    let port = &mut Port { port, deadline };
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

    controller.configure_cache_access(&ACCESS);
    Ok(())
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
