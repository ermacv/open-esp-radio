//! Test-only owned ports shared by the driver and its staged runner tests.
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::{Duration, Instant};
use oer_soc_espressif_family_boot::adoption::{self, InitError, Owners, Port};
use std::{cell::RefCell, marker::PhantomData, vec::Vec};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Cpu,
    Console,
    Cores,
    Debug,
    /// The chip's arming step ran.
    Arm,
    Finish,
    BeforeMapping,
    Mapping,
}

pub struct Log {
    pub clock: VirtualClock,
    pub events: RefCell<Vec<(Instant, Op)>>,
    pub refusal: Option<InitError>,
    /// What the CPU clock's sample answers.
    pub cpu: adoption::CpuRate,
}
impl Log {
    pub fn new(refusal: Option<InitError>) -> Self {
        Self {
            clock: VirtualClock::new(),
            events: RefCell::new(Vec::new()),
            refusal,
            cpu: adoption::CpuRate::Integer(
                adoption::CpuHz::new(160_000_000).expect("a test rate is nonzero"),
            ),
        }
    }
    pub fn push(&self, op: Op) {
        self.events.borrow_mut().push((self.clock.now(), op));
        self.clock.advance(Duration::from_micros(1)).unwrap();
    }
    pub fn operations(&self) -> Vec<Op> {
        self.events.borrow().iter().map(|(_, op)| *op).collect()
    }
    pub fn owners(&self) -> Owners<Fake<'_>> {
        let part = |id| Part { log: self, id };
        Owners {
            cpu_clock: part(10),
            console: part(11),
            core_control: part(13),
            debug: part(14),
            watchdogs: part(0),
            resources: part(15),
        }
    }
}

pub struct Part<'a> {
    pub log: &'a Log,
    pub id: u8,
}
pub struct Fake<'a>(PhantomData<&'a ()>);
pub struct Hardware<'a> {
    pub cpu: adoption::CpuHz,
    /// The CPU clock's owner, at rest after its sample.
    pub cpu_clock: Part<'a>,
    pub resources: Part<'a>,
    pub watchdogs: Part<'a>,
}

/// The chip's arming step: it logs once and gives the part back.
pub fn arm(part: Part<'_>) -> Part<'_> {
    part.log.push(Op::Arm);
    part
}
impl<'a> Port for Fake<'a> {
    type CpuClock = Part<'a>;
    type Console = Part<'a>;
    type CoreControl = Part<'a>;
    type Debug = Part<'a>;
    type Resources = Part<'a>;
    type Watchdogs = Part<'a>;
    type ArmedWatchdogs = Part<'a>;
    type Output = Hardware<'a>;
    fn install_console(part: Part<'a>) -> Result<(), InitError> {
        part.log.push(Op::Console);
        if part.log.refusal == Some(InitError::ConsoleInstalled) {
            Err(InitError::ConsoleInstalled)
        } else {
            Ok(())
        }
    }
    fn install_core_control(part: Part<'a>) -> Result<(), InitError> {
        part.log.push(Op::Cores);
        if part.log.refusal == Some(InitError::CoreControlInstalled) {
            Err(InitError::CoreControlInstalled)
        } else {
            Ok(())
        }
    }
    fn publish_debug_status(part: Part<'a>) -> Result<(), InitError> {
        part.log.push(Op::Debug);
        if part.log.refusal == Some(InitError::DebugStatusPublished) {
            Err(InitError::DebugStatusPublished)
        } else {
            Ok(())
        }
    }
    fn finish(
        resources: Part<'a>,
        watchdogs: Part<'a>,
        cpu: adoption::CpuHz,
        cpu_clock: Part<'a>,
    ) -> Hardware<'a> {
        resources.log.push(Op::Finish);
        Hardware {
            resources,
            cpu,
            cpu_clock,
            watchdogs,
        }
    }
}
impl adoption::CpuClock for Part<'_> {
    fn sample(&self) -> adoption::CpuRate {
        self.log.push(Op::Cpu);
        self.log.cpu
    }
}
