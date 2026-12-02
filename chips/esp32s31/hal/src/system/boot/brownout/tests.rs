//! The boot's side of the analog bus on the journal of register accesses:
//! the threshold port's write, its bound and its fault, and the boot
//! window's attempts.

use core::cell::Cell;

use oer_chips_family_boot::{
    drivers::brownout::ThresholdBus,
    wait::{BootDeadline, BootWait, WaitFailure},
};
use oer_portable_clock::Clock;
use oer_portable_mmio::journal::{Answers, JournalLog};
use oer_portable_time::{Duration, Instant};

use super::{BROWNOUT_THRESHOLD, BrownoutLevel};
use crate::peripherals::analog_bus::{
    self, Fault, Master,
    tests::{ANSWERED, IDLE, answers, master},
};
use crate::radio::phy::registers::journal::HostIdle;
use crate::wait::Window;

/// The bootstrap profile's threshold level.
const LEVEL: BrownoutLevel = match BROWNOUT_THRESHOLD.place(7) {
    Some(value) => value,
    None => panic!("the level fits the threshold field"),
};

/// The bootstrap profile's threshold wait.
const BOD_THRESHOLD: BootWait = match BootWait::new("bod-threshold", Duration::from_millis(1)) {
    Ok(wait) => wait,
    Err(_) => panic!("nonzero threshold bound"),
};

/// A boot clock that moves a microsecond at each reading.
#[derive(Default)]
struct Ticking {
    micros: Cell<u64>,
}

impl Clock for Ticking {
    fn now(&self) -> Instant {
        let micros = self.micros.get().wrapping_add(1);
        self.micros.set(micros);
        Instant::from_micros(micros)
    }
}

fn deadline<'clock>(clock: &'clock Ticking) -> BootDeadline<'clock, Ticking> {
    BootDeadline::start(clock, crate::system::boot::BOOT_BUDGET)
}

/// The threshold port's write of the level in the threshold's window.
fn threshold<A: Answers>(log: &mut JournalLog<A>) -> Result<(), Fault<WaitFailure>> {
    let mut master = master(log);
    let clock = Ticking::default();
    let deadline = deadline(&clock);
    Master::new(&mut master).write_field(
        LEVEL,
        deadline.opening(BOD_THRESHOLD),
        deadline.opening(BOD_THRESHOLD),
    )
}

#[test]
fn the_boot_threshold_ends_for_a_host_that_idles_and_faults_for_one_that_never_does() {
    for idle in IDLE {
        let mut log = JournalLog::new(answers(idle));
        let written = threshold(&mut log);
        match idle {
            HostIdle::Never => assert_eq!(
                written,
                Err(Fault {
                    address: LEVEL.address().address(),
                    exhausted: WaitFailure::TimedOut("bod-threshold"),
                })
            ),
            _ => assert_eq!(written, Ok(()), "{idle:?}"),
        }
    }
}

#[test]
fn the_boot_threshold_writes_the_level_over_the_byte_it_read() {
    let mut log = JournalLog::new(answers(HostIdle::AtFirstRead));
    assert_eq!(threshold(&mut log), Ok(()));
    // The last command is the write of the read byte with the level in its
    // field: its data field holds what `apply` composes.
    let mut copy = JournalLog::new(answers(HostIdle::AtFirstRead));
    let mut expected = master(&mut copy);
    analog_bus::publish_command(
        &mut expected,
        LEVEL.address().route().host,
        LEVEL.address().address(),
        LEVEL.apply(ANSWERED),
        oer_chips_esp32s31_pac::i2c_ana_mst::dictionaries::ReadWrite::Write,
    );
    let written = copy.accesses();
    let last = written.last().expect("one command written");
    assert!(log.accesses().contains(last));
}

#[test]
fn a_boot_window_s_first_observation_is_an_attempt_of_its_own() {
    let clock = Ticking::default();
    let deadline = deadline(&clock);
    const SHORT: BootWait = match BootWait::new("short", Duration::from_micros(2)) {
        Ok(wait) => wait,
        Err(_) => panic!("nonzero bound"),
    };
    let samples = Cell::new(0);
    let observed = deadline.opening(SHORT).open(|window| {
        // The start is idle only at the attempt that sees the bound.
        let mut starts = 0;
        window.until_idle(|| {
            starts += 1;
            starts == 2
        })?;
        window.after_start(|| {
            samples.set(samples.get() + 1);
            true
        })
    });
    assert_eq!(observed, Err(WaitFailure::TimedOut("short")));
    // The window ended with the start's attempt: the observation did not
    // run.
    assert_eq!(samples.get(), 0);
}
