//! Test-only owned ports shared by the driver and its staged runner tests.
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::{Duration, Instant};
use oer_soc_espressif_family_boot::adoption::{self, Owners, Port};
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
    BeforeContext,
    Context,
}

pub struct Log {
    pub clock: VirtualClock,
    pub events: RefCell<Vec<(Instant, Op)>>,
    /// What the CPU clock's sample answers.
    pub cpu: adoption::CpuRate,
}
impl Log {
    pub fn new() -> Self {
        Self {
            clock: VirtualClock::new(),
            events: RefCell::new(Vec::new()),
            cpu: adoption::CpuRate::Integer(
                oer_portable_values_counter::Hertz::new(160_000_000)
                    .expect("a test rate is nonzero"),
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
    pub cpu: oer_portable_values_counter::Hertz,
    /// The CPU clock's owner, at rest after its sample.
    pub cpu_clock: Part<'a>,
    pub resources: Part<'a>,
    /// What the core control's installation made.
    pub cores: Part<'a>,
    pub watchdogs: Part<'a>,
}

/// The chip's arming step: it logs once and gives the part back.
pub fn arm(part: Part<'_>) -> Result<Part<'_>, adoption::NoSlowClock> {
    part.log.push(Op::Arm);
    Ok(part)
}
impl<'a> Port for Fake<'a> {
    type CpuClock = Part<'a>;
    type Console = Part<'a>;
    type CoreControl = Part<'a>;
    type Cores = Part<'a>;
    type Debug = Part<'a>;
    type Resources = Part<'a>;
    type Watchdogs = Part<'a>;
    type ArmedWatchdogs = Part<'a>;
    type Output = Hardware<'a>;
    fn install_console(part: Part<'a>) {
        part.log.push(Op::Console);
    }
    fn install_core_control(part: Part<'a>) -> Part<'a> {
        part.log.push(Op::Cores);
        part
    }
    fn publish_debug_status(part: Part<'a>) {
        part.log.push(Op::Debug);
    }
    fn finish(
        resources: Part<'a>,
        cores: Part<'a>,
        watchdogs: Part<'a>,
        cpu: oer_portable_values_counter::Hertz,
        cpu_clock: Part<'a>,
    ) -> Hardware<'a> {
        resources.log.push(Op::Finish);
        Hardware {
            resources,
            cpu,
            cpu_clock,
            cores,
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
