//! The functions of each hart, and what calls them.

use core::{
    hint::black_box,
    sync::atomic::{AtomicU32, Ordering},
};

use oer_hil_services_profile_shares::{
    HANDLER_MICROS, LONG_MICROS, Spin, Spun, THREAD_MICROS, TURN_MICROS,
};
use oer_portable_machine_riscv::{HartCycles, cycle32, cycle64};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::Duration;
use oer_portable_values_counter::Ticks;
use oer_soc_espressif_esp32s31_composition::start::Timer;
use oer_soc_espressif_esp32s31_hal::peripherals::timg0_alarm::{
    AlarmDelay, AlarmOn, TimerPlacement, Timg0AlarmInterrupt,
};
use oer_soc_espressif_family_interrupt_table::Leaves;

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The hart's cycles of [`HANDLER_MICROS`], which the task lays before it
    /// arms the first alarm.
    static HANDLER_CYCLES: AtomicU32 = AtomicU32::new(0), in critical_data "profile_shares";
}

/// The first alarm's distance: the handler runs as the task's own share ends.
const AT_ONCE: AlarmDelay = AlarmDelay::clamped(Duration::from_micros(1));

/// Spend `cycles` at the task's level: the rounds of the loop, fewer by what
/// interrupts took of them. Its own function in the image.
#[inline(never)]
fn thread_spins(cycles: Ticks<HartCycles>) -> u32 {
    let start = cycle32();
    let mut rounds = 0_u32;
    while cycle32().since(start) < cycles {
        rounds = rounds.wrapping_add(1);
    }
    rounds
}

/// Spend `cycles` at the interrupt's level. Its own function in the image.
#[inline(never)]
fn handler_spins(cycles: Ticks<HartCycles>) {
    let start = cycle32();
    while cycle32().since(start) < cycles {}
}

/// Spend `cycles` of hart 1. Its own function in the image: the value it hides keeps its code
/// from being the same as another's, which would leave one function of the two.
#[inline(never)]
fn long_spins(cycles: Ticks<HartCycles>) {
    let start = cycle32();
    while cycle32().since(start) < cycles {
        black_box(1_u32);
    }
}

/// Spend `cycles` of hart 1, the rest of its turn. As the other, its own.
#[inline(never)]
fn short_spins(cycles: Ticks<HartCycles>) {
    let start = cycle32();
    while cycle32().since(start) < cycles {
        black_box(2_u32);
    }
}

/// Hart 1's turns, for good: its interrupts are masked all the while.
pub(crate) fn turns(per_micro: Ticks<HartCycles>) -> ! {
    loop {
        long_spins(per_micro.saturating_mul(LONG_MICROS));
        short_spins(per_micro.saturating_mul(TURN_MICROS.saturating_sub(LONG_MICROS)));
    }
}

/// The timer's handler.
pub(crate) fn interrupt(part: &mut Timg0AlarmInterrupt) -> Leaves {
    let _seen = part.acknowledge();
    // ORDERING: Relaxed: the task on this hart laid it before it armed the
    // alarm that brought this handler.
    handler_spins(Ticks::new(HANDLER_CYCLES.load(Ordering::Relaxed)));
    Leaves::Over
}

/// The timer the task arms once a turn.
pub(crate) struct Spins<'t> {
    alarm: AlarmOn<'t, TimerPlacement>,
    per_micro: Ticks<HartCycles>,
    timer: Timer<'t>,
}

impl<'t> Spins<'t> {
    pub(crate) const fn new(
        alarm: AlarmOn<'t, TimerPlacement>,
        per_micro: Ticks<HartCycles>,
        timer: Timer<'t>,
    ) -> Self {
        Self {
            alarm,
            per_micro,
            timer,
        }
    }

    /// `request.turns` turns, each due a whole turn after the last.
    pub(crate) async fn spin(&mut self, request: Spin) -> Spun {
        // ORDERING: Relaxed: see the handler's load.
        HANDLER_CYCLES.store(
            self.per_micro.saturating_mul(HANDLER_MICROS).count(),
            Ordering::Relaxed,
        );
        let start = cycle64();
        let mut due = self.timer.now();
        let mut rounds = 0_u32;
        for _ in 0..request.turns {
            rounds =
                rounds.wrapping_add(thread_spins(self.per_micro.saturating_mul(THREAD_MICROS)));
            self.alarm.arm_after(AT_ONCE);
            due = due.saturating_add(Duration::from_micros(u64::from(TURN_MICROS)));
            self.timer.wait_until(due).await;
        }
        Spun {
            cycles: cycle64().since(start).count(),
            cycles_a_micro: self.per_micro.count(),
            rounds,
        }
    }
}
