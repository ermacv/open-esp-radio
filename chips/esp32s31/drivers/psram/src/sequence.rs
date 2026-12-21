//! The bring-up's steps, its constants and the MMU's adapter: built for
//! the chip, where [`bring_up`] runs them, and for the tests, which run
//! [`start`] over the register journal.

use oer_chips_esp32s31_ip_hp_sys_clkrst::{ReferenceDivider, ReferenceDividers, Reset};
use oer_chips_esp32s31_ip_i2c_ana_mst::{FieldValue, Request};
use oer_chips_esp32s31_ip_memspi2::{self as memspi2, EntryIndex, PsramMmu};
use oer_chips_esp32s31_ip_memspi3::{
    self as memspi3, Address, Ended, ModeRegisterCommand, Placed, PsramCommandPort, mr0, mr2, mr4,
    mr8,
};
use oer_chips_esp32s31_ip_pmu::{CurrentLimit, PsramSupplyLevel};
use oer_chips_family_boot::{
    Access,
    analog::{AnalogBus, FieldBus},
    cache::{CacheGeometry, CacheSyncRegisters},
    mmu::{MmuEntry, MmuRegisters, MmuTarget, MmuWindow},
    psram::{self, MappedPsram, PsramMemory},
    wait::{BootDeadline, BootWait, WaitFailure},
};
use oer_portable_bounded::{Index, bits::U32};
use oer_portable_clock::Clock;
use oer_portable_mmio::Placement;

use crate::{
    MEMORY_PLL, NotMapped, PSRAM_CLOCK, PsramDevices, PsramProfile, PsramStartFailure, PsramWaits,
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

/// The PSRAM PHY supply's level, in millivolts.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hw_support/port/esp32s31/Kconfig.ldo:21-33`
/// (`ESP_LDO_VOLTAGE_PSRAM_DOMAIN`, default 1800 mV).
const SUPPLY_MV: u32 = 1800;

/// The external LDO's reference and multiplier codes nearest
/// [`SUPPLY_MV`]: `vout = vref × (4 + mul) / 4 × 20`, `vref` 10 + dref
/// below 9, else 20 + 2 × (dref − 9); the first closest pair in order.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_pmu/esp32s31/include/hal/ldo_ll.h:61-94`
/// (`ldo_ll_voltage_to_dref_mul`, without eFuse calibration).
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

/// The read latency at 250 MHz, in MR0.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_psram/device/esp_psram_impl_ap_oct.c:33-38` (250 MHz:
/// read latency 6, write latency 3).
const READ_LATENCY: Placed = const {
    match mr0::READ_LATENCY.place(6) {
        Some(value) => value,
        None => panic!("6 fits the read latency"),
    }
};

/// The write latency at 250 MHz, in MR4 (same source as [`READ_LATENCY`]).
const WRITE_LATENCY: Placed = const {
    match mr4::WRITE_LATENCY.place(3) {
        Some(value) => value,
        None => panic!("3 fits the write latency"),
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

/// The memory PLL's 25-MHz and 50-MHz reference dividers (codes 19 and 9:
/// divisors 20 and 10).
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/soc/esp32s31/clocks.rs:283-351`.
const REFERENCE_DIVIDERS: ReferenceDividers = ReferenceDividers {
    reference_25m: ReferenceDivider::from_code(19),
    reference_50m: ReferenceDivider::from_code(9),
};

/// The PSRAM MMU as the family's mapping takes it: its window the chip
/// facts' rendered one ([`memspi2::WINDOW_BASE`]), its entries and its page
/// field the PAC's.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/soc/esp32s31/include/soc/ext_mem_defs.h:19,76,85,94`
/// (`SOC_MMU_PAGE_SIZE`, `SOC_MMU_PSRAM_VALID_VAL_MASK` 0x3ff,
/// `SOC_MMU_ENTRY_NUM`, `SOC_MMU_PSRAM_VADDR_BASE`).
pub(crate) struct Mmu<P: Placement>(pub(crate) PsramMmu<P>);

impl<P: Placement> PsramMemory for Mmu<P> {
    const WINDOW: MmuWindow = MmuWindow {
        virtual_base: memspi2::WINDOW_BASE,
        page_bytes: memspi2::PAGE_BYTES,
        first_entry: 0,
        entries: const {
            match memspi2::ENTRIES.to_be_bytes() {
                [0, 0, high, low] => u16::from_be_bytes([high, low]),
                _ => panic!("the MMU's entries are a 16-bit count"),
            }
        },
        physical_pages: memspi2::PHYSICAL_PAGES,
    };
}

/// A PSRAM entry maps PSRAM alone: a flash target, or a page past the
/// page field, is written invalid and reads back otherwise. An index past
/// the MMU's entries, which the window never gives, reads as no entry and
/// writes nothing.
impl<P: Placement> MmuRegisters for Mmu<P> {
    fn read_entry(&mut self, _: Access<'_>, index: u16) -> Option<MmuEntry> {
        let index = EntryIndex::new(usize::from(index)).ok()?;
        self.0.read_entry(index).map(|page| MmuEntry {
            target: MmuTarget::Psram,
            page: page.get(),
        })
    }

    fn write_entry(&mut self, _: Access<'_>, index: u16, entry: MmuEntry) {
        let Ok(index) = EntryIndex::new(usize::from(index)) else {
            return;
        };
        let page = match entry.target {
            MmuTarget::Psram => U32::new(entry.page).ok(),
            MmuTarget::Flash => None,
        };
        self.0.write_entry(index, page);
    }
}

/// The density MR2 names, in bytes.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_psram/device/esp_psram_impl_ap_oct.c:471-475`.
const fn density_bytes(density: mr2::Density) -> u32 {
    const MIB: u32 = 1024 * 1024;
    match density {
        mr2::Density::Mib4 => 4 * MIB,
        mr2::Density::Mib8 => 8 * MIB,
        mr2::Density::Mib16 => 16 * MIB,
        mr2::Density::Mib32 => 32 * MIB,
        mr2::Density::Mib64 => 64 * MIB,
    }
}

/// The density MR2's code names, if the model names one.
fn density(code: u8) -> Option<mr2::Density> {
    [
        mr2::Density::Mib4,
        mr2::Density::Mib8,
        mr2::Density::Mib16,
        mr2::Density::Mib32,
        mr2::Density::Mib64,
    ]
    .into_iter()
    .find(|density| density.code().get() == code)
}

/// Bring the board's octal PSRAM up cold, map it into its window from its
/// first page and lend its bytes, once: `mmu` is retired with the loan.
///
/// # Errors
///
/// A step before the loan failed: the MMU's owner, kept, with the failure
/// ([`NotMapped`]). A failure of the mapping itself keeps the owner too; no
/// byte is lent.
#[cfg(target_arch = "riscv32")]
pub fn bring_up<A, B, C, D, E, F, G, N, S, K>(
    devices: PsramDevices<'_, A, B, C, D, E, F, G, N>,
    mmu: PsramMmu,
    cache: &mut S,
    geometry: CacheGeometry<S::Map>,
    profile: PsramProfile,
    waits: PsramWaits,
    deadline: &BootDeadline<'_, K>,
) -> Result<&'static mut [u8], NotMapped<N::Fault>>
where
    A: Placement,
    B: Placement,
    C: Placement,
    D: Placement,
    E: Placement,
    F: Placement,
    G: Placement,
    N: AnalogBus<Value = FieldValue<Request>>,
    N::Fault: Copy,
    S: CacheSyncRegisters,
    K: Clock + ?Sized,
{
    let mapped = start(devices, mmu, cache, geometry, profile, waits, deadline)?;
    let (Mmu(owner), mapped) = mapped.into_parts();
    // The MMU's one owner ends before the loan: nothing maps the window
    // again while the slice lives.
    drop(owner);
    #[expect(
        unsafe_code,
        reason = "the PSRAM's driver lends the bytes it mapped, once"
    )]
    // SAFETY: the body brought the PSRAM up, read MR2 and checked that its
    // density is the profile's size, then handed `mmu` to the family's
    // `psram::map`. Only that function makes a `MappedPsram`, and only
    // after it mapped `mapped.len` bytes from the PSRAM's first page into
    // the window at `mapped.virtual_start`, read every entry back and
    // dropped the window's lines from the data cache: the range is the
    // PSRAM's own memory, mapped, and coherent. `mmu` is the PSRAM MMU's
    // one owner (the PAC's single claim issues its words once, and this
    // function takes the concrete fixed-place type by value) and it ended
    // above: no code can map the window again, and no reference into it
    // was made before this one, the only one this function makes. Every
    // `u8` bit pattern is valid, and the mapping lives through the
    // hand-over.
    Ok(unsafe {
        core::slice::from_raw_parts_mut(mapped.virtual_start as *mut u8, mapped.len as usize)
    })
}

/// What [`start`] ends with: the mapping's witness over the MMU's adapter,
/// or the failure with the MMU's owner given back.
pub(crate) type Started<F, P> = Result<MappedPsram<Mmu<P>>, NotMapped<F, PsramMmu<P>>>;

/// Steps 1 to 7: the PSRAM up and mapped, the MMU's owner in the witness.
pub(crate) fn start<A, B, C, D, E, F, G, N, S, K, P>(
    devices: PsramDevices<'_, A, B, C, D, E, F, G, N>,
    mmu: PsramMmu<P>,
    cache: &mut S,
    geometry: CacheGeometry<S::Map>,
    profile: PsramProfile,
    waits: PsramWaits,
    deadline: &BootDeadline<'_, K>,
) -> Started<N::Fault, P>
where
    A: Placement,
    B: Placement,
    C: Placement,
    D: Placement,
    E: Placement,
    F: Placement,
    G: Placement,
    N: AnalogBus<Value = FieldValue<Request>>,
    S: CacheSyncRegisters,
    K: Clock + ?Sized,
    P: Placement,
{
    if let Err(failure) = initialize(devices, profile, waits, deadline) {
        return Err(NotMapped { mmu, failure });
    }
    psram::map(
        Mmu(mmu),
        profile.size().to_u32(),
        cache,
        geometry,
        waits.cache_sync,
        deadline,
    )
    .map_err(|error| {
        let (Mmu(mmu), failure) = error.into_parts();
        NotMapped {
            mmu,
            failure: PsramStartFailure::Mapping(failure),
        }
    })
}

/// Steps 1 to 6.
fn initialize<A, B, C, D, E, F, G, N, K>(
    devices: PsramDevices<'_, A, B, C, D, E, F, G, N>,
    profile: PsramProfile,
    waits: PsramWaits,
    deadline: &BootDeadline<'_, K>,
) -> Result<(), PsramStartFailure<N::Fault>>
where
    A: Placement,
    B: Placement,
    C: Placement,
    D: Placement,
    E: Placement,
    F: Placement,
    G: Placement,
    N: AnalogBus<Value = FieldValue<Request>>,
    K: Clock + ?Sized,
{
    let PsramDevices {
        clocks,
        power,
        gates,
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

    analog
        .on()
        .write_field(
            profile.memory_pll_analog(),
            deadline.bounded(waits.memory_pll_analog),
        )
        .map_err(PsramStartFailure::Analog)?;
    clocks.set_memory_pll_references(REFERENCE_DIVIDERS);
    power.tie_memory_pll();
    gates.open_mpll_500m();
    active.keep_memory_pll();
    clocks.open_psram_function_clock();

    controller.set_clock(CONTROLLER_CLOCK);
    port.set_clock(PORT_CLOCK);
    controller.enable_dll();
    pads.configure();
    controller.set_chip_select_timing();

    let command = waits.command;
    let [mr0, mr1] = read_pair(port, mr0::ADDRESS, command, deadline)?;
    let mr0 = [DRIVE_STRENGTH, READ_LATENCY, FIXED_LATENCY]
        .into_iter()
        .fold(mr0, |byte, value| value.apply(byte));
    write_pair(port, mr0::ADDRESS, [mr0, mr1], command, deadline)?;
    let [mr4, mr5] = read_pair(port, mr4::ADDRESS, command, deadline)?;
    write_pair(
        port,
        mr4::ADDRESS,
        [WRITE_LATENCY.apply(mr4), mr5],
        command,
        deadline,
    )?;
    let [mr8, mr9] = read_pair(port, mr8::ADDRESS, command, deadline)?;
    let mr8 = [BURST_LENGTH, BURST_TYPE, ROW_BOUNDARY_CROSSING, X8]
        .into_iter()
        .fold(mr8, |byte, value| value.apply(byte));
    write_pair(port, mr8::ADDRESS, [mr8, mr9], command, deadline)?;

    let [mr2, _] = read_pair(port, mr2::ADDRESS, command, deadline)?;
    let code = mr2::DENSITY.extract(mr2);
    let found = density(code).ok_or(PsramStartFailure::UnsupportedDensity(code))?;
    let found = density_bytes(found);
    if found != profile.size().to_u32() {
        return Err(PsramStartFailure::DensityMismatch { found });
    }

    controller.configure_cache_access();
    Ok(())
}

/// Poll `step` under `wait` until it gives its next view, the refused view
/// kept between the attempts: each attempt makes the reads its view's step
/// makes, and nothing else.
fn until<T, U, K: Clock + ?Sized>(
    deadline: &BootDeadline<'_, K>,
    wait: BootWait,
    view: T,
    mut step: impl FnMut(T) -> Result<U, T>,
) -> Result<U, WaitFailure> {
    let mut held = Some(view);
    deadline.poll(wait, || match step(held.take()?) {
        Ok(next) => Some(next),
        Err(view) => {
            held = Some(view);
            None
        }
    })
}

/// One mode register transaction to its end: the port idle, its phases set,
/// its start admitted, its end; the ended port, whose input word a read
/// reads.
fn transact<'p, F: Placement, K: Clock + ?Sized>(
    port: &'p mut PsramCommandPort<F>,
    command: ModeRegisterCommand,
    output: Option<u32>,
    wait: BootWait,
    deadline: &BootDeadline<'_, K>,
) -> Result<Ended<'p, F>, WaitFailure> {
    // The phases change only while no command runs.
    let mut idle = until(deadline, wait, port, |port| port.idle())?;
    idle.set_octal_ddr_mode();
    idle.configure(command);
    if let Some(word) = output {
        idle.set_output(word);
    }
    idle.select_psram();
    let running = until(deadline, wait, idle, |idle| idle.start())?;
    until(deadline, wait, running, |running| running.end())
}

/// Read the mode register pair at `address`: the register, its neighbour.
fn read_pair<F: Placement, K: Clock + ?Sized>(
    port: &mut PsramCommandPort<F>,
    address: Address,
    wait: BootWait,
    deadline: &BootDeadline<'_, K>,
) -> Result<[u8; 2], WaitFailure> {
    let input = transact(
        port,
        ModeRegisterCommand::Read(address),
        None,
        wait,
        deadline,
    )?
    .input();
    let [low, high, ..] = input.to_le_bytes();
    Ok([low, high])
}

/// Write the mode register pair at `address`.
fn write_pair<F: Placement, K: Clock + ?Sized>(
    port: &mut PsramCommandPort<F>,
    address: Address,
    pair: [u8; 2],
    wait: BootWait,
    deadline: &BootDeadline<'_, K>,
) -> Result<(), WaitFailure> {
    transact(
        port,
        ModeRegisterCommand::Write(address),
        Some(u32::from(u16::from_le_bytes(pair))),
        wait,
        deadline,
    )
    .map(|_| ())
}
