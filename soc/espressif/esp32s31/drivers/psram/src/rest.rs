//! The PSRAM's way back: out of its clocks with its content kept, by its half sleep, and back in
//! ([`half_sleep`], [`wake`]); and down for good, up to its supply ([`take_down`]).
//!
//! The code runs from memory that the PSRAM does not hold, and no code of the PSRAM's runs before it is
//! back.

use oer_ip_ap_memory_octal_psram_block::{
    Placed,
    registers::{mr4, mr6},
    write_pair,
};
use oer_ip_espressif_cache_block::{Line, Lines, SyncEngine, WriteBackAndDrop};
use oer_ip_espressif_spi_mem_s_block::{EntryIndex, PsramMmu};
use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Clock;
use oer_soc_espressif_esp32s31_ip_hp_alive_sys_block::PllGates;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    PsramControllerClock, PsramControllerPlaced, Reset,
};
use oer_soc_espressif_esp32s31_ip_iomux_mspi_pin_block::PadHold;
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, BootPower, Plls};
use oer_soc_espressif_esp32s31_knowledge::devices::PSRAM_CHIP_SELECT;
use oer_soc_espressif_family_boot::wait::{Boot, BootDeadline, BootWait};

use crate::{
    MemoryPllAnalog, NotMapped, PsramDevices, PsramStartFailure, PsramWaits, WINDOW_BASE,
    read_point::ReadPointTaken,
    sequence::{MemoryPll, Port, SPEED, drop_lines, memory_pll_on},
};

/// A PSRAM that is up: its bytes, and the owner of its window's mapping, which nobody uses while the
/// bytes live. The two stay together, so nothing maps the window again under the bytes: they go apart by
/// [`Self::lend`], which ends the owner, or go back together into [`take_down`].
pub struct Mapped<P: Placement = PsramControllerPlaced> {
    pub(crate) memory: &'static mut [Line],
    pub(crate) mmu: PsramMmu<P>,
    pub(crate) taken: ReadPointTaken,
}

impl<P: Placement> Mapped<P> {
    /// Where the search put the read point.
    pub const fn read_point(&self) -> ReadPointTaken {
        self.taken
    }

    /// The PSRAM's bytes, for as long as it stays whole.
    pub fn memory(&mut self) -> &mut [u8] {
        bytemuck::must_cast_slice_mut(self.memory)
    }

    /// The PSRAM's bytes for good. The MMU's owner ends here, so nothing maps the window again.
    pub fn lend(self) -> &'static mut [u8] {
        bytemuck::must_cast_slice_mut(self.memory)
    }
}

/// A PSRAM in half sleep, its clocks and the memory PLL off: it keeps its content, and nobody has its
/// bytes. It comes back by [`wake`].
pub struct HalfAsleep<P: Placement = PsramControllerPlaced> {
    pub(crate) mapped: Mapped<P>,
}

/// Why a PSRAM does not sleep.
pub enum NotAsleep<P: Placement = PsramControllerPlaced> {
    /// It was not told to: it is as it was, its clocks on.
    Awake {
        mapped: Mapped<P>,
        failure: PsramStartFailure,
    },
    /// A command of the half sleep did not end: it may sleep, its clocks on. [`wake`] brings it back,
    /// whichever it is.
    Told {
        asleep: HalfAsleep<P>,
        failure: PsramStartFailure,
    },
}

/// A PSRAM whose way out of its half sleep did not end: it is kept, for another [`wake`].
pub struct StillAsleep<P: Placement = PsramControllerPlaced> {
    pub asleep: HalfAsleep<P>,
    pub failure: PsramStartFailure,
}

/// A PSRAM that was taken down and keeps its supply: the owner of its window, which maps nothing.
/// It comes up again by [`bring_up`](crate::bring_up).
pub struct AtRest<P: Placement = PsramControllerPlaced> {
    pub(crate) mmu: PsramMmu<P>,
}

impl<P: Placement> AtRest<P> {
    /// The window's owner, for the next bring-up.
    pub fn into_mmu(self) -> PsramMmu<P> {
        self.mmu
    }

    /// Cut the supply of the PSRAM and of the memory PLL, which is off by then. The PSRAM loses what it
    /// holds; its next bring-up switches the supply on and holds its settle.
    ///
    /// SOURCE: ESP_IDF_4D59230D_S31_PSRAM_LDO; HW_S31_PSRAM_SUPPLY_OFF_AND_BACK_20270101.
    pub fn cut_supply<B: Placement>(&mut self, power: &mut BootPower<B>) {
        power.cut_psram_supply();
    }
}

/// MR4 whole, its refresh at `rate`: the driver's write latency, and the whole array refreshed.
///
/// A constant and nothing read: what a read of a die that does not answer gave would go into its
/// refresh and its latency.
const fn mr4_with(rate: mr4::RefreshRate) -> [u8; 2] {
    const WHOLE_ARRAY: Placed = match mr4::PARTIAL_REFRESH.place(0) {
        Some(value) => value,
        None => panic!("0 fits the partial refresh"),
    };
    let byte = SPEED.mr4_write_latency.apply(0);
    let byte = WHOLE_ARRAY.apply(byte);
    [mr4::REFRESH_RATE.place(rate.code()).apply(byte), 0]
}

/// MR4 of a die that is used: what a bring-up leaves in it.
///
/// SOURCE: HW_S31_PSRAM_MODE_REGISTERS_20261026 (the refresh that a start finds).
pub(crate) const MR4_AWAKE: [u8; 2] = mr4_with(mr4::RefreshRate::Times4);

/// MR4 of a die in half sleep.
///
/// SOURCE: ESP_IDF_V6_1_AP_OCT_PSRAM_HALF_SLEEP (the refresh at a half).
pub(crate) const MR4_ASLEEP: [u8; 2] = mr4_with(mr4::RefreshRate::Half);

/// MR6 that puts the die to half sleep.
///
/// SOURCE: as [`MR4_ASLEEP`].
pub(crate) const MR6_ENTER: [u8; 2] = [
    mr6::HALF_SLEEP.place(mr6::HalfSleep::Enter.code()).apply(0),
    0,
];

/// The controllers on the crystal and their clocks shut, then the memory PLL off and out of the PMU's
/// active state. Nothing is sent.
///
/// SOURCE: ESP-IDF 4d59230d `components/esp_hw_support/port/esp32s31/pmu_sleep.c`
/// (`pmu_sleep_start`: the source to the crystal, the core clock, the module's clocks, the PLL) and
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:213-219` (`clk_ll_mpll_disable`).
pub(crate) fn clocks_off<A: Placement, B: Placement, C: Placement, D: Placement>(
    clock: &mut PsramControllerClock<A>,
    power: &mut BootPower<B>,
    gates: &mut PllGates<C>,
    active: &mut ActivePower<Plls, D>,
) {
    clock.shut_function();
    clock.shut_bus();
    power.untie_memory_pll();
    gates.close_mpll_500m();
    active.release_memory_pll();
}

/// The way back from [`clocks_off`]: the controllers' bus clock, the memory PLL, which `values` set, the
/// controllers on it, and the pads let go. It may be made again from its start.
///
/// # Errors
/// A wait of the memory PLL ran out: the pads are held and the controllers' function clock is shut still.
pub(crate) fn clocks_on<A, B, C, D, E, F, G, N, Q, K>(
    devices: &mut PsramDevices<'_, A, B, C, D, E, F, G, N, Q>,
    values: MemoryPllAnalog,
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
    devices.clock.open_bus();
    memory_pll_on(
        MemoryPll {
            clocks: &mut *devices.clocks,
            power: &mut *devices.power,
            gates: &mut *devices.gates,
            divider: &mut *devices.divider,
            active: &mut *devices.active,
            analog: devices.analog.renew(),
        },
        values,
        waits,
        deadline,
    )?;
    devices.clock.select_memory_pll();
    devices.clock.open_function();
    devices.pads.hold(PadHold::Following);
    Ok(())
}

/// The PSRAM to half sleep, its clocks and the memory PLL off; it keeps its supply and its content:
///
/// 1. what the program wrote written back, and the lines of the memory dropped from the data cache, which
///    goes to the window no more;
/// 2. the controllers awaited until no transfer runs;
/// 3. MR4's refresh at a half, then MR6's half sleep;
/// 4. the pads held as they stand;
/// 5. the controllers on the crystal, their clocks shut, the memory PLL off.
///
/// [`wake`] is its way back. A reset of the harts does not wake the die: the next start finds it asleep.
///
/// SOURCE: ESP_IDF_V6_1_AP_OCT_PSRAM_HALF_SLEEP (step 3); HW_S31_PSRAM_HALF_SLEEP_20270101 (the content kept); ESP-IDF v6.1
/// `components/esp_hw_support/port/esp32s31/pmu_sleep.c:353-363` (`pmu_sleep_start`, steps 2 to 4).
///
/// # Errors
/// [`NotAsleep`]: awake and as it was, or told to sleep and not seen to take it.
pub fn half_sleep<A, B, C, D, E, F, G, N, Q, S, K, P>(
    mapped: Mapped<P>,
    devices: PsramDevices<'_, A, B, C, D, E, F, G, N, Q>,
    cache: SyncEngine<'_, S>,
    waits: PsramWaits,
    deadline: &BootDeadline<'_, K>,
) -> Result<HalfAsleep<P>, NotAsleep<P>>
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
    let PsramDevices {
        clock,
        power,
        gates,
        active,
        controller,
        port,
        pads,
        ..
    } = devices;
    if let Err(failure) = write_back(cache, &mapped, waits.cache_sync, deadline) {
        return Err(NotAsleep::Awake { mapped, failure });
    }
    let idle = deadline.poll(waits.transaction, || controller.is_idle().then_some(()));
    if let Err(failure) = idle {
        let failure = failure.into();
        return Err(NotAsleep::Awake { mapped, failure });
    }
    let asleep = HalfAsleep { mapped };
    let port = &mut Port { port, deadline };
    let told = write_pair(port, mr4::ADDRESS, MR4_ASLEEP, waits.transaction)
        .and_then(|()| write_pair(port, mr6::ADDRESS, MR6_ENTER, waits.transaction));
    if let Err(failure) = told {
        let failure = failure.into();
        return Err(NotAsleep::Told { asleep, failure });
    }
    pads.hold(PadHold::Held);
    clock.select_crystal();
    clocks_off(clock, power, gates, active);
    Ok(asleep)
}

/// The PSRAM out of its half sleep, as it was before it: its clocks, its latency, its read point and its
/// content.
///
/// 1. the controllers' bus clock, the memory PLL, which `values` set, and the controllers on it;
/// 2. the pads let go;
/// 3. the chip select held low, which wakes the die, and the time to its first access;
/// 4. MR4's refresh as a bring-up leaves it.
///
/// SOURCE: ESP_IDF_V6_1_AP_OCT_PSRAM_HALF_SLEEP (steps 3 and 4); ESP-IDF v6.1
/// `components/esp_hw_support/port/esp32s31/pmu_sleep.c:390-410` (`pmu_sleep_finish`, steps 1 to 3). He counts
/// the time to the first access from before the chip select falls; here it runs from its rise.
///
/// # Errors
/// A wait ran out: the sleeping PSRAM, kept ([`StillAsleep`]). The same call begins again.
pub fn wake<A, B, C, D, E, F, G, N, Q, K, P>(
    asleep: HalfAsleep<P>,
    devices: PsramDevices<'_, A, B, C, D, E, F, G, N, Q>,
    values: MemoryPllAnalog,
    waits: PsramWaits,
    deadline: &BootDeadline<'_, K>,
) -> Result<Mapped<P>, StillAsleep<P>>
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
    P: Placement,
{
    match waken(devices, values, waits, deadline) {
        Ok(()) => Ok(asleep.mapped),
        Err(failure) => Err(StillAsleep { asleep, failure }),
    }
}

fn waken<A, B, C, D, E, F, G, N, Q, K>(
    devices: PsramDevices<'_, A, B, C, D, E, F, G, N, Q>,
    values: MemoryPllAnalog,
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
    let mut devices = devices;
    clocks_on(&mut devices, values, waits, deadline)?;
    let PsramDevices {
        controller, port, ..
    } = devices;

    controller.drive_chip_select();
    deadline
        .carry(waits.transaction, &mut *port, |port| port.idle())?
        .hold_chip_select(PSRAM_CHIP_SELECT);
    let low = deadline.hold(waits.half_sleep_pulse);
    // Let go whatever the hold answered: a held select would stand over the next start's commands.
    deadline
        .carry(waits.transaction, &mut *port, |port| port.idle())?
        .let_chip_select_go();
    low?;
    deadline.hold(waits.half_sleep_exit)?;
    write_pair(
        &mut Port { port, deadline },
        mr4::ADDRESS,
        MR4_AWAKE,
        waits.transaction,
    )?;
    Ok(())
}

/// The lines of `mapped`'s memory written back, and dropped from the data cache.
fn write_back<S: Placement, K: Clock<Boot> + ?Sized, P: Placement>(
    cache: SyncEngine<'_, S>,
    mapped: &Mapped<P>,
    wait: BootWait,
    deadline: &BootDeadline<'_, K>,
) -> Result<(), PsramStartFailure> {
    let lines = Lines::of(WINDOW_BASE, mapped.memory).map_err(PsramStartFailure::NotDropped)?;
    let idle = deadline.carry(wait, cache, |engine| engine.idle())?;
    let running = deadline.carry(wait, idle.over(WriteBackAndDrop(lines)), |ready| {
        ready.start()
    })?;
    deadline.carry(wait, running, |running| running.ended())?;
    Ok(())
}

/// Take the PSRAM down, in the reverse of its bring-up; it keeps its supply, which
/// [`AtRest::cut_supply`] cuts:
///
/// 1. the lines of its bytes dropped from the data cache, which goes to the window no more;
/// 2. the window's entries cleared, every one;
/// 3. the controllers awaited until no transfer runs;
/// 4. the pads as the reset leaves them;
/// 5. the controllers fed from the crystal, reset, and their clocks shut;
/// 6. the memory PLL off, and out of the active state.
///
/// What the PSRAM holds is lost to the program, for its bytes go with the loan. The code runs from
/// memory that the PSRAM does not hold, and no code of the PSRAM's runs again before its next
/// bring-up: the bootstrap's alone does both today.
///
/// SOURCE: ESP-IDF 4d59230d `components/esp_hw_support/port/esp32s31/pmu_sleep.c`
/// (`pmu_sleep_start`, before each light sleep: the transfers awaited, the controllers to the crystal "first", their
/// clocks shut, the memory PLL off) and
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:213-219` (`clk_ll_mpll_disable`).
/// Ours besides: the lines, the entries, the pads and the reset, since a sleep comes back to them.
///
/// # Errors
/// A wait ran out. In the cache's, the memory goes with the engine's state, which may still drop its lines,
/// and nothing else was written. In the controllers', the window maps nothing, and the clocks and the
/// PLL run on under what did not end.
pub fn take_down<A, B, C, D, E, F, G, N, Q, S, K, P>(
    mapped: Mapped<P>,
    devices: PsramDevices<'_, A, B, C, D, E, F, G, N, Q>,
    cache: SyncEngine<'_, S>,
    waits: PsramWaits,
    deadline: &BootDeadline<'_, K>,
) -> Result<AtRest<P>, NotMapped<PsramMmu<P>>>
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
    let Mapped {
        memory,
        mut mmu,
        taken: _,
    } = mapped;
    if let Err(failure) = drop_lines(cache, memory, waits.cache_sync, deadline) {
        return Err(NotMapped { mmu, failure });
    }
    for index in EntryIndex::every() {
        mmu.clear_entry(index);
    }
    let PsramDevices {
        clock,
        power,
        gates,
        active,
        controller,
        pads,
        ..
    } = devices;
    let idle = deadline.poll(waits.transaction, || controller.is_idle().then_some(()));
    if let Err(failure) = idle {
        return Err(NotMapped {
            mmu,
            failure: failure.into(),
        });
    }
    pads.rest();
    clock.select_crystal();
    clock.reset_controller(Reset::Asserted);
    clock.reset_controller(Reset::Released);
    clocks_off(clock, power, gates, active);
    Ok(AtRest { mmu })
}
