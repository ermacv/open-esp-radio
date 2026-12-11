//! The boot's side of the analog bus on the journal of register accesses:
//! the threshold port's write, its bound and its fault, and the boot
//! wait's attempts.

use core::cell::Cell;

use oer_chips_esp32s31_pac::{
    analog_i2c::{Address, Host, Route},
    i2c_ana_mst::dictionaries::ReadWrite,
};
use oer_chips_family_boot::{
    drivers::brownout::ThresholdBus,
    wait::{BootDeadline, BootWait, WaitFailure},
};
use oer_portable_clock::Clock;
use oer_portable_settle::SettleCounter;
use oer_portable_time::{Duration, Instant};
use oer_portable_time_virtual::VirtualCounter;
use oer_tools_test_journal::{Answers, JournalLog, Unmarked, compare_runs};

use super::{BROWNOUT_THRESHOLD, BrownoutLevel};
use crate::peripherals::analog_bus::{
    self, Fault, Master,
    tests::{ANSWERED, IDLE, answers, master, memory},
};
use crate::radio::phy::registers::journal::HostIdle;
use crate::wait::Wait;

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

/// The boot's clock over a run's time: each reading one microsecond on.
struct Ticking<'t>(&'t VirtualCounter);

impl Clock for Ticking<'_> {
    fn now(&self) -> Instant {
        Instant::from_micros(u64::from(self.0.sample()))
    }
}

fn deadline<'clock, 't>(clock: &'clock Ticking<'t>) -> BootDeadline<'clock, Ticking<'t>> {
    BootDeadline::start(clock, crate::system::boot::BOOT_BUDGET)
}

/// The threshold port's write of the level, each wait a poll of the
/// threshold's wait.
fn threshold<A: Answers>(log: &mut JournalLog<A, Unmarked>) -> Result<(), Fault<WaitFailure>> {
    let memory = memory(log);
    let log = &*log;
    let mut master = master(log, memory);
    let clock = Ticking(log.time());
    let deadline = deadline(&clock);
    Master::new(&mut master).write_field(LEVEL, deadline.bounded(BOD_THRESHOLD))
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

/// ULP_BOD's route, written out: host 1, the selection 0x100.
/// SOURCE: ROM_REV0_PHY_I2C (the normal profile's block table).
const ULP_BOD_ROUTE: Route = Route {
    request_code: 0x61,
    command_code: 0x61,
    host: Host::Host1,
    read_select: 0x100,
    read_mask_bits: 24,
};

#[test]
fn the_boot_threshold_writes_the_level_over_the_byte_it_read() {
    // The level 7 in bits 2..0 of ULP_BOD's register 5: the byte read,
    // 0b1010_0101, written back as 0b1010_0111: the read with its
    // completion's sample, the write between its host's samples (the ROM's
    // leaves).
    let difference = compare_runs(
        || answers(HostIdle::AtFirstRead),
        |log| assert_eq!(threshold(log), Ok(())),
        |log| {
            let memory = memory(log);
            let mut master = master(log, memory);
            let master = &mut master;
            let byte = Address::new(0x61, 5);
            analog_bus::configure_host_map(master);
            analog_bus::publish_read_mask(master, ULP_BOD_ROUTE);
            analog_bus::publish_command(master, Host::Host1, byte, 0, ReadWrite::Read);
            let _ = analog_bus::is_busy(master, Host::Host1);
            assert_eq!(master.read_i2c1_ctrl().data(), ANSWERED);
            analog_bus::configure_host_map(master);
            let _ = analog_bus::is_busy(master, Host::Host1);
            analog_bus::publish_command(master, Host::Host1, byte, 0b1010_0111, ReadWrite::Write);
            let _ = analog_bus::is_busy(master, Host::Host1);
        },
    );
    assert_eq!(difference, None);
    let mut log = JournalLog::new(answers(HostIdle::AtFirstRead));
    assert_eq!(threshold(&mut log), Ok(()));
    assert_eq!(
        log.answers().space().byte(Address::new(0x61, 5)),
        Some(0b1010_0111)
    );
}

#[test]
fn a_boot_wait_counts_its_bound_from_its_own_start() {
    let counter = VirtualCounter::new(0, 1);
    let clock = Ticking(&counter);
    let deadline = deadline(&clock);
    const SHORT: BootWait = match BootWait::new("short", Duration::from_micros(2)) {
        Ok(wait) => wait,
        Err(_) => panic!("nonzero bound"),
    };
    let wait = deadline.bounded(SHORT);
    // The start is idle only at the attempt that sees the bound.
    let mut starts = 0;
    assert_eq!(
        wait.until_idle(|| {
            starts += 1;
            starts == 2
        }),
        Ok(())
    );
    // The completion's wait begins with its own bound: its first sample
    // runs and ends it.
    let samples = Cell::new(0);
    assert_eq!(
        wait.until_idle(|| {
            samples.set(samples.get() + 1);
            true
        }),
        Ok(())
    );
    assert_eq!(samples.get(), 1);
}
