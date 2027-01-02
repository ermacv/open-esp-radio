//! An alarm of the system timer that falls due in a sleep: how often it comes, and when.

use core::sync::atomic::{AtomicU32, Ordering::SeqCst};

use oer_ip_espressif_systimer_access_order::{
    AlarmPart as _, AlarmTarget as _, Count, CounterLatch,
};
use oer_portable_machine_mmio::{InterruptSource, SourceNumber};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::start::SystemClock;
use oer_soc_espressif_esp32s31_hal::peripherals::system_timer::{SystimerAlarm1, SystimerTarget1};
use oer_soc_espressif_family_interrupt_table::Leaves;

/// How often the alarm came since it was armed, and the low word of the counter at the last time. The handler writes
/// them, and the task reads them with the alarm behind it.
static CAME: AtomicU32 = AtomicU32::new(0);
static AT: AtomicU32 = AtomicU32::new(0);

/// The handler's part.
pub struct Part {
    pub alarm: SystimerAlarm1,
    pub clock: SystemClock,
}

impl InterruptSource for Part {
    const SOURCE: SourceNumber = <SystimerAlarm1 as InterruptSource>::SOURCE;
}

/// The alarm's handler.
pub fn came(part: &mut Part) -> Leaves {
    part.alarm.acknowledge();
    AT.store(low(part.clock.count()), SeqCst);
    CAME.store(CAME.load(SeqCst).wrapping_add(1), SeqCst);
    Leaves::Over
}

/// The low word of `at`: a turn is far shorter than its four minutes.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the low word is what is asked"
)]
const fn low(at: Count) -> u32 {
    at.count() as u32
}

/// The comparator that the alarm is armed by.
pub struct Late {
    pub target: SystimerTarget1,
    pub clock: SystemClock,
}

impl Late {
    /// Armed so many milliseconds from here; not at all for none.
    pub fn arm(&mut self, ms: Option<u32>) {
        CAME.store(0, SeqCst);
        if let Some(ms) = ms {
            let span = RATE.at(Duration::from_millis(ms)).count();
            let at = self.clock.count().count().saturating_add(span);
            self.target.load(Count::new(at));
            // The first load of a start may raise at once, 2 us behind it (HW_S31_SYSTIMER_FIRST_LOAD_20270102): that is the load's, and not the alarm's.
            let settled = self.clock.count().count().saturating_add(SETTLES.count());
            while self.clock.count().count() < settled {}
            CAME.store(0, SeqCst);
        }
    }

    /// How often it came since, and how many microseconds from `awake` the last time, on either side: it comes as the
    /// interrupts are on again, which is ahead of the program's look at the counter.
    pub fn came(&self, awake: Count) -> (u32, u32) {
        let after = AT.load(SeqCst).wrapping_sub(low(awake));
        let after = after.min(after.wrapping_neg());
        let after = Count::new(after.into());
        let after = u32::try_from(RATE.counted(after).as_micros()).unwrap_or(u32::MAX);
        (CAME.load(SeqCst), after)
    }
}

/// Ten times as long as the load's own alarm took.
const SETTLES: Count = RATE.at(Duration::from_micros(20));

const RATE: oer_ip_espressif_systimer_access_order::Rate =
    <oer_soc_espressif_esp32s31_hal::peripherals::system_timer::SystimerCounter as CounterLatch>::RATE;
