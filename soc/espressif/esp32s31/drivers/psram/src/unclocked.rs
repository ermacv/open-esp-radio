//! The PSRAM out of its clocks under the program that runs from it ([`Unclocked`]), and back by the end
//! of that value.
//!
//! The die keeps what it holds: its supply stands, its chip select is held, and it refreshes itself. It is
//! not put to half sleep, and no command is sent to it. So what a program had in it, its code among it, is
//! there behind the way back, and its caches' lines with it.
//!
//! **Who may hold one.** Nothing reads or writes the PSRAM meanwhile, its cached addresses included: the
//! controllers have no clock to answer by. So the code that holds the value, with all that it calls and
//! names, and its stack lie in the SRAM; its hart's interrupts are masked; the other hart runs nothing of
//! the PSRAM's. The image's build holds the first: a function marked `#[uncached]` is linked into the SRAM
//! with its reach, and one that a hart calls on a stack in the PSRAM refuses the image.
//!
//! **A dirty line of the data cache stays in it.** The cache writes a line back for two reasons: another
//! line takes its place, or the sync engine is told to. A line takes its place by a miss, and the code above
//! has none: the SRAM does not lie behind the cache, and the autoload, which would fetch ahead by itself, is
//! off from the start. The engine has one owner, whose `&mut` is lent for as long as the value
//! lives: [`Suspended`](oer_ip_espressif_cache_block::Suspended) has the whole cache's words, and it is made
//! once the engine is idle. What the cache wrote before is over as the controller's queues are empty, which
//! is asked before the clocks go. The instruction cache, which a hart may ask ahead of its code, is shut by the same value.

use oer_ip_espressif_cache_block::Suspended;
use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Clock;
use oer_soc_espressif_esp32s31_ip_iomux_mspi_pin_block::PadHold;
use oer_soc_espressif_family_boot::wait::{Boot, BootDeadline, Tries};

use crate::{
    MemoryPllAnalog, PsramDevices, PsramStartFailure, PsramWaits,
    rest::{clocks_off, clocks_on},
};

/// How the PSRAM's clocks come back: the memory PLL's values, the waits, and how often it is tried.
#[derive(Clone, Copy, Debug)]
pub struct WayBack {
    pub values: MemoryPllAnalog,
    pub waits: PsramWaits,
    pub tries: Tries,
}

/// The PSRAM out of its clocks: its controllers on the crystal and shut, its pads held, the memory PLL off. Its end is
/// the way back.
///
/// The end waits for the memory PLL: 8.1 us for its calibration, twice, and a hold of 20 us
/// (HW_S31_MPLL_START_20261224), and for four transactions of the analog bus. A PLL that does not come
/// is set up again, as often as [`WayBack::tries`] says; then [`Unclocked::end`] answers what did not come. No code of a
/// program in the PSRAM can go on there, for it lies behind that PLL: who ends the level has a way out that lies in the SRAM.
#[must_use = "its end brings the clocks back"]
pub struct Unclocked<'a, K, A, B, C, D, E, F, G, N, Q>
where
    K: Clock<Boot> + ?Sized,
    A: Placement,
    B: Placement,
    C: Placement,
    D: Placement,
    E: Placement,
    F: Placement,
    G: Placement,
    N: Placement,
    Q: Placement,
{
    devices: PsramDevices<'a, A, B, C, D, E, F, G, N, Q>,
    back: WayBack,
    clock: &'a K,
    stands: Stands,
}

/// Whether a level's end is still to be made.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stands {
    Up,
    /// Its end was made, and answered.
    Ended,
}

impl<'a, K, A, B, C, D, E, F, G, N, Q> Unclocked<'a, K, A, B, C, D, E, F, G, N, Q>
where
    K: Clock<Boot> + ?Sized,
    A: Placement,
    B: Placement,
    C: Placement,
    D: Placement,
    E: Placement,
    F: Placement,
    G: Placement,
    N: Placement,
    Q: Placement,
{
    /// Take the PSRAM of `devices` out of its clocks, while `_quiet` keeps the caches from asking for it:
    /// 1. the controllers awaited until no transfer runs;
    /// 2. the pads held as they stand;
    /// 3. the controllers on the crystal, their clocks shut, the memory PLL off.
    ///
    /// The time of `clock` is read from the SRAM.
    ///
    /// SOURCE: ESP-IDF b30ad8ba `components/esp_sleep/port/esp32s31/pmu_sleep.c:371-395`
    /// (`pmu_sleep_start`: the same steps, a half sleep of the die only where a program chooses it);
    /// HW_S31_VENDOR_SLEEP_KEEPS_THE_PSRAM_20270102.
    ///
    /// # Errors
    /// The controllers were not idle in time: nothing was written, and the PSRAM has its clocks.
    pub fn of<const CORE: usize, S: Placement>(
        devices: PsramDevices<'a, A, B, C, D, E, F, G, N, Q>,
        _quiet: &'a Suspended<'_, CORE, S>,
        back: WayBack,
        clock: &'a K,
    ) -> Result<Self, PsramStartFailure> {
        let deadline = BootDeadline::start(clock, back.tries.each);
        let mut devices = devices;
        let PsramDevices {
            clock: controllers,
            power,
            gates,
            active,
            controller,
            pads,
            ..
        } = &mut devices;
        deadline.poll(back.waits.transaction, || {
            controller.is_idle().then_some(())
        })?;
        pads.hold(PadHold::Held);
        controllers.select_crystal();
        clocks_off(controllers, power, gates, active);
        Ok(Self {
            devices,
            back,
            clock,
            stands: Stands::Up,
        })
    }

    /// The clocks back.
    ///
    /// # Errors
    /// The memory PLL or the analog bus did not come in any of the tries: the PSRAM has no clock, and its pads are held.
    #[inline(always)]
    pub fn end(mut self) -> Result<(), PsramStartFailure> {
        self.stands = Stands::Ended;
        self.on()
    }

    #[inline(always)]
    fn on(&mut self) -> Result<(), PsramStartFailure> {
        let WayBack {
            values,
            waits,
            tries,
        } = self.back;
        let devices = &mut self.devices;
        tries.until(self.clock, |deadline| {
            clocks_on(devices, values, waits, deadline)
        })
    }
}

impl<K, A, B, C, D, E, F, G, N, Q> Drop for Unclocked<'_, K, A, B, C, D, E, F, G, N, Q>
where
    K: Clock<Boot> + ?Sized,
    A: Placement,
    B: Placement,
    C: Placement,
    D: Placement,
    E: Placement,
    F: Placement,
    G: Placement,
    N: Placement,
    Q: Placement,
{
    /// The last resort, for a scope left without [`Unclocked::end`]: the same, and nobody hears of it.
    fn drop(&mut self) {
        if self.stands == Stands::Up && self.on().is_ok() {
            self.stands = Stands::Ended;
        }
    }
}
