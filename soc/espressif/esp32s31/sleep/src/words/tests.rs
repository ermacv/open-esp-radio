//! A sleep's words with their waits, driven through the request over host memory.

use std::{vec, vec::Vec};

use oer_portable_machine_mmio::Host;
use oer_portable_values_counter::Hertz;
use oer_soc_espressif_esp32s31_ip_pmu_block::{Depth, SleepClocks, SleepControl, SleepState};
use oer_soc_espressif_esp32s31_ip_rtc_timer_block::{Count, WakeTimer};

use super::{MIN_SLEEP, Sleep, SleepRegisters, SlowWaits};
use crate::request::{Outcome, SleepError, SleepRequest, sleep_until};

/// The fastest slow clock of the three boards that were measured.
///
/// SOURCE: HW_S31_RC_SLOW_THREE_BOARDS_20261225.
const FASTEST: Hertz = Hertz::constant::<152_911>();

/// The octets of each block's words.
const BLOCK: usize = 0x1000;

/// Run `check` on a sleep whose state words start at zero and whose control words all read ones: the raw status reports a
/// reject at once, so a request that is made ends. The timer stands at zero.
fn with_owner(check: impl FnOnce(&mut Sleep<'_, Host<'_>, Host<'_>, Host<'_>>)) -> Vec<u32> {
    let mut state = vec![0; BLOCK / 4];
    let (mut control, mut timer) = (vec![u32::MAX; BLOCK / 4], vec![0; BLOCK / 4]);
    let mut owner = SleepRegisters::new(
        SleepState::host(&mut state).expect("host memory holds the block"),
        SleepControl::host(&mut control).expect("host memory holds the block"),
        WakeTimer::host(&mut timer).expect("host memory holds the block"),
    );
    let waits = SlowWaits::at(FASTEST).expect("every wait fits");
    check(&mut owner.with_waits(waits, Depth::Deep));
    state
}

/// The entry takes its own time beside the minimum sleep: a target behind one minimum alone is
/// refused, and nothing is written.
#[test]
fn a_target_within_twice_the_minimum_sleep_is_too_soon() {
    // The words answer an outcome at once, so a request that is made ends too.
    let state = with_owner(|owner| {
        // The timer stands at 0; the minimum is 69 counts at this rate.
        let refused = sleep_until(
            owner,
            SleepRequest {
                wake_at: Count::new(138),
                give_up_after: Count::new(1_000),
                clocks: SleepClocks::Running,
            },
        );
        assert!(matches!(refused, Err(SleepError::TooSoon { .. })));
    });
    assert!(state.iter().all(|word| *word == 0));
}

/// The request goes to its end over the words: the state is written, and the refusal is the outcome.
#[test]
fn a_request_writes_its_state_and_has_its_outcome() {
    let state = with_owner(|owner| {
        let request = SleepRequest {
            wake_at: Count::new(0x0001_2345_6789),
            give_up_after: Count::new(0x0001_2345_9999),
            clocks: SleepClocks::Running,
        };
        let slept = sleep_until(owner, request).expect("an outcome");
        assert!(matches!(slept.outcome, Outcome::Rejected { .. }));
    });
    assert!(state.iter().any(|word| *word != 0));
}

/// The words count the clock that runs, so a wait is never shorter than it is told: at the
/// nominal 136 kHz the fastest board's 450 us were 403.
#[test]
fn the_slow_waits_last_as_long_as_they_are_told_at_the_measured_rate() {
    let waits = SlowWaits::at(FASTEST).expect("every wait fits");
    let counts = u64::from(waits.min_sleep.get());
    assert!(counts * 1_000_000 >= MIN_SLEEP.as_micros() * u64::from(FASTEST.get()));
    assert!((counts - 1) * 1_000_000 < MIN_SLEEP.as_micros() * u64::from(FASTEST.get()));
    assert_eq!(SlowWaits::at(Hertz::constant::<600_000>()), None);
}
