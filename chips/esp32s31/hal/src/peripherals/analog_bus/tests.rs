//! The bus's transactions on the journal of register accesses: their
//! outcomes, bounds and exhaustion. The command memory's load is the
//! golden of `radio/phy/ops_tests.rs`.

use core::cell::Cell;

use oer_chips_esp32s31_pac::{
    analog_i2c::{self, Request},
    i2c_ana_mst::I2cAnaMst,
    instances,
};
use oer_chips_family_boot::wait::{BootDeadline, BootWait, WaitFailure};
use oer_chips_family_registers_analog_i2c::{AnalogField, FieldValue};
use oer_portable_clock::Clock;
use oer_portable_mmio::{
    Block,
    journal::{Answers, JournalLog},
};
use oer_portable_settle::{Settle, SettleLimit, Unsettled};
use oer_portable_time::{Duration, Instant};
use oer_portable_time_virtual::VirtualCounter;

use super::{Fault, Master, read_byte, routed, routed_field, write_byte, write_field};
use crate::radio::phy::registers::journal::{HostAnswers, HostIdle};

/// The brownout detector's threshold field, on its routed byte.
const THRESHOLD: AnalogField<Request> =
    match routed_field(analog_i2c::ulp_bod::i2c_bod_threshold::I2C_BOD_THRESHOLD) {
        Some(field) => field,
        None => panic!("a host serves the brownout block"),
    };

/// The bootstrap profile's threshold level.
const LEVEL: FieldValue<Request> = match THRESHOLD.place(7) {
    Some(value) => value,
    None => panic!("the level fits the threshold field"),
};

/// The bootstrap profile's threshold wait.
const BOD_THRESHOLD: BootWait = match BootWait::new("bod-threshold", Duration::from_millis(1)) {
    Ok(wait) => wait,
    Err(_) => panic!("nonzero threshold bound"),
};

/// The byte an analog read is answered with.
const ANSWERED: u8 = 0b1010_0101;

/// The answers of the direct tests: idle at the first read, at a later
/// read, and never.
const IDLE: [HostIdle; 3] = [HostIdle::AtFirstRead, HostIdle::After(5), HostIdle::Never];

fn answers(idle: HostIdle) -> HostAnswers<impl Fn(analog_i2c::Address) -> Option<u8> + Copy> {
    HostAnswers::new(idle, |_| Some(ANSWERED))
}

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

fn master<A: Answers>(
    log: &mut JournalLog<A>,
) -> I2cAnaMst<oer_portable_mmio::journal::Journal<'_, A>> {
    let memory = log.block("i2c_ana_mst", instances::i2c_ana_mst::SIZE, 0);
    I2cAnaMst::new(Block::journal(log, memory).expect("the memory holds the master's words"))
}

fn deadline<'clock>(clock: &'clock Ticking) -> BootDeadline<'clock, Ticking> {
    BootDeadline::start(clock, crate::system::boot::BOOT_BUDGET)
}

/// The bus's field write in the threshold's window.
fn bus_threshold<A: Answers>(log: &mut JournalLog<A>) -> Result<(), Fault<WaitFailure>> {
    let mut master = master(log);
    let clock = Ticking::default();
    let deadline = deadline(&clock);
    write_field(
        Master::new(&mut master),
        LEVEL,
        deadline.opening(BOD_THRESHOLD),
    )
}

#[test]
fn the_boot_threshold_ends_for_a_host_that_idles_and_faults_for_one_that_never_does() {
    for idle in IDLE {
        let mut log = JournalLog::new(answers(idle));
        let written = bus_threshold(&mut log);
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
    assert_eq!(bus_threshold(&mut log), Ok(()));
    // The last command is the write of the read byte with the level in its
    // field: its data field holds what `apply` composes.
    let mut copy = JournalLog::new(answers(HostIdle::AtFirstRead));
    let mut expected = master(&mut copy);
    super::publish_command(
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

/// A settle on a counter that moves a microsecond at each sample.
fn settle(counter: &VirtualCounter) -> Settle<'_, VirtualCounter> {
    const LIMIT: SettleLimit = match SettleLimit::new(Duration::from_micros(20)) {
        Some(limit) => limit,
        None => panic!("the observation settle limit is within the settle bound"),
    };
    Settle::new(LIMIT, counter)
}

const BYTE: Request = match routed(analog_i2c::bbtop::rf_close_control::ADDRESS) {
    Some(byte) => byte,
    None => panic!("a host serves the BBTOP block"),
};

#[test]
fn a_byte_read_answers_the_byte_or_its_fault() {
    for idle in IDLE {
        let mut log = JournalLog::new(answers(idle));
        let mut master = master(&mut log);
        let counter = VirtualCounter::new(0, 1);
        let read = read_byte(Master::new(&mut master), BYTE, settle(&counter));
        match idle {
            HostIdle::Never => assert_eq!(
                read,
                Err(Fault {
                    address: BYTE.address(),
                    exhausted: Unsettled
                })
            ),
            _ => assert_eq!(read, Ok(ANSWERED)),
        }
    }
}

#[test]
fn a_host_never_idle_ends_a_byte_write_at_its_start_within_the_one_settle() {
    let mut log = JournalLog::new(answers(HostIdle::Never));
    let mut master = master(&mut log);
    let counter = VirtualCounter::new(0, 1);
    let written = write_byte(Master::new(&mut master), BYTE, ANSWERED, settle(&counter));
    assert_eq!(written.map_err(|fault| fault.exhausted), Err(Unsettled));
    // Nothing was published: every access is a busy sample, one an attempt,
    // the settle's twenty and the one after the limit was seen.
    let accesses = log.accesses();
    assert!(
        accesses
            .iter()
            .all(|access| access.direction == oer_portable_mmio::journal::Direction::Read)
    );
    assert_eq!(accesses.len(), 20);
}

#[test]
fn a_field_read_extracts_its_field_from_the_byte() {
    let mut log = JournalLog::new(answers(HostIdle::After(3)));
    let mut master = master(&mut log);
    let counter = VirtualCounter::new(0, 1);
    let read = super::read_field(Master::new(&mut master), THRESHOLD, settle(&counter));
    assert_eq!(read, Ok(THRESHOLD.extract(ANSWERED)));
}

#[test]
fn a_settle_s_start_takes_its_first_observation_in_its_own_attempt() {
    use super::{Wait, Window};
    // Limit 2 on a counter a cycle a sample: the second attempt is the last.
    const SHORT: SettleLimit = match SettleLimit::new(Duration::from_micros(2)) {
        Some(limit) => limit,
        None => panic!("a short settle limit"),
    };
    let counter = VirtualCounter::new(0, 1);
    let samples = Cell::new(0);
    let observed = Settle::new(SHORT, &counter).open(|window| {
        // The start is idle only at the last attempt.
        let mut starts = 0;
        window.until_idle(|| {
            starts += 1;
            starts == 2
        })?;
        window.after_start(|| {
            samples.set(samples.get() + 1);
            false
        })
    });
    assert_eq!(observed, Err(Unsettled));
    // The start's attempt took the command's one observation; no attempt
    // followed it.
    assert_eq!(samples.get(), 1);
}

#[test]
fn a_boot_window_s_first_observation_is_an_attempt_of_its_own() {
    use super::Window;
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
