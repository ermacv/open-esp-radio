//! Today's close and wake, run on the journal of register accesses.

use core::{
    cell::Cell,
    future::Future,
    pin::pin,
    task::{Context, Poll, Waker},
};

use oer_chips_esp32s31_hal::radio::phy::{
    i2c::{Address, analog_i2c},
    registers::journal::{RadioMemories, ReadyAtOnce, with_hardware},
};
use oer_portable_mmio::journal::{Answers, JournalLog, compare_runs};
use oer_portable_time::Instant;

use super::radio_lifecycle;
use crate::{PhyConfig, PhyState, RomShortDelay};

/// A timer whose time moves by a microsecond at each sample of its settle
/// counter, and whose waits end at once at their deadline: a settle ends
/// after its count of samples, and no poll waits for the time.
#[derive(Default)]
struct Stepping {
    micros: Cell<u64>,
}

impl oer_portable_clock::Clock for Stepping {
    fn now(&self) -> Instant {
        Instant::from_micros(self.micros.get())
    }
}

impl oer_portable_clock::Timer for Stepping {
    fn wait_until(&self, at: Instant) -> impl Future<Output = ()> {
        self.micros.set(self.micros.get().max(at.as_micros()));
        core::future::ready(())
    }
}

impl oer_portable_settle::SettleCounter for Stepping {
    fn cycles(&self, limit: oer_portable_settle::SettleLimit) -> u32 {
        limit.micros()
    }
    fn sample(&self) -> u32 {
        let micros = self.micros.get().wrapping_add(1);
        self.micros.set(micros);
        crate::executor::test_clock::sample_at(Instant::from_micros(micros))
    }
}

impl oer_portable_cooperate::CooperativeTimer for Stepping {
    fn should_yield(&self) -> bool {
        false
    }
}

impl crate::executor::wait::WaitTally for Stepping {
    const COUNTS: bool = false;
    fn waited(&self, _kind: crate::executor::wait::Waited, _asked: u64, _taken: u64) {}
    fn polled(&self, _kind: crate::executor::wait::Polled, _reads: u32, _ready: bool, _taken: u64) {
    }
}

/// Poll `future` to its end.
fn run<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    for _ in 0..100_000 {
        if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
    }
    panic!("the operation ends within its polls");
}

/// What today's close and wake ended in.
#[derive(Debug, Eq, PartialEq)]
struct Outcomes {
    closed: Result<(), super::PhyTargetPortError>,
    woken: Result<(), super::PhyTargetPortError>,
}

/// Run today's close (the temperature observation, `phy_close_rf`, the
/// sensor's release) and wake (`phy_wakeup_init`) in the order the owner's
/// guards run them, over the chip's blocks added to `log`.
fn close_and_wake<A: Answers>(log: &mut JournalLog<A>) -> Outcomes {
    let memories = RadioMemories::new(log, 0);
    let timer = Stepping::default();
    let mut state = PhyState::new(PhyConfig::esp32s31_default());
    with_hardware(log, memories, |hardware| {
        let closed = run(radio_lifecycle::observe_temperature_with_hal::<
            (),
            RomShortDelay,
        >(&timer, &mut (), hardware, &mut state))
        .map_err(|failure| match failure {
            super::PhyRfCloseTemperatureFailure::Recoverable(error)
            | super::PhyRfCloseTemperatureFailure::HardwareAmbiguous(error) => error,
        })
        .and_then(|()| {
            radio_lifecycle::execute_rf_close_with_hal::<RomShortDelay, _>(&timer, hardware)
        })
        .map(|()| oer_chips_esp32s31_hal::radio::phy::temperature::release(hardware));
        let woken = run(radio_lifecycle::execute_rf_wake_with_hal::<RomShortDelay>(
            &timer, hardware, &state,
        ));
        Outcomes { closed, woken }
    })
    .expect("each memory holds its block's window")
}

/// Today's wake alone, over the chip's blocks added to `log`.
fn wake<A: Answers>(log: &mut JournalLog<A>) {
    let memories = RadioMemories::new(log, 0);
    let timer = Stepping::default();
    let state = PhyState::new(PhyConfig::esp32s31_default());
    let woken = with_hardware(log, memories, |hardware| {
        run(radio_lifecycle::execute_rf_wake_with_hal::<RomShortDelay>(
            &timer, hardware, &state,
        ))
    })
    .expect("each memory holds its block's window");
    assert_eq!(woken, Ok(()));
}

/// Every wait over at its first read: the hosts idle, the synthesizer
/// ready, and the SDM's sample stable at once.
fn ready_at_once() -> ReadyAtOnce<impl Fn(Address) -> Option<u8> + Clone> {
    ReadyAtOnce::new(|address| {
        (address == analog_i2c::sdm::update_enable::UPDATE_ENABLE.address())
            .then_some(crate::analog::i2c::PHY_I2C_SDM_STABLE_VALUE)
    })
}

#[test]
fn todays_close_and_wake_run_end_to_end_on_the_journal() {
    let mut log = JournalLog::new(ready_at_once());
    let outcomes = close_and_wake(&mut log);
    assert_eq!(
        outcomes,
        Outcomes {
            closed: Ok(()),
            woken: Ok(()),
        }
    );
    assert!(!log.accesses().is_empty());
}

#[test]
fn two_runs_of_the_same_path_over_the_same_answers_make_the_same_journal() {
    let difference = compare_runs(
        ready_at_once(),
        |log| {
            close_and_wake(log);
        },
        |log| {
            close_and_wake(log);
        },
    );
    assert_eq!(difference, None);
}

#[test]
fn the_comparison_names_the_first_access_where_two_paths_part() {
    let mut log = JournalLog::new(ready_at_once());
    close_and_wake(&mut log);
    let close_first = log.accesses();
    let mut log = JournalLog::new(ready_at_once());
    wake(&mut log);
    let wake_first = log.accesses();
    let difference = compare_runs(
        ready_at_once(),
        |log| {
            close_and_wake(log);
        },
        wake,
    )
    .expect("a close's first access is not a wake's");
    assert_eq!(difference.index, 0);
    assert_eq!(difference.first, close_first.first().copied());
    assert_eq!(difference.second, wake_first.first().copied());
}
